//! `guard.inchworm` in the hook (design 9 and 13.3): reads the stable, the
//! session's probe record and the failure ledger from the paths the person
//! configured, lets the core decide, and logs every decision to `gate.log`
//! beside the records.
//!
//! Configuration, in `${XDG_CONFIG_HOME}/foremain/config.yaml`:
//!
//! ```yaml
//! inchworm:
//!   stable: ~/.config/foremain/inchworm-stable.tsv   # no stable, nothing gated
//!   records: ~/.local/state/foremain/inchworm        # sessions/<id>/probes.md, OFF, gate.log
//!   ledger: ~/jobs/failures.tsv                       # for resubmission lines
//!   done_dir: ~/jobs/done                             # <job>/failure-tail, shown in a refusal
//!   max_age_min: 45
//! ```
//!
//! Each path can be set for one run with `FOREMAIN_INCHWORM_STABLE`,
//! `FOREMAIN_INCHWORM_RECORDS`, `FOREMAIN_INCHWORM_LEDGER`; the earlier
//! gate's `INCHWORM_STABLE` and `INCHWORM_STATE` are read too. Off:
//! `FOREMAIN_INCHWORM=off` or `INCHWORM_GATE=off` in the session's
//! environment, or a file `OFF` in the records directory.

use std::path::{Path, PathBuf};

use foremain_core::command::ParsedCommand;
use foremain_core::guard::Refusal;
use foremain_core::guard::inchworm::{self, Decision, Files, Settings, Stable};
use foremain_core::path;

use super::{HookEnv, Run, state};

/// The guard's configuration, after the environment's overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Config {
    stable: Option<String>,
    records: Option<String>,
    ledger: Option<String>,
    done_dir: Option<String>,
    max_age_min: Option<i64>,
}

pub(crate) fn config(env: &HookEnv) -> Config {
    let mut c = Config::default();
    if let Some(dir) = env.config_dir() {
        let text = std::fs::read_to_string(dir.join("foremain/config.yaml")).unwrap_or_default();
        let v: serde_norway::Value =
            serde_norway::from_str(&text).unwrap_or(serde_norway::Value::Null);
        if let Some(i) = v.get("inchworm") {
            let s = |k: &str| {
                i.get(k)
                    .and_then(serde_norway::Value::as_str)
                    .map(str::to_owned)
            };
            c.stable = s("stable");
            c.records = s("records");
            c.ledger = s("ledger");
            c.done_dir = s("done_dir");
            c.max_age_min = i.get("max_age_min").and_then(serde_norway::Value::as_i64);
        }
    }
    let over = |keys: &[&str], slot: &mut Option<String>| {
        if let Some(v) = env.first(keys) {
            *slot = Some(v.to_owned());
        }
    };
    over(
        &["FOREMAIN_INCHWORM_STABLE", "INCHWORM_STABLE"],
        &mut c.stable,
    );
    over(
        &["FOREMAIN_INCHWORM_RECORDS", "INCHWORM_STATE"],
        &mut c.records,
    );
    over(&["FOREMAIN_INCHWORM_LEDGER"], &mut c.ledger);
    c
}

/// An absolute path from a configured value (`~` expanded); `None` for a
/// relative one, which has no fixed meaning in a hook.
fn abs(v: &str, home: Option<&str>) -> Option<String> {
    let p = path::expand_tilde(v.trim(), home)?;
    p.starts_with('/').then(|| path::normalize(&p))
}

struct Fs {
    now: i64,
}

impl Files for Fs {
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        let path = Path::new(p);
        if !path.is_file() {
            return None;
        }
        std::fs::read(path).ok()
    }

    fn age_secs(&self, p: &str) -> Option<i64> {
        state::age_secs(Path::new(p), self.now).map(|a| i64::try_from(a).unwrap_or(i64::MAX))
    }

    fn is_dir(&self, p: &str) -> bool {
        Path::new(p).is_dir()
    }
}

/// The session id as a directory name: letters, digits and `-` only.
fn record_dir_name(id: Option<&str>) -> String {
    let s: String = id
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if s.is_empty() {
        "no-session".to_owned()
    } else {
        s
    }
}

/// Decide a shell command. `None` allows, including on every internal
/// fault (no stable, an unreadable file): the guard fails open.
pub(super) fn check(run: &Run, command: &str, parsed: &ParsedCommand) -> Option<Refusal> {
    let env = run.env;
    if env
        .first(&["FOREMAIN_INCHWORM", "INCHWORM_GATE"])
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
    {
        return None;
    }
    let cfg = config(env);
    let home = env.home();
    let stable_path = abs(cfg.stable.as_deref()?, home)?;
    let records: PathBuf = match cfg.records.as_deref() {
        Some(r) => PathBuf::from(abs(r, home)?),
        None => env.state_dir()?.join("inchworm"),
    };
    if records.join("OFF").exists() {
        return None;
    }
    let text = match std::fs::read_to_string(&stable_path) {
        Ok(t) => t,
        Err(e) => {
            run.log("guard.inchworm", &format!("stable {stable_path}: {e}"));
            return None;
        }
    };
    let (stable, errors) = Stable::parse(&text);
    for e in errors {
        run.log("guard.inchworm", &format!("stable {stable_path}: {e}"));
    }
    if stable.is_empty() {
        return None;
    }
    let record = records
        .join("sessions")
        .join(record_dir_name(run.session_id().as_deref()))
        .join("probes.md");
    let settings = Settings {
        cwd: run.cwd.display().to_string(),
        home: home.map(str::to_owned),
        record: record.display().to_string(),
        off_file: records.join("OFF").display().to_string(),
        ledger: cfg.ledger.as_deref().and_then(|l| abs(l, home)),
        done_dir: cfg.done_dir.as_deref().and_then(|d| abs(d, home)),
        max_age_secs: cfg
            .max_age_min
            .filter(|m| *m > 0)
            .map_or(inchworm::MAX_AGE_SECS, |m| m.saturating_mul(60)),
    };
    let decision = inchworm::check(command, parsed, &stable, &settings, &Fs { now: env.now });
    let (line, refusal) = match decision {
        Decision::NotGated => return None,
        Decision::Allow { what } => (format!("ALLOW {what}"), None),
        Decision::Bypass { what, reason } => {
            let reason: String = reason.chars().take(200).collect();
            (format!("BYPASS {what}: {reason}"), None)
        }
        Decision::Refuse(r) => {
            let first = r.text.lines().next().unwrap_or("").to_owned();
            (format!("REFUSE {first}"), Some(r))
        }
    };
    let stamp = foremain_core::session::rfc3339(env.now);
    if let Err(e) = state::append_log(&records.join("gate.log"), &format!("{stamp} {line}")) {
        run.log("guard.inchworm", &format!("gate.log: {e}"));
    }
    refusal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_become_safe_directory_names() {
        assert_eq!(record_dir_name(Some("abc-123")), "abc-123");
        assert_eq!(record_dir_name(Some("../x/y z")), "xyz");
        assert_eq!(record_dir_name(Some("../")), "no-session");
        assert_eq!(record_dir_name(None), "no-session");
    }

    #[test]
    fn configured_paths_must_be_absolute() {
        assert_eq!(abs("~/s.tsv", Some("/h")), Some("/h/s.tsv".to_owned()));
        assert_eq!(abs("/a/../b", None), Some("/b".to_owned()));
        assert_eq!(abs("s.tsv", Some("/h")), None);
    }
}
