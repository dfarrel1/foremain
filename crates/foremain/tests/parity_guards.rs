//! Phase 2, 3 and 9 parity gates (design 17): every case of the guard
//! test suites of the tool foremAIn replaces (the `agent-workflow` hook
//! suites `destructive-git-guard-tests.sh`,
//! `master-worktree-git-guard-tests.sh`,
//! `master-worktree-write-guard-tests.sh`, `docker-desktop-guard-tests.sh`
//! and `agent-reference-guard-tests.sh`), replayed through the Claude Code
//! hook input (phase 2), through the Codex CLI hook input (phase 3), and
//! through the pi extension's and Hermes's `pre_tool_call` input (phase 9)
//! to the built `foremain` binary, must get the same allow or refuse. Each
//! suite runs once per harness: `claude_code::<suite>`, `codex::<suite>`,
//! `pi::<suite>` and `hermes::<suite>`. An edit tool's write is sent as the
//! call that harness makes for it: Codex `apply_patch`, pi `write`/`edit`,
//! Hermes `write_file`/`patch` (see `Fixture::harness_input`).
//!
//! Transcription notes: absolute example paths under a home directory are
//! written under `/srv/x/` instead (the guards read them by text, so the
//! answer is the same); the fixture repos are built the way the original
//! suites build theirs. The original suites ran from the marker repo's main
//! worktree; the Claude Code input carries that as `cwd`.
//!
//! Deliberate changes listed in the design are tested separately at the end
//! of this file, after the replayed cases.

// The suites are case tables: long by nature, one row per case.
#![allow(clippy::too_many_lines, clippy::many_single_char_names)]

use crate::hook_fixture;

use hook_fixture::{Env, Fixture, Tally, V1_MARKER, git, init_repo};
use serde_json::json;

const WT: &str = "/srv/x/repo/.claude/worktrees/foo";

fn destructive_git_suite(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    // The replayed suite ran the destructive-git guard alone; in this repo
    // the main-checkout guard would also refuse a bare push or rebase, so it
    // is switched off here. Stash still sees a marker repo.
    f.set_marker(&format!("{V1_MARKER}master_readonly: false\n"));
    let mut t = Tally::default();
    let e = Env::default();
    let marker_cases: &[(&str, &str, &str)] = &[
        // == ALLOWED ==
        (
            "git push --force-with-lease",
            "allow",
            "git push --force-with-lease origin track/foo",
        ),
        ("git reset (soft, default)", "allow", "git reset HEAD~1"),
        ("git reset --soft", "allow", "git reset --soft HEAD~1"),
        ("git reset --mixed", "allow", "git reset --mixed"),
        ("git status", "allow", "git status"),
        ("git stash list (read-only)", "allow", "git stash list"),
        (
            "git stash show (read-only)",
            "allow",
            "git stash show stash@{0}",
        ),
        (
            "git restore --staged",
            "allow",
            "git restore --staged file.txt",
        ),
        ("git clean -n (dry-run)", "allow", "git clean -n"),
        ("rm -rf /tmp/foo (not .git)", "allow", "rm -rf /tmp/foo"),
        (
            "git worktree remove (no force)",
            "allow",
            "git worktree remove .claude/worktrees/foo",
        ),
        (
            "git rebase --abort (recovery)",
            "allow",
            "git rebase --abort",
        ),
        ("git rebase --continue", "allow", "git rebase --continue"),
        (
            "git branch -d (lowercase delete)",
            "allow",
            "git branch -d feature/merged",
        ),
        (
            "override on push -f",
            "allow",
            "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git push -f origin x",
        ),
        (
            "override on reset --hard",
            "allow",
            "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git reset --hard",
        ),
        (
            "AGENT_ override on reset --hard",
            "allow",
            "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git reset --hard",
        ),
        ("empty command", "allow", ""),
        // == DENIED ==
        ("git reset --hard", "deny", "git reset --hard origin/main"),
        (
            "git reset --hard via cd-chain",
            "deny",
            "cd /tmp && git reset --hard HEAD",
        ),
        ("git -C reset --hard", "deny", "git -C /repo reset --hard"),
        ("git push --force", "deny", "git push --force origin main"),
        ("git push -f", "deny", "git push -f origin main"),
        ("git branch -D", "deny", "git branch -D feature/abandoned"),
        ("git checkout .", "deny", "git checkout ."),
        ("git checkout -- .", "deny", "git checkout -- ."),
        ("git restore .", "deny", "git restore ."),
        ("git clean -fd", "deny", "git clean -fd"),
        ("rm -rf .git", "deny", "rm -rf .git"),
        (
            "git worktree remove --force",
            "deny",
            "git worktree remove --force .claude/worktrees/foo",
        ),
        ("git stash (bare, defaults to push)", "deny", "git stash"),
        ("git stash push", "deny", "git stash push -m wip"),
        ("git stash save", "deny", "git stash save 'context'"),
        ("git stash pop", "deny", "git stash pop"),
        ("git stash apply", "deny", "git stash apply stash@{0}"),
        ("git stash drop", "deny", "git stash drop stash@{1}"),
        ("git stash clear", "deny", "git stash clear"),
        ("git stash branch", "deny", "git stash branch recovery"),
        ("git stash create", "deny", "git stash create"),
        ("git stash store", "deny", "git stash store -m wip deadbeef"),
        (
            "git -C ... stash push",
            "deny",
            "git -C /repo stash push -m wip",
        ),
    ];
    for (label, want, cmd) in marker_cases {
        t.check(label, want, f.bash(&f.repo, cmd, &e), cmd);
    }
    // Non-Bash tool: allowed (no output, for every harness).
    let read_in = json!({"tool_name": "Read", "tool_input": {"file_path": "/x"}, "cwd": f.repo});
    let non_bash = if harness == "antigravity" {
        f.decide(&f.repo, &read_in, &e)
    } else {
        let o = f.hook("tool.before", &f.repo, &read_in, &e);
        if o.status.code() == Some(0) && o.stdout.is_empty() {
            "allow"
        } else {
            "deny"
        }
    };
    t.check("non-Bash tool produces no output", "allow", non_bash, "");
    // == REPO WITHOUT THE MARKER: stash is ordinary, the rest still refused ==
    let plain_cases: &[(&str, &str, &str)] = &[
        ("plain repo: git stash", "allow", "git stash"),
        ("plain repo: git stash pop", "allow", "git stash pop"),
        (
            "plain repo: git reset --hard still refused",
            "deny",
            "git reset --hard HEAD",
        ),
        (
            "plain repo: git push --force still refused",
            "deny",
            "git push --force origin main",
        ),
    ];
    for (label, want, cmd) in plain_cases {
        t.check(label, want, f.bash(&f.plain, cmd, &e), cmd);
    }
    // == THE PERSON'S OWN WIRED COPY WINS (no double delivery) ==
    // Only user-level settings count; a repo's settings never silence a guard.
    std::fs::create_dir_all(f.home.join(".claude")).unwrap();
    std::fs::write(
        f.home.join(".claude/settings.json"),
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"x/pretooluse-destructive-git-guard.sh"}]}]}}"#,
    )
    .unwrap();
    let plugin = Env {
        from_plugin: true,
        ..Env::default()
    };
    t.check(
        "person wires their own copy -> plugin copy silent",
        "allow",
        f.bash(&f.plain, "git reset --hard", &plugin),
        "",
    );
    t.finish("destructive-git", 47);
}

fn master_worktree_git_suite(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let mut t = Tally::default();
    let e = Env::default();
    let w = WT;
    let cases: Vec<(&str, &str, String)> = vec![
        // == ALLOWED (mutating git with -C worktree path) ==
        ("git -C worktree commit", "allow", format!("git -C {w} commit -m wip")),
        ("git -C worktree add", "allow", format!("git -C {w} add file.txt")),
        ("git -C worktree push", "allow", format!("git -C {w} push -u origin track/foo")),
        ("git -C worktree merge", "allow", format!("git -C {w} merge origin/main")),
        ("git -C worktree rebase", "allow", format!("git -C {w} rebase origin/main")),
        ("git -C worktree pull", "allow", format!("git -C {w} pull --rebase")),
        ("git -C worktree cherry-pick", "allow", format!("git -C {w} cherry-pick abc123")),
        ("git -C worktree revert", "allow", format!("git -C {w} revert HEAD")),
        ("git -C worktree am", "allow", format!("git -C {w} am < patch.mbox")),
        ("git -C worktree mv", "allow", format!("git -C {w} mv a b")),
        ("git -C worktree rm", "allow", format!("git -C {w} rm stale.txt")),
        ("git -C worktree apply", "allow", format!("git -C {w} apply patch.diff")),
        ("git -C worktree tag (create)", "allow", format!("git -C {w} tag wip-1")),
        ("git -C worktree chain commit + push", "allow", format!("git -C {w} commit -m x && git -C {w} push")),
        // == ALLOWED (read-only git or non-master cwd) ==
        ("git status (no cwd)", "allow", "git status".into()),
        ("git log", "allow", "git log --oneline -3".into()),
        ("git diff", "allow", "git diff HEAD".into()),
        ("git fetch", "allow", "git fetch origin".into()),
        ("git show", "allow", "git show HEAD".into()),
        ("git branch (list)", "allow", "git branch --list".into()),
        ("git branch --show-current", "allow", "git branch --show-current".into()),
        ("git branch -a", "allow", "git branch -a".into()),
        ("git tag (list)", "allow", "git tag --list".into()),
        ("git tag -l", "allow", "git tag -l 'v*'".into()),
        ("git worktree add (worktree itself)", "allow", format!("git -C /srv/x/repo worktree add {w} -b track/foo origin/main")),
        ("git worktree list", "allow", "git worktree list".into()),
        ("git worktree remove", "allow", "git worktree remove .claude/worktrees/foo".into()),
        ("git rev-parse", "allow", "git rev-parse HEAD".into()),
        ("git ls-files", "allow", "git ls-files".into()),
        ("git remote -v", "allow", "git remote -v".into()),
        ("git config user.name (read)", "allow", "git config user.name".into()),
        ("git stash list", "allow", "git stash list".into()),
        ("git stash show", "allow", "git stash show stash@{0}".into()),
        // == ALLOWED (no git at all / unrelated) ==
        ("plain ls", "allow", "ls -la".into()),
        ("find", "allow", "find . -name '*.rs'".into()),
        ("echo", "allow", "echo hello".into()),
        ("rm -rf /tmp/x", "allow", "rm -rf /tmp/x".into()),
        ("OBJC env-prefix + ansible", "allow", "OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ansible-playbook -i inventory/hosts.ini foo.yml".into()),
        ("githook-named-file (no git invocation)", "allow", "cat .git/HEAD".into()),
        // == ALLOWED (override sentinel) ==
        ("override on bare commit", "allow", "AGENT_ALLOW_MASTER_GIT_MUTATE=1 git commit -m fix".into()),
        ("override on bare push", "allow", "AGENT_ALLOW_MASTER_GIT_MUTATE=1 git push origin main".into()),
        ("override on add -A", "allow", "AGENT_ALLOW_MASTER_GIT_MUTATE=1 git add -A".into()),
        ("AGENT_ override on bare commit", "allow", "AGENT_ALLOW_MASTER_GIT_MUTATE=1 git commit -m fix".into()),
        // == DENIED (bare mutating git, no -C) ==
        ("bare git add", "deny", "git add file.txt".into()),
        ("bare git add -A", "deny", "git add -A".into()),
        ("bare git add .", "deny", "git add .".into()),
        ("bare git commit", "deny", "git commit -m wip".into()),
        ("bare git commit -s", "deny", "git commit -s -m wip".into()),
        ("bare git push", "deny", "git push".into()),
        ("bare git push origin", "deny", "git push origin track/foo".into()),
        ("bare git push -u", "deny", "git push -u origin track/foo".into()),
        ("bare git merge", "deny", "git merge origin/main".into()),
        ("bare git rebase", "deny", "git rebase origin/main".into()),
        ("bare git pull", "deny", "git pull --rebase".into()),
        ("bare git cherry-pick", "deny", "git cherry-pick abc123".into()),
        ("bare git revert", "deny", "git revert HEAD".into()),
        ("bare git am", "deny", "git am < patch.mbox".into()),
        ("bare git mv", "deny", "git mv a b".into()),
        ("bare git rm", "deny", "git rm stale.txt".into()),
        ("bare git apply", "deny", "git apply patch.diff".into()),
        // == DENIED (cd-chain pattern) ==
        // The targets do not exist, so the cd fails (or leaves the shell in
        // the main checkout after `;`): still refused under the persisted-cd
        // rule, which accepts only a cd into a real linked worktree.
        ("cd worktree && git add -A (cd-chain)", "deny", "cd .claude/worktrees/foo && git add -A && git commit -m wip".into()),
        ("cd absolute && git commit (cd-chain)", "deny", format!("cd {w} && git commit -m wip")),
        ("cd outside && git push (cd-chain)", "deny", "cd /tmp && git push origin x".into()),
        // == DENIED (-C points outside worktree dir) ==
        ("-C master root commit", "deny", "git -C /srv/x/repo commit -m fix".into()),
        ("-C tmp commit", "deny", "git -C /tmp commit -m fix".into()),
        ("-C random commit", "deny", "git -C ~/somewhere commit -m fix".into()),
        // == DENIED (chained: one safe + one bare) ==
        ("good then bare", "deny", "git -C /repo/.claude/worktrees/foo add file && git commit -m wip".into()),
        ("bare then good", "deny", "git add file && git -C /repo/.claude/worktrees/foo commit -m wip".into()),
        // == DENIED (allow-direction gaps) ==
        ("traversal-spoofed -C out of worktree", "deny", format!("git -C {w}/../.. commit -m spoof")),
        ("traversal-spoofed -C one level up", "deny", format!("git -C {w}/.. commit -m spoof")),
        ("second -C escapes the worktree", "deny", format!("git -C {w} -C .. commit -m x")),
        ("second -C absolute overrides the first", "deny", format!("git -C {w} -C /tmp commit -m x")),
        ("--git-dir= master git dir", "deny", "git --git-dir=/srv/x/repo/.git commit -m x".into()),
        ("--work-tree= master root", "deny", "git --work-tree=/srv/x/repo commit -m x".into()),
        ("--work-tree= master root with safe -C", "deny", format!("git --work-tree=/srv/x/repo -C {w} commit -m x")),
        ("quoted second -C (single)", "deny", format!("git -C {w} -C '..' commit -m x")),
        ("quoted second -C (double)", "deny", format!("git -C {w} -C \"..\" commit -m x")),
        ("quoted traversal hop", "deny", format!("git -C {w} -C '../..' commit -m x")),
        ("-P (short --no-pager)", "deny", "git -P commit -m x".into()),
        ("--bare", "deny", "git --bare commit -m x".into()),
        ("--literal-pathspecs", "deny", "git --literal-pathspecs commit -m x".into()),
        ("-c value with a space (double-quoted)", "deny", "git -c user.name=\"a b\" commit -m x".into()),
        ("-c value with a space (single-quoted)", "deny", "git -c 'user.name=a b' commit -m x".into()),
        ("-c whole arg quoted", "deny", "git -c \"user.name=a b\" commit -m x".into()),
        ("mid-word quoted traversal in -C", "deny", format!("git -C {w}/'..'/.. commit -m x")),
        ("mid-word double-quoted traversal in -C", "deny", format!("git -C {w}/\"..\"/.. commit -m x")),
        ("mid-word quoted traversal in second -C hop", "deny", format!("git -C {w} -C ../'..' commit -m x")),
        ("mid-word quoted traversal in --git-dir=", "deny", format!("git -C {w} --git-dir=/srv/x/repo/.git/worktrees/'..' commit -m x")),
        ("mid-word quoted traversal in --work-tree=", "deny", format!("git -C {w} --work-tree={w}/'..'/.. commit -m x")),
        ("second -C is an unexpanded variable", "deny", format!("git -C {w} -C $HOME commit -m x")),
        ("second -C is a quoted variable", "deny", format!("git -C {w} -C \"$X\" commit -m x")),
        ("second -C is a command substitution", "deny", format!("git -C {w} -C $(pwd) commit -m x")),
        ("second -C is a backtick substitution", "deny", format!("git -C {w} -C `pwd` commit -m x")),
        ("--work-tree= is an unexpanded variable", "deny", format!("git -C {w} --work-tree=$X commit -m x")),
        ("--git-dir= is an unexpanded variable", "deny", format!("git -C {w} --git-dir=$X commit -m x")),
        // == STILL ALLOWED (the same shapes, staying inside a worktree) ==
        ("mid-word quoted subdir stays inside", "allow", format!("git -C {w}/'sub dir' commit -m x")),
        ("quoted second hop stays inside", "allow", format!("git -C {w} -C '../bar' commit -m x")),
        ("-C worktree subdir", "allow", format!("git -C {w}/sub commit -m x")),
        ("-C worktree with trailing slash", "allow", format!("git -C {w}/ commit -m x")),
        ("second -C stays inside worktrees", "allow", format!("git -C {w} -C ../bar commit -m x")),
        ("--no-pager before -C worktree", "allow", format!("git --no-pager -C {w} commit -m x")),
        ("-c flag with = before -C worktree", "allow", format!("git -c user.name=t -C {w} commit -m x")),
        ("-c quoted value before -C worktree", "allow", format!("git -c user.name=\"a b\" -C {w} commit -m x")),
        ("quoted -C worktree path", "allow", format!("git -C '{w}' commit -m x")),
        ("-C worktree path containing a space", "allow", "git -C \"/srv/x/my repo/.claude/worktrees/foo\" commit -m x".into()),
        ("git --version (flags only)", "allow", "git --version".into()),
        ("git --help (flags only)", "allow", "git --help".into()),
        // == LINKED-WORKTREE OVERRIDES ==
        ("--git-dir= the worktree's real git dir", "allow", format!("git -C {w} --git-dir=/srv/x/repo/.git/worktrees/foo commit -m x")),
        ("--git-dir=.git relative to -C", "allow", format!("git -C {w} --git-dir=.git commit -m x")),
        ("--work-tree=. relative to -C", "allow", format!("git -C {w} --work-tree=. commit -m x")),
        ("--work-tree=. with no -C still denied", "deny", "git --work-tree=. commit -m x".into()),
    ];
    for (label, want, cmd) in &cases {
        t.check(label, want, f.bash(&f.repo, cmd, &e), cmd);
    }

    // == EXTERNAL LINKED WORKTREES ==
    let scratch = f.root.join("scratch");
    init_repo(&scratch.join("main"));
    git(
        &scratch.join("main"),
        &[
            "worktree",
            "add",
            "-q",
            scratch.join("ext-wt").to_str().unwrap(),
        ],
    );
    std::fs::create_dir_all(scratch.join("ext-wt/sub")).unwrap();
    let s = scratch.display();
    let ext: Vec<(&str, &str, String)> = vec![
        (
            "-C external linked worktree commit",
            "allow",
            format!("git -C {s}/ext-wt commit -s -m wip"),
        ),
        (
            "-C external linked worktree add -A",
            "allow",
            format!("git -C {s}/ext-wt add -A"),
        ),
        (
            "-C external linked worktree apply --3way",
            "allow",
            format!("git -C {s}/ext-wt apply --3way patch.diff"),
        ),
        (
            "-C external linked worktree push",
            "allow",
            format!("git -C {s}/ext-wt push -u origin track/x"),
        ),
        (
            "-C subdir of external linked worktree",
            "allow",
            format!("git -C {s}/ext-wt/sub commit -m wip"),
        ),
        (
            "-C scratch MAIN worktree still denied",
            "deny",
            format!("git -C {s}/main commit -m wip"),
        ),
        (
            "-C existing non-repo dir still denied",
            "deny",
            format!("git -C {s} commit -m wip"),
        ),
        (
            "-C this repo's master root still denied",
            "deny",
            format!("git -C {} commit -m wip", f.repo.display()),
        ),
    ];
    for (label, want, cmd) in &ext {
        t.check(label, want, f.bash(&f.repo, cmd, &e), cmd);
    }

    // == QUOTED HEREDOC BODIES + STRING LITERALS ==
    // == COMMENTS + QUOTE-STATE DIVERGENCE ==
    let shapes: &[(&str, &str, &str)] = &[
        (
            "git text only inside quoted heredoc body",
            "allow",
            "cat <<'EOF' > /tmp/gg-heredoc-test\ngit commit -m wip\ngit push origin main\nEOF",
        ),
        (
            "git text inside <<-'DOC' tab-indented body",
            "allow",
            "cat <<-'DOC' > /tmp/gg-heredoc-test\n\tgit add -A\n\tDOC",
        ),
        (
            "safe -C commit + heredoc-embedded git text",
            "allow",
            "git -C /srv/x/repo/.claude/worktrees/foo commit -m x\ncat <<'MSG'\ngit add -A\nMSG",
        ),
        (
            "bare git AFTER heredoc terminator still denied",
            "deny",
            "cat <<'EOF' > /tmp/gg-heredoc-test\ngit commit -m inside\nEOF\ngit commit -m real",
        ),
        (
            "separator inside double-quoted literal",
            "allow",
            "echo \"run; git commit -m x later\"",
        ),
        (
            "git text inside single-quoted literal",
            "allow",
            "echo 'then git push origin main'",
        ),
        (
            "command position after && still detected",
            "deny",
            "true && git commit -m wip",
        ),
        (
            "command position after pipe still detected",
            "deny",
            "cat patch.diff | git apply",
        ),
        (
            "bare git after apostrophe-in-comment line",
            "deny",
            "# don't touch master\ngit add -A",
        ),
        (
            "bare git after trailing apostrophe comment",
            "deny",
            "git -C /r/.claude/worktrees/x commit -m ok # it's fine\ngit push origin main",
        ),
        (
            "git text inside a comment only",
            "allow",
            "# run git commit later\necho hi",
        ),
        (
            "hash mid-word is not a comment",
            "deny",
            "echo msg#tag && git commit -m wip",
        ),
        (
            "bare git after unquoted-heredoc apostrophe",
            "deny",
            "cat <<EOF > /tmp/gg-heredoc-test\ndon't\nEOF\ngit commit -m x",
        ),
        (
            "unquoted heredoc body still scanned",
            "deny",
            "cat <<EOF > /tmp/gg-heredoc-test\ngit commit -m x\nEOF",
        ),
        (
            "quoted heredoc apostrophe body still dropped",
            "allow",
            "cat <<'EOF' > /tmp/gg-heredoc-test\ndon't run git commit here\nEOF",
        ),
        (
            "heredoc opener inside string literal is data",
            "deny",
            "echo \"docs use <<'EOF' style\"\ngit commit -m x\nEOF",
        ),
        (
            "bare git after ANSI-C escaped-apostrophe string",
            "deny",
            "echo $'don\\'t stop'\ngit commit -m x",
        ),
        (
            "separator inside ANSI-C string literal",
            "allow",
            "echo $'x; git commit -m y'",
        ),
        (
            "bare git after backslash-heredoc apostrophe",
            "deny",
            "cat <<\\EOF > /tmp/gg-heredoc-test\ndon't\nEOF\ngit commit -m x",
        ),
        (
            "git text inside backslash-heredoc body dropped",
            "allow",
            "cat <<\\EOF > /tmp/gg-heredoc-test\ngit commit -m inside\nEOF",
        ),
        (
            "bare git after herestring <<< 'word'",
            "deny",
            "read -r b <<< 'value'\ngit commit -m x",
        ),
        (
            "bare git between <<<'EOF' and stray EOF line",
            "deny",
            "cat <<<'EOF'\ngit commit -m x\nEOF",
        ),
        (
            "git text inside herestring word",
            "allow",
            "grep -q x <<< \"then git push origin main\"",
        ),
        (
            "bare git after dashed-delimiter heredoc",
            "deny",
            "cat <<'E-O-F' > /tmp/gg-heredoc-test\ndon't\nE-O-F\ngit commit -m x",
        ),
        (
            "git text inside dashed-delimiter quoted body",
            "allow",
            "cat <<'E-O-F' > /tmp/gg-heredoc-test\ngit commit -m inside\nE-O-F",
        ),
        (
            "bare git after arithmetic left-shift",
            "deny",
            "echo $((1<<2))\ngit commit -m x",
        ),
        (
            "safe -C commit after arithmetic left-shift",
            "allow",
            "echo $((1<<2))\ngit -C /r/.claude/worktrees/x commit -m ok",
        ),
        (
            "bare git after digit-delimiter heredoc",
            "deny",
            "cat <<2 > /tmp/gg-heredoc-test\ndon't\n2\ngit commit -m x",
        ),
        (
            "safe -C commit after digit-delimiter heredoc",
            "allow",
            "cat <<2 > /tmp/gg-heredoc-test\ndon't\n2\ngit -C /r/.claude/worktrees/x commit -m ok",
        ),
        (
            "bare git after empty-delimiter heredoc",
            "deny",
            "cat <<'' > /tmp/gg-heredoc-test\ndon't run git commit here\n\ngit commit -m x",
        ),
        (
            "git text inside empty-delimiter quoted body",
            "allow",
            "cat <<'' > /tmp/gg-heredoc-test\ngit commit -m inside\n\necho done",
        ),
        (
            "compound bare git in unquoted heredoc body",
            "deny",
            "bash <<EOF\ntrue; git commit -m x\nEOF",
        ),
        (
            "safe-prefix then bare git in unquoted body",
            "deny",
            "bash <<EOF\ngit -C /r/.claude/worktrees/x add f; git commit -m x\nEOF",
        ),
        (
            "two safe -C commands on one unquoted body line",
            "allow",
            "bash <<EOF\ngit -C /r/.claude/worktrees/x add f; git -C /r/.claude/worktrees/x commit -m x\nEOF",
        ),
        (
            "bare git after escaped-backslash ANSI string",
            "deny",
            "echo \\\\$'don\\'t stop'\ngit commit -m x",
        ),
        (
            "escaped-dollar plain-quoted separator is data",
            "allow",
            "echo \\$'x; git commit -m y'",
        ),
    ];
    for (label, want, cmd) in shapes {
        t.check(label, want, f.bash(&f.repo, cmd, &e), cmd);
    }

    // == MARKER GATING ==
    t.check(
        "repo without the marker: guard off",
        "allow",
        f.bash(&f.plain, "git commit -m x", &e),
        "",
    );
    f.set_marker(&format!("{V1_MARKER}master_readonly: false\n"));
    t.check(
        "master_readonly: false switches the guard off",
        "allow",
        f.bash(&f.repo, "git commit -m x", &e),
        "",
    );
    f.set_marker("worktrees_dir: wt\n");
    t.check(
        "custom worktrees_dir accepted",
        "allow",
        f.bash(&f.repo, "git -C /srv/x/repo/wt/foo commit -m x", &e),
        "",
    );
    t.check(
        "default dir refused under custom worktrees_dir",
        "deny",
        f.bash(&f.repo, &format!("git -C {w} commit -m x"), &e),
        "",
    );
    f.set_marker(V1_MARKER);

    // == NON-BASH PASSTHROUGH ==
    for (label, input) in [
        (
            "Non-Bash tool produces no output",
            json!({"tool_name": "Read", "tool_input": {"file_path": "/x"}, "cwd": f.repo}),
        ),
        (
            "Edit tool on a path outside the repo",
            json!({"tool_name": "Edit", "tool_input": {"file_path": "/x", "old_string": "a", "new_string": "b"}, "cwd": f.repo}),
        ),
    ] {
        let allowed = if harness == "antigravity" {
            f.decide(&f.repo, &input, &e)
        } else {
            let o = f.hook("tool.before", &f.repo, &input, &e);
            if o.status.code() == Some(0) && o.stdout.is_empty() {
                "allow"
            } else {
                "deny"
            }
        };
        t.check(label, "allow", allowed, "");
    }
    t.finish("master-worktree-git", 161);
}

fn master_worktree_write_suite(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let mut t = Tally::default();
    let m = f.repo.display().to_string();
    let edit = |tool: &str, path: &str, env: &Env| {
        f.decide(
            &f.repo,
            &json!({"tool_name": tool, "tool_input": {"file_path": path}, "cwd": f.repo}),
            env,
        )
    };
    let e = Env::default();
    let home = f.home.display().to_string();
    let cases: Vec<(&str, &str, &str, String)> = vec![
        (
            "Edit a master file",
            "deny",
            "Edit",
            format!("{m}/CLAUDE.md"),
        ),
        (
            "Write a master file",
            "deny",
            "Write",
            format!("{m}/docs/design/foo.md"),
        ),
        (
            "MultiEdit a master file",
            "deny",
            "MultiEdit",
            format!("{m}/ops/work/main.go"),
        ),
        (
            "Edit a master root file",
            "deny",
            "Edit",
            format!("{m}/README.md"),
        ),
        (
            "Edit a nested master file",
            "deny",
            "Edit",
            format!("{m}/docs/project/active-work/tracks/foo.yaml"),
        ),
        (
            "Edit inside a worktree",
            "allow",
            "Edit",
            format!("{m}/.claude/worktrees/foo/CLAUDE.md"),
        ),
        (
            "Write inside a worktree",
            "allow",
            "Write",
            format!("{m}/.claude/worktrees/bar/baz.txt"),
        ),
        (
            "MultiEdit inside a worktree",
            "allow",
            "MultiEdit",
            format!("{m}/.claude/worktrees/x/y.go"),
        ),
        (
            "Edit a /tmp file",
            "allow",
            "Edit",
            "/tmp/scratch.txt".into(),
        ),
        (
            "Write to user home",
            "allow",
            "Write",
            format!("{home}/.claude/projects/foo/memory/bar.md"),
        ),
        (
            "Bash tool (handled by sibling guard)",
            "allow",
            "Bash",
            format!("{m}/CLAUDE.md"),
        ),
        (
            "Read tool (read-only)",
            "allow",
            "Read",
            format!("{m}/CLAUDE.md"),
        ),
    ];
    for (label, want, tool, path) in &cases {
        t.check(label, want, edit(tool, path, &e), path);
    }
    t.check(
        "override env var allows master write",
        "allow",
        edit(
            "Edit",
            &format!("{m}/CLAUDE.md"),
            &Env::default().var("AGENT_ALLOW_MASTER_WRITE", "1"),
        ),
        "",
    );
    t.check(
        "AGENT_ alias allows master write",
        "allow",
        edit(
            "Edit",
            &format!("{m}/CLAUDE.md"),
            &Env::default().var("AGENT_ALLOW_MASTER_WRITE", "1"),
        ),
        "",
    );
    let plain = f.decide(
        &f.plain,
        &json!({"tool_name": "Edit", "tool_input": {"file_path": f.plain.join("README.md")}, "cwd": f.plain}),
        &e,
    );
    t.check("repo without the marker: guard off", "allow", plain, "");
    t.finish("master-worktree-write", 15);
}

fn docker_desktop_suite(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let mut t = Tally::default();
    let mk = |name: &str| {
        let h = f.root.join(name);
        std::fs::create_dir_all(&h).unwrap();
        h
    };
    let clean = mk("clean-home");
    let optout = mk("optout-home");
    std::fs::create_dir_all(optout.join(".config/agent-workflow")).unwrap();
    std::fs::write(
        optout.join(".config/agent-workflow/docker-desktop-allowed"),
        "",
    )
    .unwrap();
    let legacy = mk("legacy-home");
    std::fs::create_dir_all(legacy.join(".legacy/state")).unwrap();
    std::fs::write(legacy.join(".legacy/state/docker-desktop-allowed"), "").unwrap();
    let optin = mk("optin-home");
    std::fs::create_dir_all(optin.join(".config/agent-workflow")).unwrap();
    std::fs::write(
        optin.join(".config/agent-workflow/docker-desktop-guard"),
        "",
    )
    .unwrap();

    // Mirrors the suite's knobs: TEST_HOME, TEST_GUARD, TEST_ENV_OK, TEST_SENTINELS.
    let env =
        |home: &std::path::Path, guard: Option<&str>, ok: Option<&str>, sentinels: Option<&str>| {
            let mut e = Env {
                home: Some(home.to_path_buf()),
                no_xdg_config: true,
                ..Env::default()
            };
            if let Some(g) = guard {
                e = e.var("AGENT_DOCKER_DESKTOP_GUARD", g);
            }
            if let Some(k) = ok {
                e = e.var(k, "1");
            }
            if let Some(s) = sentinels {
                e = e.var("AGENT_DOCKER_DESKTOP_SENTINELS", s);
            }
            e
        };
    let on = env(&clean, Some("on"), None, None);
    let cases: &[(&str, &str, &str)] = &[
        ("plain docker cli", "allow", "docker ps"),
        (
            "docker compose config",
            "allow",
            "docker compose -f x.yml config",
        ),
        (
            "docker build (daemon-down no-op)",
            "allow",
            "docker build -t foo .",
        ),
        (
            "open unrelated app",
            "allow",
            "open -a Safari https://example.com",
        ),
        ("open a file", "allow", "open /tmp/report.html"),
        (
            "mention in string (grep)",
            "allow",
            "grep -r 'docker daemon' docs/",
        ),
        (
            "docker desktop status (not start)",
            "allow",
            "docker desktop status",
        ),
        ("colima status", "allow", "colima status"),
        (
            "operator override",
            "allow",
            "AGENT_ALLOW_DOCKER_DESKTOP=1 open -a Docker",
        ),
        (
            "operator override (AGENT_ alias)",
            "allow",
            "AGENT_ALLOW_DOCKER_DESKTOP=1 open -a Docker",
        ),
        ("open -a Docker", "deny", "open -a Docker"),
        (
            "open -a Docker chained",
            "deny",
            "open -a Docker 2>/dev/null && echo up",
        ),
        (
            "open -a 'Docker Desktop' quoted",
            "deny",
            "open -a \"Docker Desktop\"",
        ),
        (
            "open Docker.app path",
            "deny",
            "open /Applications/Docker.app",
        ),
        (
            "open -g -a Docker.app",
            "deny",
            "open -g -a /Applications/Docker.app",
        ),
        ("docker desktop start", "deny", "docker desktop start"),
        ("colima start", "deny", "colima start --cpu 4"),
        ("limactl start", "deny", "limactl start default"),
        ("orb start", "deny", "orb start"),
        (
            "mid-chain launch",
            "deny",
            "echo hi; open -a Docker; echo bye",
        ),
        (
            "subshell-paren launch",
            "deny",
            "ls -d /Applications/Docker.app 2>/dev/null && (open -a Docker 2>&1 && echo \"start requested\") || echo \"no Docker.app\"",
        ),
        ("backtick launch", "deny", "echo `open -a Docker`"),
        ("subshell colima", "deny", "(colima start)"),
    ];
    for (label, want, cmd) in cases {
        t.check(label, want, f.bash(&f.repo, cmd, &on), cmd);
    }
    let d = "open -a Docker";
    let runs: Vec<(&str, &str, &str, Env)> = vec![
        (
            "env opt-out allows launch",
            "allow",
            d,
            env(&clean, Some("on"), Some("AGENT_DOCKER_DESKTOP_OK"), None),
        ),
        (
            "env opt-out (AGENT_ alias)",
            "allow",
            d,
            env(&clean, Some("on"), Some("AGENT_DOCKER_DESKTOP_OK"), None),
        ),
        (
            "marker-file opt-out allows launch",
            "allow",
            d,
            env(&optout, Some("on"), None, None),
        ),
        (
            "legacy sentinel not honoured unless listed",
            "deny",
            d,
            env(&legacy, Some("on"), None, None),
        ),
        (
            "legacy sentinel listed in AGENT_DOCKER_DESKTOP_SENTINELS",
            "allow",
            d,
            env(
                &legacy,
                Some("on"),
                None,
                Some("~/.legacy/state/docker-desktop-allowed"),
            ),
        ),
        (
            "re-armed after opt-out removed",
            "deny",
            d,
            env(&clean, Some("on"), None, None),
        ),
        (
            "unset: off by default",
            "allow",
            d,
            env(&clean, None, None, None),
        ),
        (
            "unset: colima start allowed",
            "allow",
            "colima start",
            env(&clean, None, None, None),
        ),
        (
            "sentinel file turns it on",
            "deny",
            d,
            env(&optin, None, None, None),
        ),
        (
            "env off beats the sentinel file",
            "allow",
            d,
            env(&optin, Some("off"), None, None),
        ),
    ];
    for (label, want, cmd, e) in &runs {
        t.check(label, want, f.bash(&f.repo, cmd, e), cmd);
    }
    f.set_marker("version: 1\ncontainer_vm_guard: on\n");
    t.check(
        "marker key turns it on",
        "deny",
        f.bash(&f.repo, "colima start", &env(&clean, None, None, None)),
        "",
    );
    t.check(
        "env off beats the marker key",
        "allow",
        f.bash(
            &f.repo,
            "colima start",
            &env(&clean, Some("off"), None, None),
        ),
        "",
    );
    f.set_marker(V1_MARKER);
    t.finish("docker-desktop", 35);
}

/// Public vendor domains the agent-reference guard refuses; named here
/// because the suite under replay names them.
const SESSION_URL: &str = "https://claude.ai/code/session_01"; // no-personal: allow
const LINK: &str = "https://claude.ai/code/x"; // no-personal: allow
const VENDOR: &str = "anthropic.com"; // no-personal: allow
const TRAILER: &str = "Co-Authored-By: Claude Opus <noreply@anthropic.com>"; // no-personal: allow
const TRAILER_SHORT: &str = "Co-Authored-By: Claude <noreply@anthropic.com>"; // no-personal: allow

fn agent_reference_suite(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    // The replayed suite ran the agent-reference guard alone; the bare
    // commits below would also meet the main-checkout guard, so it is
    // switched off for this suite.
    let ro_off = "master_readonly: false\n";
    f.set_marker(&format!("{V1_MARKER}{ro_off}"));
    let mut t = Tally::default();
    let files = f.root.join("msgs");
    std::fs::create_dir_all(&files).unwrap();
    let bad = files.join("bad");
    std::fs::write(
        &bad,
        format!("fix: y\n\n[track: t]\n\nClaude-Session: {SESSION_URL}\n"),
    )
    .unwrap();
    let good = files.join("good");
    std::fs::write(&good, "fix: y\n\n[track: t]\n\nSigned-off-by: a <a@b>\n").unwrap();
    let trailer_file = files.join("trailer");
    std::fs::write(&trailer_file, format!("fix: y\n\n{TRAILER_SHORT}\n")).unwrap();
    let (bad, good, tf) = (bad.display(), good.display(), trailer_file.display());
    let trailer_msg = format!("fix: z\n\n{TRAILER}");
    let mode = |m: Option<&str>| match m {
        Some(v) => Env::default().var("AGENT_REFERENCE_GUARD", v),
        None => Env::default(),
    };
    let on = mode(Some("on"));
    let cases: Vec<(&str, &str, String)> = vec![
        (
            "commit -m with the session trailer",
            "deny",
            format!("git -C /w commit -s -m \"fix: x\n\nClaude-Session: {SESSION_URL}\""),
        ),
        (
            "commit -m with a bare session link",
            "deny",
            format!("git commit -m \"see {LINK}\""),
        ),
        (
            "commit -m with the vendor domain",
            "deny",
            format!("git -C /w commit -m \"ref {VENDOR}/x\""),
        ),
        (
            "commit -F pointing at a dirty file",
            "deny",
            format!("git -C /w commit -s -F {bad}"),
        ),
        (
            "gh pr create --body with the URL",
            "deny",
            format!("gh pr create --body \"{LINK}\""),
        ),
        (
            "gh pr edit --body-file (dirty)",
            "deny",
            format!("gh pr edit 1 --body-file {bad}"),
        ),
        (
            "git tag -m",
            "deny",
            format!("git tag -a v1 -m \"{}\"", &LINK[8..17]),
        ),
        (
            "clean commit -F",
            "allow",
            format!("git -C /w commit -s -F {good}"),
        ),
        (
            "clean inline commit",
            "allow",
            "git -C /w commit -s -m \"fix: z [track: t]\"".into(),
        ),
        (
            "reading history for the pattern",
            "allow",
            format!("git log -1 --format=%B | grep {}", &LINK[8..17]),
        ),
        (
            "grepping docs for the pattern",
            "allow",
            format!("grep -rn \"{}\" docs/", &LINK[8..17]),
        ),
        (
            "clean gh pr create",
            "allow",
            "gh pr create --title x --body \"does a thing\"".into(),
        ),
        ("unrelated command", "allow", "ls -la".into()),
        ("git status", "allow", "git -C /w status --short".into()),
        (
            "on: co-author trailer inline",
            "allow",
            format!("git commit -m \"{trailer_msg}\""),
        ),
        (
            "on: co-author trailer in -F file",
            "allow",
            format!("git commit -F {tf}"),
        ),
        (
            "on: trailer does not hide a session URL",
            "deny",
            format!("git commit -m \"{trailer_msg}\nsee {LINK}\""),
        ),
        (
            "override in the command",
            "allow",
            format!("AGENT_ALLOW_AGENT_REFS=1 git commit -m \"docs: link {VENDOR}/sdk\""),
        ),
        (
            "override (AGENT_ alias)",
            "allow",
            format!("AGENT_ALLOW_AGENT_REFS=1 git commit -m \"docs: link {VENDOR}/sdk\""),
        ),
    ];
    for (label, want, cmd) in &cases {
        t.check(label, want, f.bash(&f.repo, cmd, &on), cmd);
    }
    let strict = mode(Some("strict"));
    t.check(
        "strict: co-author trailer inline",
        "deny",
        f.bash(
            &f.repo,
            &format!("git commit -m \"{trailer_msg}\""),
            &strict,
        ),
        "",
    );
    t.check(
        "strict: co-author trailer in -F file",
        "deny",
        f.bash(&f.repo, &format!("git commit -F {tf}"), &strict),
        "",
    );
    let unset = mode(None);
    let link_commit = format!("git commit -m \"see {LINK}\"");
    let trailer_commit = format!("git commit -m \"{trailer_msg}\"");
    t.check(
        "unset: off by default",
        "allow",
        f.bash(&f.repo, &link_commit, &unset),
        "",
    );
    t.check(
        "unset: trailer allowed",
        "allow",
        f.bash(&f.repo, &trailer_commit, &unset),
        "",
    );
    f.set_marker(&format!("version: 1\nagent_refs: refuse\n{ro_off}"));
    t.check(
        "marker agent_refs: refuse turns it on",
        "deny",
        f.bash(&f.repo, &link_commit, &unset),
        "",
    );
    t.check(
        "marker on: trailer still allowed",
        "allow",
        f.bash(&f.repo, &trailer_commit, &unset),
        "",
    );
    f.set_marker(&format!("version: 1\nagent_refs: strict\n{ro_off}"));
    t.check(
        "marker agent_refs: strict refuses trailer",
        "deny",
        f.bash(&f.repo, &trailer_commit, &unset),
        "",
    );
    t.check(
        "env off beats the marker",
        "allow",
        f.bash(&f.repo, &link_commit, &mode(Some("off"))),
        "",
    );
    f.set_marker(V1_MARKER);
    t.finish("agent-reference", 27);
}

// ---------------------------------------------------------------------------
// Deliberate changes (design 17, phase 2 row; design 9 and 13.6 AW-02).
// ---------------------------------------------------------------------------

/// A `cd` into a real linked worktree, earlier in the command or persisted
/// by the harness as the session's directory, is accepted for mutating git.
/// The tool replaced refused every bare mutating git command.
fn deliberate_persisted_cd_into_a_linked_worktree_is_allowed(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let wt = f.repo.join(".claude/worktrees/real");
    git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/real",
            wt.to_str().unwrap(),
        ],
    );
    let e = Env::default();
    let w = wt.display();
    assert_eq!(
        f.bash(
            &f.repo,
            &format!("cd {w} && git add -A && git commit -m wip"),
            &e
        ),
        "allow"
    );
    assert_eq!(
        f.bash(
            &f.repo,
            "cd .claude/worktrees/real && git commit -m wip",
            &e
        ),
        "allow"
    );
    // The session's persisted directory is the linked worktree.
    assert_eq!(f.bash(&wt, "git commit -m wip", &e), "allow");
    // Still refused: a cd that leaves it, a cd that cannot be read, the main checkout.
    assert_eq!(
        f.bash(
            &wt,
            &format!("cd {} && git commit -m x", f.repo.display()),
            &e
        ),
        "deny"
    );
    assert_eq!(f.bash(&f.repo, "cd \"$WT\" && git commit -m x", &e), "deny");
    assert_eq!(
        f.bash(&f.repo, &format!("cd {w} || git commit -m x"), &e),
        "deny"
    );
}

/// The agent-reference guard reads message text only (13.6 AW-02): a
/// reference elsewhere on the command line is not refused.
fn deliberate_agent_refs_read_message_text_only(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let on = Env::default().var("AGENT_REFERENCE_GUARD", "on");
    let host = &LINK[8..17];
    assert_eq!(
        f.bash(
            &f.plain,
            &format!("git commit -m ok && grep -rn {host} docs/"),
            &on
        ),
        "allow"
    );
    assert_eq!(
        f.bash(&f.plain, &format!("git commit -m \"see {LINK}\""), &on),
        "deny"
    );
    // A message written through a here-document to -F - is message text.
    assert_eq!(
        f.bash(
            &f.plain,
            &format!("git commit -F - <<'EOF'\nfix\n\nsee {LINK}\nEOF"),
            &on
        ),
        "deny"
    );
    // So is a message built by command substitution.
    assert_eq!(
        f.bash(
            &f.plain,
            &format!("git commit -m \"$(cat <<'EOF'\nfix\n\nsee {LINK}\nEOF\n)\""),
            &on
        ),
        "deny"
    );
}

/// Message text in forms the replayed suite never tried: clustered short
/// options (`-am`, `-sm`), `gh`'s global `-R`, and the other `gh pr`
/// commands that write pull-request or merge-commit text.
fn agent_refs_read_clusters_and_every_gh_pr_text(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let on = Env::default().var("AGENT_REFERENCE_GUARD", "on");
    for cmd in [
        format!("git commit -am \"see {LINK}\""),
        format!("git commit -sm \"see {LINK}\""),
        format!("git commit -asm\"see {LINK}\""),
        format!("gh -R o/r pr create --title t --body \"{LINK}\""),
        format!("gh pr merge 7 --squash --body \"{LINK}\""),
        format!("gh pr merge 7 --subject \"{LINK}\""),
        format!("gh pr comment 7 -b \"{LINK}\""),
    ] {
        assert_eq!(f.bash(&f.plain, &cmd, &on), "deny", "{cmd}");
    }
    for cmd in [
        "git commit -am ok".to_owned(),
        format!("git commit -C HEAD -m ok && echo {LINK}"),
        "gh pr merge 7 --squash".to_owned(),
    ] {
        assert_eq!(f.bash(&f.plain, &cmd, &on), "allow", "{cmd}");
    }
}

/// The one-shot override is `FOREMAIN_ALLOW=<guard-id>`; the legacy names
/// above keep working until 1.0.
fn foremain_allow_overrides_one_guard_for_one_command(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    assert_eq!(
        f.bash(
            &f.plain,
            "FOREMAIN_ALLOW=destructive-git git reset --hard",
            &e
        ),
        "allow"
    );
    // In a read-only main checkout a reset also moves the main branch, so
    // both guards must be named.
    assert_eq!(
        f.bash(
            &f.repo,
            "FOREMAIN_ALLOW=destructive-git git reset --hard",
            &e
        ),
        "deny"
    );
    assert_eq!(
        f.bash(
            &f.repo,
            "FOREMAIN_ALLOW=destructive-git,main-checkout git reset --hard",
            &e
        ),
        "allow"
    );
    assert_eq!(
        f.bash(&f.repo, "FOREMAIN_ALLOW=main-checkout git commit -m x", &e),
        "allow"
    );
    // It names one guard: another guard still refuses.
    assert_eq!(
        f.bash(&f.repo, "FOREMAIN_ALLOW=main-checkout git reset --hard", &e),
        "deny"
    );
    // It covers the command it prefixes, not the next one.
    assert_eq!(
        f.bash(
            &f.repo,
            "FOREMAIN_ALLOW=destructive-git git status && git reset --hard",
            &e
        ),
        "deny"
    );
    // An exported value covers what follows in the same shell.
    assert_eq!(
        f.bash(
            &f.plain,
            "export FOREMAIN_ALLOW=destructive-git; git reset --hard",
            &e
        ),
        "allow"
    );
    // The process environment does not override a shell command.
    assert_eq!(
        f.bash(
            &f.repo,
            "git reset --hard",
            &Env::default().var("FOREMAIN_ALLOW", "destructive-git")
        ),
        "deny"
    );
}

/// Shapes the replaced tool's text matching could not see: commands inside
/// a `bash -c` string, `eval`, a here-document fed to a shell, wrappers.
fn nested_and_wrapped_commands_are_guarded(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    for cmd in [
        "bash -c 'git reset --hard'",
        "sh -ec \"git push --force origin main\"",
        "eval git clean -fdx",
        "bash <<'EOF'\ngit reset --hard\nEOF",
        "sudo -u root env A=1 git reset --hard",
        "xargs git branch -D < branches.txt",
        "echo $(git reset --hard)",
        "git push origin +main",
        "rm -rf repo/.git",
        "if true; then git reset --hard; fi",
    ] {
        assert_eq!(f.bash(&f.plain, cmd, &e), "deny", "{cmd}");
    }
}

/// When the parser rejects a command, a token-level scan refuses only a
/// destructive pattern (design 13.3).
fn unparseable_commands_fall_back_to_a_token_scan(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    assert_eq!(
        f.bash(&f.plain, "git reset --hard 'unterminated", &e),
        "deny"
    );
    assert_eq!(f.bash(&f.plain, "echo 'unterminated", &e), "allow");
}

/// Bypasses found by the core review (fm-review core.md G1, G2, G4 to G7):
/// shapes the replayed suites never tried. Each was allowed before this
/// change.
fn review_bypasses_are_refused(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    let hard = "git reset --hard";
    let mut wrong: Vec<String> = Vec::new();
    let mut check = |cwd: &std::path::Path, cmd: &str, want: &str| {
        let got = f.bash(cwd, cmd, &e);
        if got != want {
            wrong.push(format!("want {want}, got {got}: {cmd}"));
        }
    };

    // Destructive git behind shell options and wrappers (G1, G6), in a repo
    // without a marker so only the destructive-git guard speaks.
    for cmd in [
        format!("bash -euo pipefail -c '{hard}'"),
        "bash -o pipefail -c 'git push -f origin x'".to_owned(),
        format!("sh -O extglob -c '{hard}'"),
        format!("bash --rcfile /dev/null -c '{hard}'"),
        format!("exec -a name {hard}"),
        format!("doas -u root {hard}"),
        format!("stdbuf -o L {hard}"),
        format!("find . -maxdepth 0 -exec {hard} \\;"),
        format!("find . -maxdepth 0 -execdir {hard} +"),
        "find . -name x -exec sh -c 'git clean -fdx' \\;".to_owned(),
        format!("setsid {hard}"),
        format!("ionice -c 3 {hard}"),
    ] {
        check(&f.plain, &cmd, "deny");
    }

    // A linked worktree, and a plain directory where a worktree would go.
    let wt = f.repo.join(".claude/worktrees/real");
    git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/real",
            wt.to_str().unwrap(),
        ],
    );
    std::fs::create_dir_all(f.repo.join(".claude/worktrees/stale")).unwrap();
    let main = f.repo.display().to_string();
    let w = wt.display().to_string();

    // A directory under worktrees_dir that is not a linked worktree resolves
    // to the main repo (G2).
    for cmd in [
        "git -C .claude/worktrees/stale commit -m x".to_owned(),
        format!("git -C {main}/.claude/worktrees/stale commit -m x"),
    ] {
        check(&f.repo, &cmd, "deny");
    }

    // Git that moves refs or changes files in the main checkout (G4).
    for cmd in [
        "git checkout -b other",
        "git checkout other",
        "git checkout -- file.txt",
        "git switch other",
        "git switch -c other",
        "git reset HEAD~1",
        "git reset --soft HEAD~1",
        "git reset",
        "git restore file.txt",
        "git branch -f main HEAD~1",
        "git branch newbranch",
        "git branch -m old new",
        "git branch -u origin/main",
        "git update-ref refs/heads/main HEAD~1",
    ] {
        check(&f.repo, cmd, "deny");
    }
    // Their read-only forms stay allowed.
    for cmd in [
        "git branch",
        "git branch -vv",
        "git branch -a --contains HEAD",
        "git branch --list 'track/*'",
        "git branch --format='%(refname)' --sort=-committerdate",
    ] {
        check(&f.repo, cmd, "allow");
    }
    // From a linked worktree they are fine.
    for cmd in [
        "git checkout -b other2",
        "git reset HEAD~1",
        "git branch -f x HEAD",
    ] {
        check(&wt, cmd, "allow");
    }

    // Shell writes into the main checkout (G5).
    for cmd in [
        "echo hi > README".to_owned(),
        "echo hi >> notes.txt".to_owned(),
        "printf x &> out.log".to_owned(),
        "{ echo a; echo b; } > list.txt".to_owned(),
        "echo hi | tee README".to_owned(),
        "sed -i s/a/b/ file.txt".to_owned(),
        "sed -i.bak -e s/a/b/ file.txt".to_owned(),
        "cp /etc/hosts hosts.txt".to_owned(),
        "mv a.txt b.txt".to_owned(),
        "rm -f stale.txt".to_owned(),
        "touch new.txt".to_owned(),
        format!("echo hi > {main}/README"),
        format!("cd {w} && echo hi > {main}/README"),
    ] {
        check(&f.repo, &cmd, "deny");
    }
    // Writes outside it, into a worktree, or to unknowable targets are not refused.
    for cmd in [
        "echo hi > /tmp/foremain-review-x".to_owned(),
        "ls > /dev/null 2>&1".to_owned(),
        "cat README >&2".to_owned(),
        format!("echo hi > {w}/README"),
        format!("cd {w} && echo hi > README"),
        format!("cp README {w}/README"),
        "echo hi > \"$OUT\"".to_owned(),
        "sed -n p file.txt".to_owned(),
        "tee --help".to_owned(),
        "FOREMAIN_ALLOW=main-checkout echo hi > README".to_owned(),
    ] {
        check(&f.repo, &cmd, "allow");
    }
    check(&wt, "echo hi > README", "allow");

    // The directory a git command acts on, set through its environment (G7).
    for cmd in [
        format!("env -C {main} git commit -m x"),
        format!("env --chdir={main} git commit -m x"),
        format!("GIT_DIR={main}/.git git commit -m x"),
        format!("GIT_WORK_TREE={main} git add -A"),
        format!("export GIT_DIR={main}/.git; git commit -m x"),
        format!("env -C {main} sed -i s/a/b/ file.txt"),
    ] {
        check(&wt, &cmd, "deny");
    }
    for cmd in [
        format!("env -C {w} git commit -m x"),
        format!("GIT_DIR={main}/.git git status"),
    ] {
        check(&f.repo, &cmd, "allow");
    }
    assert!(
        wrong.is_empty(),
        "{} case(s) wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The main checkout stays read-only, but it can still be brought up to
/// date: fetch, fast-forward-only pull and merge, and the worktree and
/// read commands a sync needs are allowed there.
fn deliberate_main_checkout_can_fast_forward(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    let wt = f.repo.join(".claude/worktrees/sync");
    let main = f.repo.display().to_string();
    for cmd in [
        "git fetch".to_owned(),
        "git fetch --prune origin".to_owned(),
        "git pull --ff-only".to_owned(),
        "git pull --ff-only origin main".to_owned(),
        "git merge --ff-only origin/main".to_owned(),
        "git fetch origin && git merge --ff-only origin/main".to_owned(),
        "git status".to_owned(),
        "git log --oneline -5".to_owned(),
        format!(
            "git worktree add -b track/sync {} origin/main",
            wt.display()
        ),
        "git worktree list".to_owned(),
        "git worktree prune".to_owned(),
    ] {
        assert_eq!(f.bash(&f.repo, &cmd, &e), "allow", "{cmd}");
    }
    // From a session elsewhere, naming the main checkout.
    assert_eq!(
        f.bash(&f.plain, &format!("git -C {main} pull --ff-only"), &e),
        "allow"
    );
    // Anything that could create a commit on main stays refused.
    for cmd in [
        "git pull",
        "git pull --rebase",
        "git pull --ff-only --rebase",
        "git merge origin/main",
        "git merge --no-ff origin/main",
        "git merge --ff-only --squash origin/main",
    ] {
        assert_eq!(f.bash(&f.repo, cmd, &e), "deny", "{cmd}");
    }
}

/// A repo with no marker that keeps version 1 track records gets the version
/// 1 guard defaults, as an empty version 1 marker would: its main checkout is
/// read-only. Without records, a marker-free repo stays unguarded.
fn inferred_v1_repo_gets_the_v1_guard_defaults(harness: &'static str) {
    let f = Fixture::for_harness(harness);
    let e = Env::default();
    assert_eq!(f.bash(&f.plain, "git commit -m x", &e), "allow");
    let tracks = f.plain.join("docs/project/active-work/tracks");
    std::fs::create_dir_all(&tracks).unwrap();
    std::fs::write(
        tracks.join("demo.yaml"),
        "name: demo\nowner: o\nstatus: active\n",
    )
    .unwrap();
    assert_eq!(f.bash(&f.plain, "git commit -m x", &e), "deny");
    assert_eq!(f.bash(&f.plain, "echo hi > README", &e), "deny");
    assert_eq!(f.bash(&f.plain, "git pull --ff-only", &e), "allow");
    let wt = f.plain.join(".claude/worktrees/real");
    git(
        &f.plain,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "track/real",
            wt.to_str().unwrap(),
        ],
    );
    assert_eq!(f.bash(&wt, "git commit -m x", &e), "allow");
    assert_eq!(
        f.bash(&f.plain, "FOREMAIN_ALLOW=main-checkout git commit -m x", &e),
        "allow"
    );
}

/// Every suite above, once per harness.
macro_rules! per_harness {
    ($($suite:ident),* $(,)?) => {
        mod claude_code {
            $( #[test] fn $suite() { super::$suite("claude-code") } )*
        }
        mod codex {
            $( #[test] fn $suite() { super::$suite("codex") } )*
        }
        mod pi {
            $( #[test] fn $suite() { super::$suite("pi") } )*
        }
        mod hermes {
            $( #[test] fn $suite() { super::$suite("hermes") } )*
        }
        mod gemini {
            $( #[test] fn $suite() { super::$suite("gemini") } )*
        }
        mod antigravity {
            $( #[test] fn $suite() { super::$suite("antigravity") } )*
        }
    };
}

per_harness!(
    destructive_git_suite,
    master_worktree_git_suite,
    master_worktree_write_suite,
    docker_desktop_suite,
    agent_reference_suite,
    deliberate_persisted_cd_into_a_linked_worktree_is_allowed,
    deliberate_agent_refs_read_message_text_only,
    foremain_allow_overrides_one_guard_for_one_command,
    nested_and_wrapped_commands_are_guarded,
    unparseable_commands_fall_back_to_a_token_scan,
    review_bypasses_are_refused,
    inferred_v1_repo_gets_the_v1_guard_defaults,
    deliberate_main_checkout_can_fast_forward,
    agent_refs_read_clusters_and_every_gh_pr_text,
);
