//! The parsed shell command the guards read (design 7.1).
//!
//! `foremain-shell` turns a bash command line into this model; the guards in
//! [`crate::guard`] decide on it. Nothing here parses bash: it only names what
//! a parser found, so the policy code stays independent of the parser.

/// One shell word: the text as written, and its value when that value is
/// known without running anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// The word as it appears in the command, quotes included.
    pub raw: String,
    /// The value bash would pass, after quote removal; `None` when it depends
    /// on an expansion (`$VAR`, `$(...)`, a backtick, `~user`). A leading `~`
    /// or `~/` is kept as written and resolved against the person's home by
    /// [`crate::path::expand_tilde`].
    pub literal: Option<String>,
}

impl Word {
    /// A word whose value is its text.
    pub fn lit(s: &str) -> Self {
        Self {
            raw: s.to_owned(),
            literal: Some(s.to_owned()),
        }
    }

    /// The value when known, else the raw text.
    pub fn text(&self) -> &str {
        self.literal.as_deref().unwrap_or(&self.raw)
    }

    /// True when the value is known and equals `s`.
    pub fn is(&self, s: &str) -> bool {
        self.literal.as_deref() == Some(s)
    }
}

/// The directory a simple command runs in, as far as the command text says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cwd {
    /// The directory the shell started in (the session's working directory).
    Session,
    /// A directory reached by `cd`: absolute, or relative to the session's
    /// directory. A `cd` can fail, so a guard checks that this directory
    /// really is what it needs rather than trusting its name.
    Path(String),
    /// Not knowable from the text (`cd "$X"`, `cd -`, a `cd` inside a
    /// conditional branch).
    Unknown,
}

/// Where in the command line a simple command was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// An ordinary command.
    TopLevel,
    /// Inside `$(...)`, a backtick or a process substitution.
    Substitution,
    /// A line of a here-document body: one fed to a shell, or one with an
    /// unquoted delimiter, whose expansions run.
    HeredocBody,
    /// The string given to `bash -c`, `sh -c` or `eval`.
    ShellString,
}

/// One simple command: assignments, then the words that run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommand {
    /// `NAME=value` words before the command name.
    pub assignments: Vec<(String, Word)>,
    /// The command name and its arguments.
    pub argv: Vec<Word>,
    /// The directory it runs in.
    pub cwd: Cwd,
    /// Where it was found.
    pub origin: Origin,
    /// Bodies of here-documents and here-strings attached to it (its stdin).
    pub stdin_docs: Vec<String>,
    /// Variables set earlier in the same shell by a bare assignment or
    /// `export`, in order.
    pub scope: Vec<(String, Word)>,
    /// Files its output redirections write (`>`, `>>`, `>|`, `<>`, `&>`,
    /// and `>&` to a file name). A redirection on a compound command
    /// (`{ ...; } > f`) or with no command (`> f`) is recorded on a command
    /// with an empty `argv`.
    pub writes: Vec<Word>,
}

impl SimpleCommand {
    /// A command with these literal words, run in the session's directory.
    pub fn from_words(words: &[&str]) -> Self {
        Self {
            assignments: Vec::new(),
            argv: words.iter().map(|w| Word::lit(w)).collect(),
            cwd: Cwd::Session,
            origin: Origin::TopLevel,
            stdin_docs: Vec::new(),
            scope: Vec::new(),
            writes: Vec::new(),
        }
    }

    /// The argv with wrapper commands removed (see [`WRAPPERS`] and `env`),
    /// and every `NAME=value` the command will see in its environment: its
    /// own prefix assignments plus those given to `env`.
    pub fn effective(&self) -> (Vec<(String, Word)>, &[Word]) {
        let u = self.unwrap();
        (u.env, u.argv)
    }

    /// The directory `env -C`/`--chdir` moves the command to, relative to
    /// [`SimpleCommand::cwd`] when not absolute; `None` when no wrapper
    /// changes it.
    pub fn chdir(&self) -> Option<Word> {
        self.unwrap().chdir
    }

    /// The directory the command itself runs in: [`SimpleCommand::cwd`] with
    /// any `env -C` applied. Unlike a `cd`, `env -C` that fails does not run
    /// the command, so the result is as trustworthy as `cwd`.
    pub fn run_dir(&self) -> Cwd {
        let Some(dir) = self.chdir() else {
            return self.cwd.clone();
        };
        let Some(d) = dir.literal else {
            return Cwd::Unknown;
        };
        if d.starts_with('/') || d.starts_with('~') {
            return Cwd::Path(d);
        }
        match &self.cwd {
            Cwd::Session => Cwd::Path(d),
            Cwd::Path(p) => Cwd::Path(crate::path::join(p, &d)),
            Cwd::Unknown => Cwd::Unknown,
        }
    }

    fn unwrap(&self) -> Unwrapped<'_> {
        let mut env = self.assignments.clone();
        let mut chdir: Option<Word> = None;
        let mut argv: &[Word] = &self.argv;
        while let Some(first) = argv.first().and_then(|w| w.literal.as_deref()) {
            let name = basename(first);
            // An option whose value is missing (`env -u` at the end) can
            // count past the last word: never skip more words than there are.
            let skip = if name == "env" {
                env_wrapper(argv, &mut env, &mut chdir)
            } else if let Some(w) = WRAPPERS.iter().find(|w| w.names.contains(&name)) {
                let mut n = skip_flags(argv, w.value_flags) + w.positionals;
                if name == "sudo" {
                    // `sudo NAME=value command` sets variables for the command.
                    while let Some(word) = argv.get(n)
                        && let Some((k, v)) = split_assignment(word.text())
                    {
                        env.push((
                            k.to_owned(),
                            Word {
                                raw: v.to_owned(),
                                literal: word.literal.as_ref().map(|_| v.to_owned()),
                            },
                        ));
                        n += 1;
                    }
                }
                n
            } else {
                0
            }
            .min(argv.len());
            if skip == 0 {
                break;
            }
            argv = &argv[skip..];
        }
        Unwrapped { env, argv, chdir }
    }

    /// The command name after wrappers, when known (its basename).
    pub fn name(&self) -> Option<&str> {
        self.effective()
            .1
            .first()
            .and_then(|w| w.literal.as_deref())
            .map(basename)
    }

    /// Files this command writes, as far as its words say: its output
    /// redirections, plus the file operands of `tee`, `sed -i`, `cp`, `mv`,
    /// `install`, `ln`, `rm`, `rmdir`, `touch`, `mkdir`, `truncate`,
    /// `unlink` and `shred`.
    pub fn write_targets(&self) -> Vec<&Word> {
        let mut out: Vec<&Word> = self.writes.iter().collect();
        let (_, argv) = self.effective();
        let Some(name) = argv
            .first()
            .and_then(|w| w.literal.as_deref())
            .map(basename)
        else {
            return out;
        };
        let rest = argv.get(1..).unwrap_or(&[]);
        match name {
            "sed" | "gsed" => out.extend(sed_in_place_files(rest)),
            "cp" | "mv" | "install" | "ln" => {
                let (ops, target) = operands(
                    rest,
                    &[
                        "-t",
                        "--target-directory",
                        "-S",
                        "--suffix",
                        "-m",
                        "-o",
                        "-g",
                    ],
                );
                let target = target.or_else(|| {
                    rest.iter()
                        .find_map(|w| w.text().strip_prefix("--target-directory=").map(|_| w))
                });
                match target {
                    Some(t) => out.push(t),
                    None if ops.len() >= 2 => out.push(ops[ops.len() - 1]),
                    None => {}
                }
                if name == "mv" {
                    let n = if target.is_some() {
                        ops.len()
                    } else {
                        ops.len().saturating_sub(1)
                    };
                    out.extend(ops.iter().take(n).copied());
                }
            }
            "tee" | "rm" | "rmdir" | "unlink" => out.extend(operands(rest, &[]).0),
            "touch" => out.extend(operands(rest, &["-d", "-t", "-r", "--reference"]).0),
            "mkdir" => out.extend(operands(rest, &["-m", "--mode"]).0),
            "truncate" => out.extend(operands(rest, &["-s", "-r", "--size", "--reference"]).0),
            "shred" => out.extend(operands(rest, &["-n", "-s", "--iterations", "--size"]).0),
            _ => {}
        }
        out
    }
}

/// [`SimpleCommand::unwrap`]'s result.
struct Unwrapped<'a> {
    env: Vec<(String, Word)>,
    argv: &'a [Word],
    chdir: Option<Word>,
}

/// A command that runs the command named after its own options.
struct Wrapper {
    /// Names it is called by.
    names: &'static [&'static str],
    /// Its options that take a separate value.
    value_flags: &'static [&'static str],
    /// Words after the options and before the command (`timeout`'s duration).
    positionals: usize,
}

/// The wrapper commands removed before a guard reads a command (`env` is
/// handled on its own: it also sets variables and the directory).
const WRAPPERS: &[Wrapper] = &[
    Wrapper {
        names: &["command", "builtin", "nohup", "setsid"],
        value_flags: &[],
        positionals: 0,
    },
    Wrapper {
        names: &["exec"],
        value_flags: &["-a"],
        positionals: 0,
    },
    Wrapper {
        names: &["doas"],
        value_flags: &["-u", "-C"],
        positionals: 0,
    },
    Wrapper {
        names: &["stdbuf"],
        value_flags: &["-i", "-o", "-e"],
        positionals: 0,
    },
    Wrapper {
        names: &["time"],
        value_flags: &["-f", "-o"],
        positionals: 0,
    },
    Wrapper {
        names: &["sudo"],
        value_flags: &["-u", "-g", "-h", "-p", "-C", "-D", "-U", "-r", "-t"],
        positionals: 0,
    },
    Wrapper {
        names: &["nice"],
        value_flags: &["-n"],
        positionals: 0,
    },
    Wrapper {
        names: &["ionice"],
        value_flags: &["-c", "-n"],
        positionals: 0,
    },
    Wrapper {
        names: &["caffeinate"],
        value_flags: &["-t", "-w"],
        positionals: 0,
    },
    Wrapper {
        names: &["xargs"],
        value_flags: &[
            "-I",
            "-L",
            "-n",
            "-P",
            "-s",
            "-d",
            "-E",
            "-a",
            "--max-args",
            "--max-procs",
        ],
        positionals: 0,
    },
    Wrapper {
        names: &["timeout"],
        value_flags: &["-s", "-k", "--signal", "--kill-after"],
        positionals: 1,
    },
];

/// Skip `env`'s options and assignments, collecting them; returns how many
/// words to skip.
fn env_wrapper(argv: &[Word], env: &mut Vec<(String, Word)>, chdir: &mut Option<Word>) -> usize {
    let mut i = 1;
    while let Some(w) = argv.get(i) {
        let t = w.text();
        if t == "-C" || t == "--chdir" {
            if let Some(d) = argv.get(i + 1) {
                set_chdir(chdir, d.clone());
            }
            i += 2;
        } else if let Some(d) = t.strip_prefix("--chdir=") {
            set_chdir(
                chdir,
                Word {
                    raw: d.to_owned(),
                    literal: w.literal.as_ref().map(|_| d.to_owned()),
                },
            );
            i += 1;
        } else if t == "-u" || t == "--unset" {
            i += 2;
        } else if t.starts_with('-') {
            i += 1;
        } else if let Some((k, v)) = split_assignment(t) {
            env.push((
                k.to_owned(),
                Word {
                    raw: v.to_owned(),
                    literal: w.literal.as_ref().map(|_| v.to_owned()),
                },
            ));
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Apply a later `env -C` on top of an earlier one.
fn set_chdir(chdir: &mut Option<Word>, d: Word) {
    let joined = match (chdir.take(), d.literal.as_deref()) {
        (Some(prev), Some(v)) if !v.starts_with('/') && !v.starts_with('~') => {
            match prev.literal.as_deref() {
                Some(p) => Word::lit(&crate::path::join(p, v)),
                None => Word {
                    raw: format!("{}/{}", prev.raw, d.raw),
                    literal: None,
                },
            }
        }
        _ => d,
    };
    *chdir = Some(joined);
}

/// The non-option words of `args` (after `--`, or not starting with `-`),
/// skipping the values of `value_flags`; empty words are dropped. Also the
/// value of the first of `value_flags` that is `-t`/`--target-directory`.
fn operands<'a>(args: &'a [Word], value_flags: &[&str]) -> (Vec<&'a Word>, Option<&'a Word>) {
    let mut out = Vec::new();
    let mut target = None;
    let mut after = false;
    let mut i = 0;
    while let Some(w) = args.get(i) {
        let t = w.text();
        i += 1;
        if !after && t == "--" {
            after = true;
            continue;
        }
        if !after && t.starts_with('-') && t != "-" {
            if value_flags.contains(&t) {
                if (t == "-t" || t == "--target-directory") && target.is_none() {
                    target = args.get(i);
                }
                i += 1;
            }
            continue;
        }
        if !t.is_empty() {
            out.push(w);
        }
    }
    (out, target)
}

/// The files `sed` edits in place, or none without `-i`/`--in-place`.
fn sed_in_place_files(args: &[Word]) -> Vec<&Word> {
    let mut in_place = false;
    let mut script_given = false;
    for w in args {
        let t = w.text();
        if t == "--" {
            break;
        }
        if t.starts_with("--in-place")
            || (t.starts_with('-') && !t.starts_with("--") && t[1..].contains('i'))
        {
            in_place = true;
        }
        if matches!(t, "-e" | "-f" | "--expression" | "--file")
            || t.starts_with("--expression=")
            || t.starts_with("--file=")
        {
            script_given = true;
        }
    }
    if !in_place {
        return Vec::new();
    }
    let (ops, _) = operands(args, &["-e", "-f", "--expression", "--file", "-l"]);
    let skip = usize::from(!script_given);
    ops.into_iter().skip(skip).collect()
}

fn skip_flags(argv: &[Word], with_value: &[&str]) -> usize {
    let mut i = 1;
    while let Some(w) = argv.get(i) {
        let t = w.text();
        if t == "--" {
            return i + 1;
        }
        if !t.starts_with('-') || t == "-" {
            break;
        }
        i += if with_value.contains(&t) { 2 } else { 1 };
    }
    i
}

/// `NAME=value` split, when `NAME` is a valid variable name.
pub fn split_assignment(s: &str) -> Option<(&str, &str)> {
    let (k, v) = s.split_once('=')?;
    let mut chars = k.chars();
    let first = chars.next()?;
    if (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        Some((k, v))
    } else {
        None
    }
}

/// The last path component.
pub fn basename(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// How the parser fared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseStatus {
    /// The command parsed as bash.
    Parsed,
    /// The parser rejected the command; `commands` came from a token-level
    /// scan (design 13.3), which refuses only on a destructive pattern.
    Fallback {
        /// The parser's message.
        error: String,
    },
}

/// A command line, as simple commands in the order bash would reach them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCommand {
    /// How the parser fared.
    pub status: ParseStatus,
    /// Every simple command found, nested ones included.
    pub commands: Vec<SimpleCommand>,
}

/// A `git` invocation split into global options, subcommand and arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitInvocation<'a> {
    /// `-C` values, in order.
    pub c_hops: Vec<&'a Word>,
    /// `--git-dir` and `--work-tree` values.
    pub dir_overrides: Vec<Word>,
    /// The subcommand, when one is named.
    pub sub: Option<&'a Word>,
    /// Words after the subcommand.
    pub args: &'a [Word],
    /// A global option this parser does not know, so the subcommand
    /// position is uncertain.
    pub unknown_option: Option<String>,
}

/// git global options that take a separate value.
const GIT_VALUE_OPTS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--super-prefix",
    "--config-env",
    "--list-cmds",
    "--attr-source",
];

/// git global options that take no value.
const GIT_FLAG_OPTS: &[&str] = &[
    "-p",
    "-P",
    "--paginate",
    "--no-pager",
    "--bare",
    "--no-replace-objects",
    "--no-lazy-fetch",
    "--no-optional-locks",
    "--no-advice",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
    "--html-path",
    "--man-path",
    "--info-path",
    "--version",
    "--help",
    "-h",
    "-v",
];

impl<'a> GitInvocation<'a> {
    /// Parse `argv` (starting at `git`). `None` when argv is not git.
    pub fn parse(argv: &'a [Word]) -> Option<Self> {
        let first = argv.first()?.literal.as_deref()?;
        if basename(first) != "git" {
            return None;
        }
        let mut inv = GitInvocation {
            c_hops: Vec::new(),
            dir_overrides: Vec::new(),
            sub: None,
            args: &[],
            unknown_option: None,
        };
        let mut i = 1;
        while let Some(w) = argv.get(i) {
            let Some(t) = w.literal.as_deref() else {
                if let Some(rest) = w
                    .raw
                    .strip_prefix("--git-dir=")
                    .or_else(|| w.raw.strip_prefix("--work-tree="))
                {
                    // An override whose value needs an expansion.
                    inv.dir_overrides.push(Word {
                        raw: rest.to_owned(),
                        literal: None,
                    });
                    i += 1;
                    continue;
                }
                if w.raw.starts_with('-') {
                    inv.unknown_option = Some(w.raw.clone());
                    i += 1;
                    continue;
                }
                // A non-literal word in subcommand position: the subcommand
                // is unknowable.
                inv.sub = Some(w);
                inv.args = &argv[i + 1..];
                return Some(inv);
            };
            if !t.starts_with('-') {
                inv.sub = Some(w);
                inv.args = &argv[i + 1..];
                return Some(inv);
            }
            if let Some((k, v)) = t.split_once('=') {
                if k == "--git-dir" || k == "--work-tree" {
                    inv.dir_overrides.push(Word {
                        raw: v.to_owned(),
                        literal: Some(v.to_owned()),
                    });
                    i += 1;
                    continue;
                }
                if GIT_VALUE_OPTS.contains(&k) && k.starts_with("--") {
                    i += 1;
                    continue;
                }
            }
            if GIT_VALUE_OPTS.contains(&t) {
                if let Some(v) = argv.get(i + 1) {
                    match t {
                        "-C" => inv.c_hops.push(v),
                        "--git-dir" | "--work-tree" => inv.dir_overrides.push(v.clone()),
                        _ => {}
                    }
                }
                i += 2;
                continue;
            }
            if GIT_FLAG_OPTS.contains(&t) {
                i += 1;
                continue;
            }
            inv.unknown_option = Some(t.to_owned());
            i += 1;
        }
        Some(inv)
    }

    /// The subcommand's value, when known.
    pub fn sub_name(&self) -> Option<&str> {
        self.sub.and_then(|w| w.literal.as_deref())
    }

    /// True when any argument after the subcommand is one of `flags`.
    pub fn has_flag(&self, flags: &[&str]) -> bool {
        self.args.iter().any(|w| flags.iter().any(|f| w.is(f)))
    }

    /// True when a short-option cluster (`-fd`) among the arguments, before
    /// any `--`, contains `c`.
    pub fn has_short(&self, c: char) -> bool {
        self.options()
            .any(|t| t.starts_with('-') && !t.starts_with("--") && t[1..].contains(c))
    }

    /// Argument values before `--`.
    pub fn options(&self) -> impl Iterator<Item = &str> {
        self.args.iter().map(Word::text).take_while(|t| *t != "--")
    }

    /// Arguments that are not options: after `--`, or not starting with `-`.
    pub fn operands(&self) -> Vec<&Word> {
        let mut out = Vec::new();
        let mut after = false;
        for w in self.args {
            let t = w.text();
            if !after && t == "--" {
                after = true;
                continue;
            }
            if after || !t.starts_with('-') {
                out.push(w);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<Word> {
        s.split_whitespace().map(Word::lit).collect()
    }

    #[test]
    fn wrappers_are_stripped_and_env_assignments_kept() {
        let mut c = SimpleCommand::from_words(&[]);
        c.argv = words("sudo -u root env -i A=1 nohup git push -f");
        let (env, argv) = c.effective();
        assert_eq!(argv[0].text(), "git");
        assert_eq!(env, vec![("A".into(), Word::lit("1"))]);
        assert_eq!(c.name(), Some("git"));
        c.argv = words("timeout -s KILL 10 git status");
        assert_eq!(c.name(), Some("git"));
    }

    #[test]
    fn more_wrappers_and_env_chdir() {
        let mut c = SimpleCommand::from_words(&[]);
        for line in [
            "exec -a name git status",
            "doas -u root git status",
            "stdbuf -o L git status",
            "setsid git status",
            "ionice -c 3 nice -n 5 git status",
            "caffeinate -t 60 git status",
        ] {
            c.argv = words(line);
            assert_eq!(c.name(), Some("git"), "{line}");
        }
        c.argv = words("sudo A=1 B=2 git status");
        assert_eq!(c.name(), Some("git"));
        assert_eq!(c.effective().0.len(), 2);
        c.argv = words("env -C /a --chdir=b X=1 git status");
        assert_eq!(c.name(), Some("git"));
        assert_eq!(c.chdir().unwrap().text(), "/a/b");
        assert_eq!(c.run_dir(), Cwd::Path("/a/b".into()));
        c.cwd = Cwd::Path("/w".into());
        c.argv = words("env -C sub git status");
        assert_eq!(c.run_dir(), Cwd::Path("/w/sub".into()));
        c.argv = words("git status");
        assert_eq!(c.run_dir(), Cwd::Path("/w".into()));
    }

    #[test]
    fn options_missing_their_value_do_not_panic() {
        let mut c = SimpleCommand::from_words(&[]);
        for line in [
            "env -u",
            "env -C",
            "sudo -u",
            "timeout",
            "env A=1 -u",
            "doas -u root env -u",
        ] {
            c.argv = words(line);
            let _ = c.effective();
            let _ = c.run_dir();
            let _ = c.write_targets();
        }
    }

    #[test]
    fn write_targets_name_the_files_written() {
        let targets = |line: &str| {
            let mut c = SimpleCommand::from_words(&[]);
            c.argv = words(line);
            c.write_targets()
                .iter()
                .map(|w| w.text().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(targets("tee -a a b"), ["a", "b"]);
        assert_eq!(targets("tee --help"), Vec::<String>::new());
        assert_eq!(targets("sed -i s/a/b/ f g"), ["f", "g"]);
        assert_eq!(targets("sed -i.bak -e s/a/b/ f"), ["f"]);
        assert_eq!(targets("sed -Ei s/a/b/ f"), ["f"]);
        assert_eq!(targets("sed -n p f"), Vec::<String>::new());
        assert_eq!(targets("cp -r a b dest"), ["dest"]);
        assert_eq!(targets("cp -t dest a b"), ["dest"]);
        assert_eq!(targets("mv a b"), ["b", "a"]);
        assert_eq!(targets("rm -rf x y"), ["x", "y"]);
        assert_eq!(targets("touch -d now f"), ["f"]);
        assert_eq!(targets("mkdir -m 700 d"), ["d"]);
        assert_eq!(targets("sudo tee /etc/x"), ["/etc/x"]);
        assert_eq!(targets("cat f"), Vec::<String>::new());
        let mut c = SimpleCommand::from_words(&["echo", "hi"]);
        c.writes.push(Word::lit("out"));
        assert_eq!(c.write_targets()[0].text(), "out");
    }

    #[test]
    fn git_globals_are_skipped() {
        let w = words("git -c a=b --no-pager -C /x -C y --git-dir=/g commit -m x");
        let g = GitInvocation::parse(&w).unwrap();
        assert_eq!(g.sub_name(), Some("commit"));
        assert_eq!(g.c_hops.len(), 2);
        assert_eq!(g.dir_overrides[0].text(), "/g");
        assert!(g.unknown_option.is_none());
        let w = words("git --frobnicate commit");
        assert!(GitInvocation::parse(&w).unwrap().unknown_option.is_some());
        assert!(GitInvocation::parse(&words("ls")).is_none());
    }

    #[test]
    fn operands_and_clusters() {
        let w = words("git clean -xdf -- .");
        let g = GitInvocation::parse(&w).unwrap();
        assert!(g.has_short('f'));
        assert_eq!(g.operands()[0].text(), ".");
    }
}
