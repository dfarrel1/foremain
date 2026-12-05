//! `guard.home-root` on commands as the hook parses them: a command that
//! would make a new entry in the home folder is refused with the path to
//! use instead; existing entries, deeper paths and bare words pass.

use foremain_core::guard::{Facts, GuardContext, GuardId, WorktreeKind, check_shell};

/// The home folder `/srv/u` holds `src`, `.cache` and `.bashrc`.
struct Home;

impl Facts for Home {
    fn worktree_kind(&self, _: &str) -> WorktreeKind {
        WorktreeKind::NotWorktree
    }
    fn read_text(&self, _: &str) -> Option<String> {
        None
    }
    fn exists(&self, path: &str) -> bool {
        ["/srv/u", "/srv/u/src", "/srv/u/.cache", "/srv/u/.bashrc"].contains(&path)
    }
}

fn ctx(cwd: &str) -> GuardContext {
    let mut c = GuardContext::new(cwd);
    c.home = Some("/srv/u".into());
    c
}

fn refused(cmd: &str, cwd: &str) -> Option<String> {
    check_shell(&foremain_shell::parse(cmd), &ctx(cwd), &Home)
        .filter(|r| r.guard == GuardId::HomeRoot)
        .map(|r| r.text)
}

#[test]
fn cargo_build_folders_in_the_home_folder_are_refused_with_where_to_build() {
    let wt = "/srv/u/src/proj";
    for c in [
        "CARGO_TARGET_DIR=~/c1-target cargo build --release",
        "export CARGO_TARGET_DIR=$HOME/c1-j14 && cargo test",
        "env CARGO_TARGET_DIR=/srv/u/c1-node1 cargo test",
        "cargo test --target-dir ~/c1-run7b",
        "cargo build --target-dir=${HOME}/c1-state/x",
    ] {
        let t = refused(c, wt).unwrap_or_else(|| panic!("not refused: {c}"));
        assert!(t.contains("leave CARGO_TARGET_DIR unset"), "{c}: {t}");
        assert!(
            t.contains("FOREMAIN_ALLOW=home-root FOREMAIN_REASON="),
            "{t}"
        );
    }
    assert!(
        refused("cargo build --target-dir=${HOME}/c1-state/x", wt)
            .unwrap()
            .contains("new entry in the home folder: /srv/u/c1-state\n")
    );
}

#[test]
fn folders_clones_worktrees_and_files_in_the_home_folder_are_refused() {
    for (c, cwd) in [
        ("mkdir -p ~/c1-state", "/tmp"),
        ("mkdir newdir", "/srv/u"),
        ("git clone https://example.org/x.git ~/x", "/tmp"),
        ("git -C ~/src/proj worktree add ~/wt-lane -b lane", "/tmp"),
        ("curl -sL -o ~/dl.tar.gz https://example.org/a", "/tmp"),
        ("echo /srv/u/src/wt > ~/proj.last-worktree", "/tmp"),
        ("printf x > notes.txt", "/srv/u"),
        ("git clone git@example.org:o/repo.git", "/srv/u"),
    ] {
        assert!(refused(c, cwd).is_some(), "not refused: {c} (in {cwd})");
    }
}

#[test]
fn existing_entries_deeper_paths_bare_words_and_stated_reasons_pass() {
    for (c, cwd) in [
        ("echo 'alias x=y' >> ~/.bashrc", "/tmp"),
        ("mkdir -p ~/src/github.com/o/r", "/tmp"),
        (
            "CARGO_TARGET_DIR=~/.cache/cargo-target/proj cargo build",
            "/tmp",
        ),
        ("cargo build", "/srv/u/src/proj"),
        ("ps -o pid,comm", "/srv/u"),
        ("mkdir -p /tmp/claude/scratch", "/srv/u"),
        ("git clone https://example.org/x.git", "/srv/u/src"),
        ("echo x > /dev/null", "/srv/u"),
        (
            "FOREMAIN_ALLOW=home-root FOREMAIN_REASON='the person asked for ~/notes' mkdir ~/notes",
            "/tmp",
        ),
    ] {
        assert_eq!(refused(c, cwd), None, "{c} (in {cwd})");
    }
    assert!(refused("FOREMAIN_ALLOW=home-root mkdir ~/notes", "/tmp").is_some());
}
