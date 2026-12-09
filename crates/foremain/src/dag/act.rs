//! Carrying out the reconciler's actions (design 43.6): bus messages, text
//! typed into an idle session's tmux pane, and asks.

use std::path::PathBuf;
use std::process::Command;

use foremain_workgraph::reconcile::{Action, WorkerState};

/// A live session the actions can reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    /// Names it answers to.
    pub names: Vec<String>,
    /// Its state.
    pub state: WorkerState,
    /// Its tmux pane target (`session:window`), from its ledger entry.
    pub pane: Option<String>,
}

/// The side effects an action needs. The real one posts on the bus, types
/// with tmux and raises asks; tests record.
pub trait Effects {
    /// Post on the bus, topic `dag`, to a session name (empty: to nobody in
    /// particular).
    fn post(&mut self, to: &str, text: &str) -> Result<(), String>;
    /// Type `text` and Enter into a tmux pane.
    fn type_into(&mut self, pane: &str, text: &str) -> Result<(), String>;
    /// The command in a tmux pane's foreground, or `None` when the pane is
    /// gone.
    fn pane_command(&mut self, pane: &str) -> Option<String>;
    /// Raise an ask; returns its id.
    fn raise(
        &mut self,
        node: &str,
        route: &str,
        title: &str,
        why: &str,
        options: &[String],
    ) -> Result<String, String>;
}

/// Shells an agent's pane falls back to when the agent exits or crashes.
const SHELLS: &[&str] = &[
    "bash", "sh", "zsh", "dash", "ksh", "mksh", "ash", "fish", "tcsh", "csh", "nu", "login",
];

fn is_shell(command: &str) -> bool {
    SHELLS.contains(&command.trim().trim_start_matches('-'))
}

fn find<'a>(reach: &'a [Reach], name: &str) -> Option<&'a Reach> {
    reach.iter().find(|r| r.names.iter().any(|n| n == name))
}

/// Deliver a wake to a session: always on the bus; also typed into its pane
/// when it is idle or waiting, its pane is known, and the pane still runs the
/// agent. A session whose agent has exited can still read as idle; its pane
/// then runs a shell, and text typed there would run as a command.
fn wake_session(
    fx: &mut dyn Effects,
    reach: &[Reach],
    name: &str,
    text: &str,
) -> Result<String, String> {
    fx.post(&format!("session:{name}"), text)?;
    let Some(r) = find(reach, name) else {
        return Ok(format!(
            "posted to {name} (not live: delivered at its next prompt)"
        ));
    };
    match (&r.pane, r.state) {
        (Some(p), WorkerState::Idle | WorkerState::Waiting) => match fx.pane_command(p) {
            None => Ok(format!(
                "posted to {name} (tmux pane {p} is gone: delivered at its next prompt)"
            )),
            Some(c) if is_shell(&c) => Ok(format!(
                "posted to {name} (tmux pane {p} runs {}, not the agent: nothing typed)",
                c.trim()
            )),
            Some(_) => {
                fx.type_into(p, text)?;
                Ok(format!("posted to {name} and typed into tmux pane {p}"))
            }
        },
        (Some(_), s) => Ok(format!(
            "posted to {name} ({}: delivered at its next prompt)",
            s.word()
        )),
        (None, _) => Ok(format!(
            "posted to {name} (no tmux pane in its ledger entry: delivered at its next prompt)"
        )),
    }
}

/// Carry out one action. Returns what was done, for the audit log.
pub fn execute(
    fx: &mut dyn Effects,
    reach: &[Reach],
    lanes: &std::collections::BTreeMap<String, Vec<String>>,
    a: &Action,
) -> Result<String, String> {
    match a {
        Action::Wake { node, to, text } => match to.split_once(':') {
            Some(("session", name)) => wake_session(fx, reach, name, text),
            Some(("person", h)) => fx
                .raise(
                    node,
                    &format!("person:{h}"),
                    &format!("{node}: next step"),
                    text,
                    &[],
                )
                .map(|id| format!("asked person:{h} ({id})")),
            Some(("lane", l)) => {
                let mut done = Vec::new();
                for m in lanes.get(l).map_or_default(Vec::as_slice) {
                    if let Some(name) = m.strip_prefix("session:")
                        && find(reach, name).is_some()
                    {
                        done.push(wake_session(fx, reach, name, text)?);
                    }
                }
                if done.is_empty() {
                    fx.post("", text)?;
                    Ok(format!("posted for lane {l} (no live member)"))
                } else {
                    Ok(done.join("; "))
                }
            }
            _ => Err(format!("cannot wake {to}")),
        },
        Action::Reassign { from, to, text, .. } => {
            let name = to.strip_prefix("session:").unwrap_or(to);
            let got = wake_session(fx, reach, name, text)?;
            if let Some(old) = from.strip_prefix("session:") {
                fx.post(
                    &format!("session:{old}"),
                    &format!(
                        "{} Handed to {to}; stop work on it.",
                        text.split(". Next step").next().unwrap_or(text)
                    ),
                )?;
            }
            Ok(got)
        }
        Action::Raise {
            node,
            route,
            title,
            why,
            options,
        } => fx
            .raise(node, route, title, why, options)
            .map(|id| format!("raised {id} to {route}")),
        Action::Order { node, to, text, .. } => execute(
            fx,
            reach,
            lanes,
            &Action::Wake {
                node: node.clone(),
                to: to.clone(),
                text: text.clone(),
            },
        ),
        Action::Suggest { text, .. } => Ok(format!("suggested: {text}")),
    }
}

/// The real effects: the declared bus, tmux, and the asks folder.
pub struct Real {
    /// Program, for the bus message and the ask's session id.
    pub program: String,
    /// The bus, when one is declared.
    pub bus: Option<foremain_bus::ops::Opened>,
    /// The asks folder.
    pub asks: PathBuf,
    /// This machine.
    pub machine: String,
    /// The environment, for the team directory and the shared-space approval.
    pub env: foremain_bus::env::Env,
    /// Now (Unix seconds).
    pub now: i64,
}

impl std::fmt::Debug for Real {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Real({}, bus {})", self.program, self.bus.is_some())
    }
}

impl Effects for Real {
    fn post(&mut self, to: &str, text: &str) -> Result<(), String> {
        let Some(b) = &self.bus else {
            return Err("no bus declared; the message is not sent".into());
        };
        let o = foremain_bus::ops::PostOpts {
            level: "warn".into(),
            topic: "dag".into(),
            msg: text.to_owned(),
            to: if to.is_empty() {
                Vec::new()
            } else {
                vec![to.to_owned()]
            },
            force: true,
            ..Default::default()
        };
        foremain_bus::ops::post(&b.bus, &b.identity, &o)
            .map(|_| ())
            .map_err(|e| format!("bus: {e}"))
    }

    fn type_into(&mut self, pane: &str, text: &str) -> Result<(), String> {
        // Literal text, then Enter as a key, so nothing in the text is read
        // as a tmux key name.
        let one_line = text.replace(['\n', '\r'], " ");
        for args in [
            vec!["send-keys", "-t", pane, "-l", one_line.as_str()],
            vec!["send-keys", "-t", pane, "Enter"],
        ] {
            let st = Command::new("tmux")
                .args(&args)
                .status()
                .map_err(|e| format!("tmux: {e}"))?;
            if !st.success() {
                return Err(format!("tmux send-keys to {pane} failed"));
            }
        }
        Ok(())
    }

    fn pane_command(&mut self, pane: &str) -> Option<String> {
        let o = Command::new("tmux")
            .args([
                "display-message",
                "-p",
                "-t",
                pane,
                "#{pane_current_command}",
            ])
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|c| !c.is_empty())
    }

    fn raise(
        &mut self,
        node: &str,
        route: &str,
        title: &str,
        why: &str,
        options: &[String],
    ) -> Result<String, String> {
        let r = foremain_core::ask::Raise {
            harness: "foremain".into(),
            session_id: format!("dag-{}-{node}", self.program),
            session: format!("dag {}", self.program),
            machine: self.machine.clone(),
            repo: None,
            title: title.to_owned(),
            why: why.to_owned(),
            options: options.to_vec(),
            if_silent: "the node stays silent and the work graph's finish moves out".into(),
            attribution: self.bus.as_ref().map_or_else(Default::default, |b| {
                foremain_core::team::Attribution {
                    owner: Some(b.identity.owner.clone())
                        .filter(|o| foremain_core::team::valid_handle(o)),
                    party: Some(b.identity.party.clone())
                        .filter(|p| foremain_core::team::valid_party(p)),
                }
            }),
            route: route.to_owned(),
        };
        let a = crate::sessions::asks::raise(&self.asks, &r, self.now * 1000)?;
        if a.route != foremain_core::team::Route::Own
            && let Some(b) = &self.bus
        {
            // A routed ask goes on the team space only with the person's
            // approval (FOREMAIN_BUS_SHARED=1), as `asks raise` requires.
            let team = crate::sessions::ask_sync::team(&self.env)?;
            let ns = crate::sessions::ask_sync::ns_for(&a, team.as_ref())?;
            crate::sessions::ask_sync::publish_ask(
                b,
                &a,
                &ns,
                foremain_bus::ops::shared_approved(&self.env),
            )?;
        }
        Ok(a.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        foreground: Option<String>,
        posts: Vec<String>,
        typed: Vec<String>,
    }

    impl Effects for Fake {
        fn post(&mut self, to: &str, _: &str) -> Result<(), String> {
            // The bus refuses a recipient without a kind.
            if !to.is_empty() && !to.contains(':') {
                return Err(format!("recipient must be <kind>:<value>, got {to:?}"));
            }
            self.posts.push(to.to_owned());
            Ok(())
        }
        fn type_into(&mut self, pane: &str, _: &str) -> Result<(), String> {
            self.typed.push(pane.to_owned());
            Ok(())
        }
        fn pane_command(&mut self, _: &str) -> Option<String> {
            self.foreground.clone()
        }
        fn raise(
            &mut self,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &[String],
        ) -> Result<String, String> {
            Err("not used".into())
        }
    }

    fn idle() -> Vec<Reach> {
        vec![Reach {
            names: vec!["w1".into()],
            state: WorkerState::Idle,
            pane: Some("work:2".into()),
        }]
    }

    /// An idle session whose pane has fallen back to a shell, or whose pane
    /// is gone, is told on the bus only: nothing is typed.
    #[test]
    fn a_wake_types_only_into_a_pane_that_still_runs_the_agent() {
        for (fg, typed, says) in [
            (Some("claude"), true, "typed into tmux pane work:2"),
            (Some("node"), true, "typed into tmux pane work:2"),
            (Some("bash"), false, "runs bash, not the agent"),
            (Some("-zsh"), false, "runs -zsh, not the agent"),
            (None, false, "is gone"),
        ] {
            let mut fx = Fake {
                foreground: fg.map(str::to_owned),
                ..Fake::default()
            };
            let done = wake_session(&mut fx, &idle(), "w1", "wake").unwrap();
            assert_eq!(fx.posts, vec!["session:w1".to_owned()], "{fg:?}");
            assert_eq!(!fx.typed.is_empty(), typed, "{fg:?}: {done}");
            assert!(done.contains(says), "{fg:?}: {done}");
        }
    }
}
