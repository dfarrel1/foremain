//! Seed inputs for the fuzz target (design 7.1: "`cargo fuzz` runs on a
//! corpus built from today's guard test suites"): the command shapes those
//! suites exercise, written out by `cargo xtask fuzz-seeds <dir>`. They live
//! in xtask, not the parser crate, so the shipped library carries no test data.

/// The seed commands.
pub const SEEDS: &[&str] = &[
    "git reset --hard origin/main",
    "cd /tmp && git reset --hard HEAD",
    "git -C /repo reset --hard",
    "git push --force origin main",
    "git push --force-with-lease origin track/foo",
    "git branch -D feature/abandoned",
    "git checkout -- .",
    "git restore --staged file.txt",
    "git clean -fdx",
    "rm -rf .git",
    "git worktree remove --force .claude/worktrees/foo",
    "git stash push -m wip",
    "git -C /repo stash push -m wip",
    "AGENT_ALLOW_DESTRUCTIVE_GIT=1 git push -f origin x",
    "FOREMAIN_ALLOW=destructive-git git reset --hard",
    "git -C /srv/x/repo/.claude/worktrees/foo commit -m x && git -C /srv/x/repo/.claude/worktrees/foo push",
    "cd .claude/worktrees/foo && git add -A && git commit -m wip",
    "git -C /srv/x/repo/.claude/worktrees/foo/../.. commit -m spoof",
    "git -C /srv/x/repo/.claude/worktrees/foo -C '../..' commit -m x",
    "git --work-tree=/srv/x/repo -C /srv/x/repo/.claude/worktrees/foo commit -m x",
    "git -c user.name=\"a b\" commit -m x",
    "git -C /srv/x/repo/.claude/worktrees/foo -C $(pwd) commit -m x",
    "git -C /srv/x/repo/.claude/worktrees/foo -C `pwd` commit -m x",
    "git -C /srv/x/repo/.claude/worktrees/foo --git-dir=$X commit -m x",
    "cat <<'EOF' > /tmp/x\ngit commit -m wip\ngit push origin main\nEOF",
    "cat <<-'DOC' > /tmp/x\n\tgit add -A\n\tDOC",
    "cat <<'EOF' > /tmp/x\ngit commit -m inside\nEOF\ngit commit -m real",
    "echo \"run; git commit -m x later\"",
    "cat patch.diff | git apply",
    "# don't touch master\ngit add -A",
    "git -C /r/.claude/worktrees/x commit -m ok # it's fine\ngit push origin main",
    "echo msg#tag && git commit -m wip",
    "cat <<EOF > /tmp/x\ndon't\nEOF\ngit commit -m x",
    "echo \"docs use <<'EOF' style\"\ngit commit -m x\nEOF",
    "echo $'don\\'t stop'\ngit commit -m x",
    "cat <<\\EOF > /tmp/x\ndon't\nEOF\ngit commit -m x",
    "read -r b <<< 'value'\ngit commit -m x",
    "cat <<<'EOF'\ngit commit -m x\nEOF",
    "cat <<'E-O-F' > /tmp/x\ndon't\nE-O-F\ngit commit -m x",
    "echo $((1<<2))\ngit commit -m x",
    "cat <<2 > /tmp/x\ndon't\n2\ngit commit -m x",
    "cat <<'' > /tmp/x\ndon't run git commit here\n\ngit commit -m x",
    "bash <<EOF\ntrue; git commit -m x\nEOF",
    "echo \\\\$'don\\'t stop'\ngit commit -m x",
    "echo \\$'x; git commit -m y'",
    "open -a \"Docker Desktop\"",
    "ls -d /Applications/Docker.app 2>/dev/null && (open -a Docker 2>&1 && echo up) || echo none",
    "echo `open -a Docker`",
    "(colima start)",
    "git -C /w commit -s -m \"fix: x\n\nSession: https://example.com/s\"",
    "gh pr create --title x --body \"does a thing\"",
    "git commit -F - <<'EOF'\nfix\nEOF",
    "git commit -m \"$(cat <<'EOF'\nfix\nEOF\n)\"",
    "bash -c 'cd /tmp && git push -f'",
    "eval git reset --hard",
    "sudo -u root env A=1 git reset --hard",
    "if [[ -n $x ]]; then git push; fi",
    "for f in *.rs; do git add \"$f\"; done",
    "case $x in a) git commit;; esac",
    "f() { git reset --hard; }; f",
    "coproc git status",
    "diff <(git show HEAD:a) a",
    "git reset --hard 'unterminated",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_yields_commands() {
        for s in SEEDS {
            assert_ne!(foremain_shell::parse(s).commands.len(), 0, "{s}");
        }
    }
}
