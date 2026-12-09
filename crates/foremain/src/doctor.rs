//! `foremain doctor`: gather facts, let `foremain-core` decide, print.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use foremain_core::doctor::{
    BaseDir, Check, DirSource, DoctorReport, Found, GitProbe, Status, check_base_dir, check_git,
    check_path,
};
use foremain_git::Outcome;
use foremain_sys::paths::{self, Base};

const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Run `git --version` and describe the result.
pub fn probe_git() -> GitProbe {
    match foremain_git::git(["--version"], None, GIT_TIMEOUT) {
        Outcome::Success(o) => GitProbe::Output(o.stdout),
        Outcome::NotFound => GitProbe::NotFound,
        Outcome::Failed(o) => GitProbe::Failed(format!(
            "exit {}: {}",
            o.code
                .map_or_else(|| "by signal".to_owned(), |c| c.to_string()),
            o.stderr.trim()
        )),
        Outcome::TimedOut(d) => GitProbe::Failed(format!("timed out after {}s", d.as_secs())),
        Outcome::Error(e) => GitProbe::Failed(e.to_string()),
    }
}

fn is_executable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
}

fn resolved(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string()
}

/// Every `foremain` and `foreman` executable on `path_var`, in `PATH` order.
/// A directory listed twice is looked at once.
pub fn find_on_path(path_var: &OsStr) -> Vec<Found> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() || !seen.insert(dir.clone()) {
            continue;
        }
        for name in ["foremain", "foreman"] {
            let p = dir.join(name);
            if is_executable(&p) {
                found.push(Found {
                    name: name.to_owned(),
                    path: p.display().to_string(),
                    resolved: resolved(&p),
                });
            }
        }
    }
    found
}

/// Gather every fact and decide every check.
pub fn checks(
    path_var: &OsStr,
    current_exe: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Vec<Check> {
    let mut out = vec![check_git(&probe_git())];
    let current = resolved(current_exe);
    let current_dir = Path::new(&current)
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf)
        .display()
        .to_string();
    out.extend(check_path(&find_on_path(path_var), &current, &current_dir));
    let home = env("HOME");
    for (id, base) in [
        ("dirs.config", Base::Config),
        ("dirs.state", Base::State),
        ("dirs.data", Base::Data),
    ] {
        let r = paths::resolve(base, env(base.var()).as_deref(), home.as_deref());
        let dir = BaseDir {
            var: base.var(),
            path: r.path.map(|p| p.display().to_string()),
            source: match r.source {
                paths::Source::Env => DirSource::Env,
                paths::Source::Default => DirSource::Default,
            },
            ignored_relative: r.ignored_relative,
        };
        out.push(check_base_dir(id, &dir));
    }
    out
}

/// What this home holds of each class in
/// [`foremain_core::doctor::HOME_CLASSES`], by name and size only: no file
/// is opened. A history file counts when it has bytes in it.
pub fn home_findings(home: &Path) -> Vec<(&'static str, Vec<String>)> {
    use foremain_core::doctor::HOME_CLASSES;
    let mut out = Vec::new();
    for (class, rels) in HOME_CLASSES {
        let mut found = Vec::new();
        for rel in *rels {
            if let Some(prefix) = rel.strip_suffix('*') {
                let p = home.join(prefix);
                let (dir, stem) = (
                    p.parent().map_or_else(PathBuf::new, Path::to_path_buf),
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_owned(),
                );
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut names: Vec<String> = rd
                    .flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| {
                        n.starts_with(&stem)
                            && !Path::new(n)
                                .extension()
                                .is_some_and(|x| x.eq_ignore_ascii_case("pub"))
                    })
                    .collect();
                names.sort();
                let base = Path::new(rel).parent().unwrap_or(Path::new(""));
                found.extend(
                    names
                        .into_iter()
                        .map(|n| base.join(n).display().to_string()),
                );
                continue;
            }
            let Ok(m) = std::fs::metadata(home.join(rel)) else {
                continue;
            };
            let history = *class == "shell history";
            if m.is_file() && (!history || m.len() > 0) {
                found.push((*rel).to_owned());
            }
        }
        out.push((*class, found));
    }
    out
}

/// `security.isolation: required` in `${XDG_CONFIG_HOME}/foremain/config.yaml`.
pub(crate) fn isolation_required(config: &Path) -> bool {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|t| serde_norway::from_str::<serde_norway::Value>(&t).ok())
        .and_then(|v| {
            v.get("security")
                .and_then(|s| s.get("isolation"))
                .and_then(serde_norway::Value::as_str)
                .map(|s| s == "required")
        })
        .unwrap_or(false)
}

/// When `security.isolation: required` is set and this home holds personal
/// material, the refusal for `what` (a command that serves, installs a
/// background service or joins a team), naming each class and the fix
/// (design 39.8). `None` when it may go ahead.
pub fn isolation_refusal(what: &str) -> Option<String> {
    let env = |k: &str| std::env::var(k).ok();
    let c = home_isolation(&env);
    (c.status == Status::Fail).then(|| {
        format!(
            "{what} is refused: {}\n  why: security.isolation: required is set, and {}\n  fix: {}",
            c.what,
            c.why.unwrap_or_default(),
            c.fix.unwrap_or_default()
        )
    })
}

fn home_isolation(env: &dyn Fn(&str) -> Option<String>) -> Check {
    let Some(home) = env("HOME").filter(|h| !h.is_empty()) else {
        return foremain_core::doctor::check_home_isolation(&[], false);
    };
    let home = PathBuf::from(home);
    let config = paths::resolve(
        Base::Config,
        env(Base::Config.var()).as_deref(),
        home.to_str(),
    )
    .path
    .map(|p| p.join("foremain/config.yaml"));
    let required = config.as_deref().is_some_and(isolation_required);
    foremain_core::doctor::check_home_isolation(&home_findings(&home), required)
}

/// `repo.adopted`: whether the repository around the current directory
/// carries a foremAIn marker. Outside a repository there is nothing to
/// adopt.
fn repo_adopted(repo: Option<&crate::tools::common::Repo>) -> Check {
    use foremain_core::marker::{MARKER_V1, MARKER_V2};
    let Some(r) = repo else {
        return Check {
            id: "repo.adopted".into(),
            status: Status::Ok,
            what: "not in a git repository; nothing to adopt".into(),
            why: None,
            fix: None,
        };
    };
    let marker = [&r.top, &r.main]
        .into_iter()
        .flat_map(|d| [d.join(MARKER_V2), d.join(MARKER_V1)])
        .find(|p| p.is_file());
    match marker {
        Some(p) => Check {
            id: "repo.adopted".into(),
            status: Status::Ok,
            what: format!("adopted ({})", p.display()),
            why: None,
            fix: None,
        },
        None => Check {
            id: "repo.adopted".into(),
            status: Status::Warn,
            what: format!("{} has no {MARKER_V2}", r.main.display()),
            why: Some(
                "foremain runs this repository on default settings, and its track and worktree folders are not in .gitignore".into(),
            ),
            fix: Some(
                "foremain adopt in the main checkout, then commit .foremain.yaml and .gitignore".into(),
            ),
        },
    }
}

/// `harness.wired`: whether any harness's wiring is in place, from the
/// files `foremain adapter status` reads.
fn harness_wired(wired: &[&str]) -> Check {
    if wired.is_empty() {
        return Check {
            id: "harness.wired".into(),
            status: Status::Warn,
            what: "no harness is wired to foremain".into(),
            why: Some(
                "without its hooks foremain sees no session: no guards, no track context, no session registry".into(),
            ),
            fix: Some(
                "foremain adapter install <harness> (codex, gemini, antigravity, pi or hermes; a dry run, add --apply to write); for Claude Code, enable the foremain plugin with /plugin".into(),
            ),
        };
    }
    Check {
        id: "harness.wired".into(),
        status: Status::Ok,
        what: format!("wired: {}", wired.join(", ")),
        why: None,
        fix: None,
    }
}

/// Render a report for a terminal.
pub fn render(report: &DoctorReport) -> String {
    let mut s = String::new();
    for c in &report.checks {
        let tag = match c.status {
            Status::Ok => "ok  ",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        s.push_str(&format!("{tag}  {:<14} {}\n", c.id, c.what));
        if let Some(why) = &c.why {
            s.push_str(&format!("      why: {why}\n"));
        }
        if let Some(fix) = &c.fix {
            s.push_str(&format!("      fix: {fix}\n"));
        }
    }
    s
}

/// `foremain doctor [--json]`. Exit 1 when any check fails.
pub fn run(json: bool, ctx: &crate::repo::Ctx) -> ExitCode {
    let path_var = std::ffi::OsString::from(ctx.vars.raw("PATH").unwrap_or_default());
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("foremain"));
    let env = |k: &str| ctx.var(k);
    let mut all = checks(&path_var, &exe, &env);
    let cwd = ctx.cwd.clone();
    all.extend(crate::doctor_codex::checks(&crate::doctor_codex::facts(
        &env, &cwd,
    )));
    all.push(home_isolation(&env));
    let user = ctx.user_config();
    all.push(foremain_core::doctor::check_user_config(
        &user
            .path
            .as_ref()
            .map_or_else(|| "config.yaml".to_owned(), |p| p.display().to_string()),
        user.config.as_ref(),
    ));
    let repo = crate::tools::common::Repo::locate(&cwd).ok();
    all.push(repo_adopted(repo.as_ref()));
    all.push(harness_wired(&crate::adapter_cmd::wired_harnesses(
        repo.as_ref().map(|r| r.main.as_path()),
    )));
    let report = DoctorReport::new(all);
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("foremain doctor: could not encode the report: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{}", render(&report));
    }
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(path: &Path, exec: bool) {
        fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if exec { 0o755 } else { 0o644 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    #[test]
    fn finds_both_names_in_path_order_and_skips_non_executables() {
        let t = tempfile::tempdir().unwrap();
        let (a, b, c) = (t.path().join("a"), t.path().join("b"), t.path().join("c"));
        for d in [&a, &b, &c] {
            fs::create_dir(d).unwrap();
        }
        touch(&a.join("foreman"), true);
        touch(&b.join("foremain"), true);
        touch(&c.join("foremain"), false);
        let path = std::env::join_paths([&a, &b, &c, &b]).unwrap();
        let found = find_on_path(&path);
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.name.as_str(), f.path.as_str()))
            .collect();
        let pa = a.join("foreman").display().to_string();
        let pb = b.join("foremain").display().to_string();
        #[cfg(unix)]
        assert_eq!(
            names,
            vec![("foreman", pa.as_str()), ("foremain", pb.as_str())]
        );
    }

    #[cfg(unix)]
    #[test]
    fn shadowed_binary_fails_the_report() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        touch(&a.join("foremain"), true);
        touch(&b.join("foremain"), true);
        let path = std::env::join_paths([&a, &b]).unwrap();
        let home = t.path().display().to_string();
        let env = move |k: &str| (k == "HOME").then(|| home.clone());
        let checks = checks(&path, &b.join("foremain"), &env);
        let shadow = checks.iter().find(|c| c.id == "path.foremain").unwrap();
        assert_eq!(shadow.status, Status::Fail);
        let report = DoctorReport::new(checks);
        assert!(!report.ok);
        let text = render(&report);
        assert!(text.contains("FAIL  path.foremain"));
        assert!(text.contains("why: "));
        assert!(text.contains("fix: "));
    }

    #[test]
    fn dirs_follow_xdg_and_home() {
        let env = |k: &str| match k {
            "HOME" => Some("/h".to_owned()),
            "XDG_STATE_HOME" => Some("/s".to_owned()),
            _ => None,
        };
        let checks = checks(OsStr::new(""), Path::new("/nowhere/foremain"), &env);
        let get = |id: &str| checks.iter().find(|c| c.id == id).unwrap().what.clone();
        assert!(get("dirs.config").starts_with("/h/.config/foremain"));
        assert!(get("dirs.state").starts_with("/s/foremain"));
        assert!(get("dirs.data").starts_with("/h/.local/share/foremain"));
    }
}
