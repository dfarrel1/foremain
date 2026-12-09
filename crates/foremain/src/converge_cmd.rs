//! `foremain converge` (design 22): follow a desired-state repo, verify
//! every commit's signature, show the plan, apply it on request, report
//! drift. The work is in `foremain-converge`; this module parses arguments
//! and prints.

use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_converge::{Options, Paths, Refusal};

/// The `converge` command tree.
pub fn command() -> Command {
    Command::new("converge")
        .about("Pull this machine's desired state from a signed git repo and converge")
        .args_conflicts_with_subcommands(true)
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Apply the plan (default: report only)"),
        )
        .arg(
            Arg::new("fix-drift")
                .long("fix-drift")
                .action(ArgAction::SetTrue)
                .requires("apply")
                .help("With --apply: also replace managed files changed on disk"),
        )
        .arg(
            Arg::new("to")
                .long("to")
                .value_name("COMMIT")
                .help("Converge to this verified commit and hold it; `head` releases a hold"),
        )
        .arg(crate::output::json_flag())
        .subcommand(
            Command::new("init")
                .about("Point this machine at a desired-state repo and set its first trust root")
                .arg(
                    Arg::new("repo")
                        .required(true)
                        .value_name("REPO")
                        .help("URL or path of the state repo"),
                )
                .arg(
                    Arg::new("signers")
                        .long("signers")
                        .required(true)
                        .value_name("FILE")
                        .help("The first allowed-signers list, obtained out of band"),
                )
                .arg(
                    Arg::new("branch")
                        .long("branch")
                        .value_name("BRANCH")
                        .default_value("HEAD")
                        .help("Branch to follow; HEAD follows the repo's default branch"),
                )
                .arg(
                    Arg::new("machine").long("machine").value_name("NAME").help(
                        "This machine's name in machines/<name>.yaml [default: the host name]",
                    ),
                )
                .arg(
                    Arg::new("replace")
                        .long("replace")
                        .action(ArgAction::SetTrue)
                        .help("Replace an existing repo and trust root"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Applied commit, its age, last fetch, drift; no fetch")
                .arg(crate::output::json_flag()),
        )
        .subcommand(
            Command::new("service")
                .about("The periodic keeper unit (designed, not built)")
                .hide(true)
                .arg(
                    Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true),
                ),
        )
}

fn paths(ctx: &crate::repo::Ctx) -> Result<Paths, String> {
    let p = ctx.vars.paths();
    Ok(Paths {
        config: p.config().map_err(|e| e.to_string())?,
        state: p.state().map_err(|e| e.to_string())?,
    })
}

fn refused(err: &mut dyn std::io::Write, r: &Refusal) -> u8 {
    crate::say!(err, "foremain converge: {r}");
    foremain_core::refusal::Exit::Failed.code()
}

/// Run `foremain converge ...`.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let p = match paths(ctx) {
        Ok(p) => p,
        Err(e) => {
            return refused(
                io.err,
                &Refusal {
                    code: foremain_core::refusal::Code::Other,
                    what: "no place for convergence files".into(),
                    why: e,
                    fix: "set HOME (or XDG_CONFIG_HOME and XDG_STATE_HOME) to absolute paths"
                        .into(),
                },
            );
        }
    };
    match m.subcommand() {
        Some(("init", im)) => {
            let get = |k: &str| im.get_one::<String>(k).cloned().unwrap_or_default();
            let machine = im.get_one::<String>("machine").cloned().unwrap_or_else(|| {
                let h = gethostname::gethostname().to_string_lossy().into_owned();
                h.split('.').next().unwrap_or(&h).to_owned()
            });
            match foremain_converge::init(
                &p,
                &get("repo"),
                Path::new(&get("signers")),
                &get("branch"),
                &machine,
                im.get_flag("replace"),
                crate::sessions::ctx::unix_now(),
            ) {
                Ok(msg) => {
                    crate::say!(io.out, "{msg}");
                    0
                }
                Err(r) => refused(io.err, &r),
            }
        }
        Some(("status", sm)) => {
            match foremain_converge::status(&p, crate::sessions::ctx::unix_now()) {
                Ok(s) if sm.get_flag("json") => {
                    crate::output::write_json(io.out, &s);
                    0
                }
                Ok(s) => {
                    let _ = write!(io.out, "{}", s.render());
                    0
                }
                Err(r) => refused(io.err, &r),
            }
        }
        Some(("service", _)) => {
            crate::say!(
                io.err,
                "foremain converge service: {} (design section 22.3: the keeper is off until built; run `foremain converge` by hand or from your own scheduler)",
                foremain_core::NOT_BUILT
            );
            crate::EXIT_NOT_BUILT
        }
        _ => {
            let opts = Options {
                apply: m.get_flag("apply"),
                fix_drift: m.get_flag("fix-drift"),
                to: m.get_one::<String>("to").cloned(),
                now: crate::sessions::ctx::unix_now(),
                targets: crate::peripheral::converge_targets().ok(),
            };
            match foremain_converge::converge(&p, &opts) {
                Ok(r) if m.get_flag("json") => {
                    crate::output::write_json(io.out, &r);
                    0
                }
                Ok(r) => {
                    let _ = write!(io.out, "{}", r.render(opts.now));
                    0
                }
                Err(r) => refused(io.err, &r),
            }
        }
    }
}
