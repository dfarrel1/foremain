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
        }
    }

    /// The argv with wrapper commands removed (`env`, `command`, `sudo`,
    /// `nohup`, `time`, `nice`, `timeout`, `exec`, `xargs`, `doas`,
    /// `stdbuf`), and every `NAME=value` the command will see in its
    /// environment: its own prefix assignments plus those given to `env`.
    pub fn effective(&self) -> (Vec<(String, Word)>, &[Word]) {
        let mut env = self.assignments.clone();
        let mut argv: &[Word] = &self.argv;
        while let Some(first) = argv.first().and_then(|w| w.literal.as_deref()) {
            let name = basename(first);
            let skip = match name {
                "command" | "builtin" | "exec" | "nohup" | "doas" | "stdbuf" => {
                    skip_flags(argv, &[])
                }
                "time" => skip_flags(argv, &["-f", "-o"]),
                "sudo" => skip_flags(
                    argv,
                    &["-u", "-g", "-h", "-p", "-C", "-D", "-U", "-r", "-t"],
                ),
                "nice" => skip_flags(argv, &["-n"]),
                "xargs" => skip_flags(
                    argv,
                    &[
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
                ),
                "timeout" => {
                    // timeout [options] DURATION COMMAND...
                    let n = skip_flags(argv, &["-s", "-k", "--signal", "--kill-after"]);
                    if n < argv.len() { n + 1 } else { n }
                }
                "env" => {
                    let mut i = 1;
                    while let Some(w) = argv.get(i) {
                        let t = w.text();
                        if t == "-u" || t == "--unset" || t == "-C" || t == "--chdir" {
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
                _ => 0,
            };
            if skip == 0 || skip > argv.len() {
                break;
            }
            argv = &argv[skip..];
        }
        (env, argv)
    }

    /// The command name after wrappers, when known (its basename).
    pub fn name(&self) -> Option<&str> {
        self.effective()
            .1
            .first()
            .and_then(|w| w.literal.as_deref())
            .map(basename)
    }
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
