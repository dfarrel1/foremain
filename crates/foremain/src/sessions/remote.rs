//! Reading another computer's rows over SSH (design 27.2): the computer's
//! routes in order, the last one that worked first, and the computer's own
//! command (`sessions.remote_cmd`). Any command that prints a `top --json`
//! snapshot is a row source.

use std::time::Duration;

use foremain_git::Outcome;

use super::ctx::SessionsConfig;

/// How long one SSH attempt may take.
pub const SSH_TIMEOUT: Duration = Duration::from_secs(25);

/// Run `cmd` on `host` through its routes. `good` remembers the route that
/// last worked and is tried first. A route that cannot connect (SSH exit
/// 255, a timeout) moves on to the next; any other failure is the
/// command's own and is returned.
pub fn run_on(
    config: &SessionsConfig,
    host: &str,
    cmd: &str,
    good: &mut Option<String>,
) -> Result<String, String> {
    let mut routes = config.routes_for(host);
    if let Some(g) = good.as_ref()
        && let Some(i) = routes.iter().position(|r| r == g)
    {
        let g = routes.remove(i);
        routes.insert(0, g);
    }
    let mut last = format!("{host}: no route");
    for alias in &routes {
        let o = foremain_git::run(
            "ssh",
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=4",
                alias.as_str(),
                cmd,
            ],
            None,
            SSH_TIMEOUT,
        );
        match o {
            Outcome::Success(out) => {
                *good = Some(alias.clone());
                return Ok(out.stdout);
            }
            Outcome::Failed(ref out) if out.code != Some(255) => {
                *good = Some(alias.clone());
                return Err(crate::tools::common::describe(alias, &o));
            }
            other => last = crate::tools::common::describe(alias, &other),
        }
    }
    Err(last)
}

/// Read `host`'s rows with its configured command.
pub fn rows_of(
    config: &SessionsConfig,
    host: &str,
    good: &mut Option<String>,
) -> Result<String, String> {
    run_on(config, host, &config.remote_cmd_for(host), good)
}
