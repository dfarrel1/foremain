//! What each reader of the user config (`${XDG_CONFIG_HOME}/foremain/config.yaml`)
//! sees, for a file with every key, a malformed file and no file, recorded in
//! `tests/fixtures/config-readers.txt` (refactor plan step 1.5). The readers
//! are converted to one typed config one area at a time; this file fails when
//! a conversion changes what any of them sees. `FOREMAIN_UPDATE_GOLDEN=1`
//! accepts a deliberate change.
//!
//! `peripheral::resources::refresh_cache` parses with `hook::placement::config`
//! (the `placement` line) after resolving the directory its own way.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const FULL: &str = include_str!("../tests/fixtures/config/full.yaml");
const MALFORMED: &str = "capacity: [unclosed\nretention: {days: 30\n";

/// Every reader's view of `<root>/cfg/foremain/config.yaml`, with `<root>`
/// for the temporary directory.
fn readers(root: &Path) -> String {
    let cfg = root.join("cfg");
    let home = root.join("home");
    let fm = cfg.join("foremain");
    let file = fm.join("config.yaml");
    let (cfg_s, home_s) = (
        cfg.to_str().unwrap().to_owned(),
        home.to_str().unwrap().to_owned(),
    );
    let env = crate::hook::HookEnv::from_vars(&[
        ("HOME", home_s.as_str()),
        ("XDG_CONFIG_HOME", cfg_s.as_str()),
    ]);
    let paths = foremain_sys::paths::Paths::from_lookup(|k| match k {
        "HOME" => Some(home_s.clone()),
        "XDG_CONFIG_HOME" => Some(cfg_s.clone()),
        _ => None,
    });
    let text = fs::read_to_string(&file).unwrap_or_default();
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
        "context",
        "sessions::budget::Ceilings::read",
        format!("{:#?}", crate::sessions::budget::Ceilings::read(&cfg)),
    );
    row(
        "sessions",
        "sessions::ctx::load_config",
        format!("{:#?}", crate::sessions::ctx::load_config(&cfg)),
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
        format!("{:#?}", crate::hook::placement::config(&text)),
    );
    row(
        "peripheral.exec",
        "peripheral::exec_targets",
        format!("{:#?}", crate::peripheral::exec_targets(&user)),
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
        format!("{:#?}", crate::serve_cmd::conf(&paths)),
    );
    row(
        "retention.days",
        "retention_cmd::period",
        format!("{:#?}", crate::retention_cmd::period(None, &fm)),
    );
    row(
        "review.inchworm",
        "review::load",
        format!("{:#?}", crate::review::load(&cfg, None)),
    );
    row(
        "security.isolation",
        "doctor::isolation_required",
        format!("{:#?}", crate::doctor::isolation_required(&file)),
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
