//! `foremain fun`: draws, odds, the on/off switch, stats, flashcard checks
//! and tier limits, through the binary.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_foremain");

fn cmd(home: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("FUN_PACKS", home.join("packs"))
        .env("FUN_SRC", home.join("src"))
        .env("NO_COLOR", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(home)
        .stdin(Stdio::null());
    c
}

fn run(home: &Path, args: &[&str]) -> Output {
    cmd(home).args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    assert!(
        o.status.success(),
        "exit {:?}: {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn pack(home: &Path, file: &str, body: &serde_json::Value) {
    let d = home.join("packs");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(file), body.to_string()).unwrap();
}

fn customs(home: &Path, n: usize) {
    let items: Vec<_> = (0..n)
        .map(|i| serde_json::json!({"name": format!("Unit {i}"), "rarity": "rare", "stats": {"grit": 7}, "ability": "Holds the line."}))
        .collect();
    pack(
        home,
        "units.json",
        &serde_json::json!({"kind": "custom", "items": items}),
    );
}

#[test]
fn a_draw_from_one_deck_deals_every_card_before_a_repeat() {
    let t = tempfile::tempdir().unwrap();
    customs(t.path(), 3);
    let mut seen: Vec<String> = (0..3)
        .map(|_| {
            let s = out(&run(t.path(), &["fun", "deal", "custom"]));
            assert!(s.contains("· custom card"), "{s}");
            assert!(s.contains("grit      ▰▰▰▰▰▰▰▱▱▱ 7"), "{s}");
            s.lines().find(|l| l.contains("Unit ")).unwrap().to_owned()
        })
        .collect();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "{seen:?}");
    let deal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(t.path().join("state/fun/deal.json")).unwrap())
            .unwrap();
    assert_eq!(deal["custom"]["n"], 3);
    assert!(t.path().join("state/fun/last.json").exists());
}

#[test]
fn a_fixed_seed_gives_the_same_card() {
    let t = tempfile::tempdir().unwrap();
    customs(t.path(), 9);
    let a = out(&run(t.path(), &["fun", "--seed", "42"]));
    std::fs::remove_dir_all(t.path().join("state")).unwrap();
    let b = out(&run(t.path(), &["fun", "--seed", "42"]));
    assert_eq!(a, b);
    assert!(a.starts_with('·'), "{a}");
}

#[test]
fn weights_are_kept_and_a_zero_weight_deck_is_not_drawn() {
    let t = tempfile::tempdir().unwrap();
    customs(t.path(), 2);
    let s = out(&run(t.path(), &["fun", "weights", "mind=0", "custom=3"]));
    assert_eq!(s.trim(), "mind=0 custom=3 card=1");
    assert_eq!(
        out(&run(t.path(), &["fun", "weights"])).trim(),
        "mind=0 custom=3 card=1"
    );
    for _ in 0..4 {
        assert!(out(&run(t.path(), &["fun"])).contains("· custom card"));
    }
    let o = run(t.path(), &["fun", "weights", "fresh=2"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
}

#[test]
fn off_silences_shell_start_cards_and_on_brings_them_back() {
    let t = tempfile::tempdir().unwrap();
    customs(t.path(), 2);
    out(&run(t.path(), &["fun", "off"]));
    assert!(t.path().join("config/fun/off").exists());
    assert_eq!(out(&run(t.path(), &["fun", "--at-most", "30m"])), "");
    out(&run(t.path(), &["fun", "on"]));
    assert!(!t.path().join("config/fun/off").exists());
    assert_ne!(out(&run(t.path(), &["fun", "--at-most", "30m"])), "");
    // One card was shown just now: none again within the window.
    assert_eq!(out(&run(t.path(), &["fun", "--at-most", "30m"])), "");
    let o = run(t.path(), &["fun", "--at-most", "soon"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn stats_count_the_built_in_mind_deck() {
    let t = tempfile::tempdir().unwrap();
    customs(t.path(), 4);
    let s = out(&run(t.path(), &["fun", "stats"]));
    let mind = s.lines().find(|l| l.starts_with("mind")).unwrap();
    let n: usize = mind.split_whitespace().nth(1).unwrap().parse().unwrap();
    // 24 in sample-minds.json and 1,012 of minds.json's 1,076 at or below
    // the default tier limit, `unusual`.
    assert_eq!(n, 1036, "{s}");
    assert!(s.contains("custom     4 cards, 4 before a repeat"), "{s}");
    assert!(s.contains("card       0 cards"), "{s}");
}

#[test]
fn profane_tiers_need_the_config_key() {
    let t = tempfile::tempdir().unwrap();
    let mind = |tier: &str| serde_json::json!({"who": "W", "source": "S", "quote": format!("a {tier} line"), "tier": tier});
    pack(
        t.path(),
        "m.json",
        &serde_json::json!({"kind": "mind", "items": [mind("scorching")]}),
    );
    // Only the shipped deck stays below the default limit.
    for _ in 0..6 {
        let s = out(&run(t.path(), &["fun", "deal", "mind"]));
        assert!(!s.contains("a scorching line"), "{s}");
    }
    std::fs::create_dir_all(t.path().join("config/foremain")).unwrap();
    std::fs::write(
        t.path().join("config/foremain/config.yaml"),
        "fun:\n  max_tier: scorching\n",
    )
    .unwrap();
    let s = out(&run(t.path(), &["fun", "stats"]));
    let mind = s.lines().find(|l| l.starts_with("mind")).unwrap();
    let all: usize = mind.split_whitespace().nth(1).unwrap().parse().unwrap();
    std::fs::write(
        t.path().join("config/foremain/config.yaml"),
        "fun:\n  max_tier: unusual\n",
    )
    .unwrap();
    let s = out(&run(t.path(), &["fun", "stats"]));
    let mind = s.lines().find(|l| l.starts_with("mind")).unwrap();
    let kept: usize = mind.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(all > kept, "{all} {kept}");
    std::fs::write(
        t.path().join("config/foremain/config.yaml"),
        "fun:\n  max_tier: loud\n",
    )
    .unwrap();
    let o = run(t.path(), &["fun", "stats"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "a")
        .env("GIT_AUTHOR_EMAIL", "a@example.com")
        .env("GIT_COMMITTER_NAME", "a")
        .env("GIT_COMMITTER_EMAIL", "a@example.com")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

#[test]
fn check_withholds_a_flashcard_whose_doc_changed() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("src/org-a/r");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("d.md"), "one\n").unwrap();
    std::fs::write(repo.join("e.md"), "two\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "docs"]);
    let blob_d = git(&repo, &["rev-parse", "HEAD:d.md"]);
    let blob_e = git(&repo, &["rev-parse", "HEAD:e.md"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let card = |title: &str, repo: &str, source: &str, blob: &str| serde_json::json!({"title": title, "idea": ["x"], "repo": repo, "source": source, "blob": blob, "status": "built"});
    pack(
        t.path(),
        "cards.json",
        &serde_json::json!({"kind": "card", "items": [
            card("Current", "org-a/r", "d.md", &blob_d),
            card("Stale", "org-a/r", "e.md", &blob_d),
            card("Gone", "org-a/r", "f.md", &blob_e),
            card("Elsewhere", "org-b/q", "d.md", &blob_d),
        ]}),
    );
    let s = out(&run(t.path(), &["fun", "check"]));
    assert!(s.contains("changed   Stale  (org-a/r e.md)"), "{s}");
    assert!(s.contains("gone      Gone  (org-a/r f.md)"), "{s}");
    assert!(s.contains("not here  Elsewhere  (org-b/q d.md)"), "{s}");
    assert!(s.contains("changed=1 gone=1 not here=1 ok=1\n"), "{s}");
    assert!(
        s.trim_end().ends_with("art: 1075 pictures, all pass"),
        "{s}"
    );
    let w: serde_json::Value =
        serde_json::from_slice(&std::fs::read(t.path().join("state/fun/withheld.json")).unwrap())
            .unwrap();
    assert_eq!(w["schema_version"], 1);
    let titles: Vec<&str> = w["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["source"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["e.md", "f.md"]);
    // Draws never show the two withheld cards.
    for _ in 0..8 {
        let s = out(&run(t.path(), &["fun", "deal", "card"]));
        assert!(!s.contains("Stale") && !s.contains("◇ Gone"), "{s}");
    }
}

#[test]
fn check_fails_on_broken_art_names_the_card_and_withholds_it() {
    let t = tempfile::tempdir().unwrap();
    pack(
        t.path(),
        "units.json",
        &serde_json::json!({"kind": "custom", "items": [
            {"name": "Plates", "art": ["  ~ ║ ~ ║", "  ~ ║ ~ ║", "  ~  ║~ ║"]},
            {"name": "Square", "art": ["+--+", "|  |", "+--+"]},
        ]}),
    );
    let o = run(t.path(), &["fun", "check"]);
    let s = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{s}");
    assert!(s.contains("units.json#0  custom \"Plates\""), "{s}");
    assert!(s.contains("line 1 col 5: width: U+2551"), "{s}");
    assert!(s.contains("line 3 col 6: drift:"), "{s}");
    assert!(!s.contains("Square"), "{s}");
    assert!(
        s.trim_end().ends_with(
            "art: FAILED, 1 of 1077 pictures break a rule; they are withheld until fixed"
        ),
        "{s}"
    );
    let w: serde_json::Value =
        serde_json::from_slice(&std::fs::read(t.path().join("state/fun/withheld.json")).unwrap())
            .unwrap();
    assert_eq!(w["art"][0]["deck"], "custom");
    assert_eq!(w["art"][0]["card"], "Plates");
    assert_eq!(w["art"][0]["art"], "  ~ ║ ~ ║\n  ~ ║ ~ ║\n  ~  ║~ ║");
    for _ in 0..6 {
        let s = out(&run(t.path(), &["fun", "deal", "custom"]));
        assert!(s.contains("Square") && !s.contains("Plates"), "{s}");
    }
}

#[test]
fn ci_ascii_art_reports_file_line_and_column() {
    let t = tempfile::tempdir().unwrap();
    let md = "# doc\n\n```\n+---+     +---+\n| a |---->| b |\n+---+     +----+\n```\n";
    std::fs::write(t.path().join("d.md"), md).unwrap();
    let o = run(t.path(), &["ci", "ascii-art", "d.md"]);
    let s = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{s}");
    assert!(s.contains("d.md:6:16: corner:"), "{s}");
    assert!(
        s.trim_end()
            .ends_with("ascii-art: FAILED, 1 finding(s) in 1 picture(s)"),
        "{s}"
    );
    std::fs::write(
        t.path().join("d.md"),
        "```\n+---+     +---+\n| a |---->| b |\n+---+     +---+\n```\n",
    )
    .unwrap();
    let s = out(&run(t.path(), &["ci", "ascii-art", "d.md"]));
    assert!(s.contains("1 picture(s) in 1 file(s), no findings"), "{s}");
}

#[test]
fn no_cards_says_where_packs_go() {
    let t = tempfile::tempdir().unwrap();
    let o = run(t.path(), &["fun", "deal", "custom"]);
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout), "");
    assert!(String::from_utf8_lossy(&o.stderr).contains("fun/packs"));
}
