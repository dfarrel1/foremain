//! What each reader of the user config (`${XDG_CONFIG_HOME}/foremain/config.yaml`)
//! sees, for a file with every key, a malformed file and no file, recorded in
//! `tests/fixtures/config-readers.txt` (refactor plan step 1.5). The readers
//! are converted to one typed config one area at a time; this file fails when
//! a conversion changes what any of them sees. `FOREMAIN_UPDATE_GOLDEN=1`
//! accepts a deliberate change.
//!
//! `peripheral::resources::refresh_cache` parses with `hook::placement::config`
//! (the `placement` line) after resolving the directory its own way.
//!
//! A reader a command runs shows the refusal the command exits 1 with when
//! the file does not parse; a hook's or a service's reader shows the
//! defaults it logs and uses.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use foremain_core::user_config::UserConfig;

use crate::user_config::Loaded;

const FULL: &str = include_str!("../tests/fixtures/config/full.yaml");
const MALFORMED: &str = "capacity: [unclosed\nretention: {days: 30\n";

/// What a command that reads with `read` sees: the value, or the refusal it
/// exits 1 with.
fn command<T: std::fmt::Debug>(loaded: &Loaded, read: impl Fn(&UserConfig) -> T) -> String {
    match loaded.required() {
        Ok(u) => format!("{:#?}", read(&u)),
        Err(e) => format!("{:#?}", Err::<T, String>(e)),
    }
}

/// Every reader's view of `<root>/cfg/foremain/config.yaml`, with `<root>`
/// for the temporary directory.
fn readers(root: &Path) -> String {
    let cfg = root.join("cfg");
    let home = root.join("home");
    let fm = cfg.join("foremain");
    let (cfg_s, home_s) = (
        cfg.to_str().unwrap().to_owned(),
        home.to_str().unwrap().to_owned(),
    );
    let env = crate::hook::HookEnv::from_vars(&[
        ("HOME", home_s.as_str()),
        ("XDG_CONFIG_HOME", cfg_s.as_str()),
    ]);
    let loaded = crate::user_config::load(&foremain_sys::ctx::Vars::from_pairs([
        ("HOME", home_s.as_str()),
        ("XDG_CONFIG_HOME", cfg_s.as_str()),
    ]));
    let user = loaded.or_default();
    let mut out = String::new();
    let mut row = |key: &str, reader: &str, seen: String| {
        let _ = writeln!(out, "{key}  ({reader})\n{seen}");
    };
    row(
        "capacity.policy",
        "sessions::limits::policy_words",
        format!("{:#?}", crate::sessions::limits::policy_words(&user)),
    );
    row(
        "capacity.sign_in",
        "sessions::limits::sign_in_kind",
        format!("{:#?}", crate::sessions::limits::sign_in_kind(&user)),
    );
    row(
        "context",
        "sessions::budget::Ceilings::read",
        command(&loaded, crate::sessions::budget::Ceilings::from_config),
    );
    row(
        "sessions",
        "sessions::ctx::load_config",
        format!("{:#?}", crate::sessions::ctx::load_config(&loaded)),
    );
    row(
        "wait_in_turn.guard",
        "hook::wait::configured",
        format!("{:#?}", crate::hook::wait::configured(&env)),
    );
    row(
        "inchworm",
        "hook::inchworm::config",
        format!("{:#?}", crate::hook::inchworm::config(&env)),
    );
    row(
        "placement, machine",
        "hook::placement::config",
        format!("{:#?}", crate::hook::placement::config(&user)),
    );
    row(
        "peripheral.exec",
        "peripheral::exec_targets",
        command(&loaded, crate::peripheral::exec_targets),
    );
    row(
        "team.membership_check",
        "team_cmd::membership_check_on",
        format!("{:#?}", crate::team_cmd::membership_check_on(&user)),
    );
    row(
        "fun.max_tier",
        "fun_cmd::max_tier",
        format!("{:#?}", crate::fun_cmd::max_tier(&loaded)),
    );
    row(
        "serve, notify.include_text",
        "serve_cmd::conf",
        format!("{:#?}", crate::serve_cmd::conf(&loaded)),
    );
    row(
        "retention.days",
        "retention_cmd::period",
        format!("{:#?}", crate::retention_cmd::period(None, &loaded, &fm)),
    );
    row(
        "review.inchworm",
        "review::load",
        format!("{:#?}", crate::review::load(&loaded, None)),
    );
    row(
        "security.isolation",
        "doctor::isolation_required",
        command(&loaded, crate::doctor::isolation_required),
    );
    out.replace(root.to_str().unwrap(), "<root>")
}

fn case(name: &str, config: Option<&str>) -> String {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    fs::create_dir_all(root.join("cfg/foremain")).unwrap();
    if let Some(c) = config {
        fs::write(root.join("cfg/foremain/config.yaml"), c).unwrap();
    }
    format!("=== {name}\n{}", readers(&root))
}

#[test]
fn every_config_reader_sees_what_the_golden_file_records() {
    let path = format!(
        "{}/tests/fixtures/config-readers.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let got = [
        case("every key", Some(FULL)),
        case("malformed", Some(MALFORMED)),
        case("no file", None),
    ]
    .join("\n");
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        fs::write(&path, &got).unwrap();
    }
    let want = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        got, want,
        "a config reader sees something else; run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
}
