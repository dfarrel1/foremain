use super::*;

fn argvs(c: &str) -> Vec<Vec<String>> {
    parse(c)
        .commands
        .iter()
        .map(|c| c.argv.iter().map(|w| w.text().to_owned()).collect())
        .collect()
}

fn find<'a>(p: &'a ParsedCommand, first: &str) -> &'a SimpleCommand {
    p.commands
        .iter()
        .find(|c| c.argv.first().is_some_and(|w| w.text() == first))
        .unwrap_or_else(|| panic!("no {first} in {p:?}"))
}

#[test]
fn simple_words_are_unquoted() {
    assert_eq!(
        argvs(r#"git -c user.name="a b" commit -m 'x y'"#),
        vec![vec!["git", "-c", "user.name=a b", "commit", "-m", "x y"]]
    );
    assert_eq!(argvs("git -C /w/foo/'..'/.. commit")[0][2], "/w/foo/../..");
    assert_eq!(argvs(r"echo $'a\'b'")[0][1], "a'b");
}

#[test]
fn expansions_are_not_literal() {
    let p = parse("git -C $HOME commit");
    assert_eq!(p.commands[0].argv[2].literal, None);
    let p = parse("git -C \"$(pwd)\" commit");
    assert_eq!(find(&p, "git").argv[2].literal, None);
    // The substitution itself is walked.
    assert!(p.commands.iter().any(|c| c.argv[0].text() == "pwd"));
}

#[test]
fn separators_comments_and_quotes() {
    assert_eq!(argvs("echo \"x; git commit\"").len(), 1);
    assert_eq!(argvs("# don't\ngit add -A")[0][0], "git");
    assert_eq!(argvs("echo msg#tag && git commit -m wip").len(), 2);
    assert_eq!(argvs("cat x | git apply")[1][0], "git");
}

#[test]
fn heredocs_quoted_bodies_are_data() {
    let p = parse("cat <<'EOF' > /tmp/x\ngit commit -m wip\nEOF");
    assert_eq!(p.commands.len(), 1);
    assert_eq!(
        p.commands[0].stdin_docs,
        vec!["git commit -m wip\n".to_owned()]
    );
    let p = parse("cat <<'EOF' > /tmp/x\ninside\nEOF\ngit commit -m real");
    assert_eq!(p.commands.len(), 2);
}

#[test]
fn heredoc_bodies_fed_to_a_shell_are_commands() {
    let p = parse("bash <<'EOF'\ngit reset --hard\nEOF");
    assert!(
        p.commands
            .iter()
            .any(|c| c.origin == Origin::HeredocBody && c.argv[0].text() == "git")
    );
    // An unquoted body to any command is scanned too (it expands).
    let p = parse("cat <<EOF > /tmp/x\ntrue; git commit -m x\nEOF");
    assert!(p.commands.iter().any(|c| c.argv[0].text() == "git"));
}

#[test]
fn shell_strings_and_eval_are_walked() {
    let p = parse("bash -c 'cd /tmp && git push -f'");
    let g = find(&p, "git");
    assert_eq!(g.origin, Origin::ShellString);
    assert_eq!(g.cwd, Cwd::Path("/tmp".into()));
    let p = parse("eval git reset --hard");
    assert!(p.commands.iter().any(|c| c.origin == Origin::ShellString));
    let p = parse("sudo sh -ec 'git clean -fd'");
    assert_eq!(find(&p, "git").origin, Origin::ShellString);
}

#[test]
fn cd_is_tracked_with_bash_semantics() {
    let p = parse("cd /a && git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Path("/a".into()));
    let p = parse("cd a; cd b; git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Path("a/b".into()));
    // A subshell or a pipeline part does not move the parent shell.
    let p = parse("(cd /a); git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Session);
    let p = parse("cd /a | true; git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Session);
    // After ||, the cd may not have happened.
    let p = parse("cd /a || git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Session);
    let p = parse("cd /a || true; git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Unknown);
    // A cd inside a conditional branch leaves the directory unknown.
    let p = parse("if x; then cd /a; fi; git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Unknown);
    let p = parse("cd \"$X\" && git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Unknown);
    let p = parse("cd && git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Path("~".into()));
}

#[test]
fn assignments_and_scope() {
    let p = parse("FOREMAIN_ALLOW=destructive-git git reset --hard");
    assert_eq!(p.commands[0].assignments[0].0, "FOREMAIN_ALLOW");
    let p = parse("export FOREMAIN_ALLOW=x; git status");
    assert_eq!(find(&p, "git").scope[0].0, "FOREMAIN_ALLOW");
    let p = parse("A=1; git status");
    assert_eq!(find(&p, "git").scope[0].0, "A");
}

#[test]
fn unparseable_input_falls_back_to_tokens() {
    let p = parse("git reset --hard 'unterminated");
    assert!(matches!(p.status, ParseStatus::Fallback { .. }));
    assert_eq!(p.commands[0].argv[1].text(), "reset");
    let long = "x".repeat(MAX_LEN + 1);
    assert!(matches!(parse(&long).status, ParseStatus::Fallback { .. }));
}

#[test]
fn deep_nesting_is_bounded() {
    // Each `eval` is one nested parse; past the limit the rest is scanned at
    // the token level, which still finds the command.
    let s = format!("{}git reset --hard", "eval ".repeat(40));
    let p = parse(&s);
    assert!(
        p.commands
            .iter()
            .any(|c| c.argv.iter().any(|w| w.text() == "reset"))
    );
    let s = format!("{}git status{}", "$(".repeat(30), ")".repeat(30));
    assert_ne!(parse(&s).commands.len(), 0);
}

#[test]
fn deep_parentheses_go_to_the_token_scan_quickly() {
    let s = format!("{}git reset --hard", "(".repeat(40));
    let t = std::time::Instant::now();
    let p = parse(&s);
    assert!(t.elapsed() < std::time::Duration::from_secs(1));
    assert!(matches!(p.status, ParseStatus::Fallback { .. }));
    assert!(
        p.commands
            .iter()
            .any(|c| c.argv.iter().any(|w| w.text() == "reset"))
    );
    // Ordinary nesting still parses.
    assert_eq!(parse("( (echo $(date)) )").status, ParseStatus::Parsed);
}

#[test]
fn fuzz_found_wrapper_input_does_not_panic() {
    // Found by the fuzz job: `env -u` with its value missing counted past
    // the last word of the command.
    let _ = parse("sudo -u root env A= -u ro A= -u) root ot env A=% \u{1}-t (ola&r)--hard");
    let _ = parse("env A= -u");
}

#[test]
fn fuzz_found_input_is_bounded() {
    let bytes: &[u8] = &[
        40, 40, 8, 40, 40, 40, 40, 40, 40, 95, 64, 0, 40, 40, 40, 124, 40, 40, 40, 40, 8, 40, 40,
        40, 40, 40, 40, 95, 64, 0, 40, 40, 40, 40, 0,
    ];
    let t = std::time::Instant::now();
    let _ = parse(std::str::from_utf8(bytes).unwrap());
    assert!(t.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn shell_options_with_values_do_not_hide_the_command_string() {
    for line in [
        "bash -euo pipefail -c 'git status'",
        "bash -o pipefail -c 'git status'",
        "sh -O extglob -c 'git status'",
        "bash --rcfile /dev/null -c 'git status'",
        "bash -xc 'git status'",
    ] {
        let p = parse(line);
        assert_eq!(find(&p, "git").origin, Origin::ShellString, "{line}");
    }
    // A script file operand is not a command string.
    let p = parse("bash -o pipefail script.sh 'git status'");
    assert!(p.commands.iter().all(|c| c.origin != Origin::ShellString));
}

#[test]
fn find_exec_bodies_are_commands() {
    let p = parse(r"find . -name x -exec git status {} \; -execdir rm -f {} +");
    let g = find(&p, "git");
    assert_eq!(g.cwd, Cwd::Session);
    assert_eq!(g.argv[2].text(), "{}");
    assert_eq!(find(&p, "rm").cwd, Cwd::Unknown);
    let p = parse(r"find . -exec sh -c 'git status' \;");
    assert_eq!(find(&p, "git").origin, Origin::ShellString);
}

#[test]
fn output_redirections_are_writes() {
    let p = parse("echo a > x >> y 2>&1 >&2 <in &> z");
    let w: Vec<&str> = p.commands[0].writes.iter().map(Word::text).collect();
    assert_eq!(w, ["x", "y", "z"]);
    let p = parse("{ echo a; } > list; > empty");
    let bare: Vec<&str> = p
        .commands
        .iter()
        .filter(|c| c.argv.is_empty())
        .flat_map(|c| c.writes.iter().map(Word::text))
        .collect();
    assert_eq!(bare, ["list", "empty"]);
    let p = parse("cat x >& out");
    assert_eq!(p.commands[0].writes[0].text(), "out");
}

#[test]
fn quoted_parentheses_are_prose_for_the_depth_limit() {
    assert_eq!(paren_depth("echo '((((((((((((x))))))))))))'"), 0);
    assert_eq!(paren_depth("git commit -m \"a (b (c (d)))\""), 0);
    assert_eq!(paren_depth("echo \"$(a (b) )\""), 2);
    assert_eq!(paren_depth("( ( x ) )"), 2);
    // Twelve nested parentheses of prose in a message still parse as bash.
    let msg = format!("git commit -m \"{}x{}\"", "(".repeat(12), ")".repeat(12));
    assert_eq!(parse(&msg).status, ParseStatus::Parsed);
}

#[test]
fn one_budget_covers_every_nested_parse() {
    // A spent budget sends the whole command to the token scan, nested
    // strings included, instead of starting a fresh budget per level.
    let p = parse_within(
        "bash -c 'git status' && echo $(git log)",
        std::time::Duration::ZERO,
    );
    assert!(matches!(p.status, ParseStatus::Fallback { .. }));
    assert!(
        p.commands
            .iter()
            .any(|c| c.argv.first().is_some_and(|w| w.text() == "git"))
    );
}

#[test]
fn pushd_without_an_operand_leaves_the_directory_unknown() {
    let p = parse("cd /a && pushd && git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Unknown);
    let p = parse("pushd /b && git status");
    assert_eq!(find(&p, "git").cwd, Cwd::Path("/b".into()));
}
