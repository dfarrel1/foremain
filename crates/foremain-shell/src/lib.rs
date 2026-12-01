//! Parse a bash command line into the simple commands the guards read
//! (design 7.1).
//!
//! `brush-parser` (pinned exactly) does the parsing; this crate walks its
//! syntax tree and records, for every simple command bash could run: the
//! words after quote removal, the `NAME=value` assignments, the directory a
//! `cd` left the shell in, and the here-documents fed to it. Commands inside
//! `$(...)`, backticks, process substitutions, `bash -c` strings, `eval` and
//! here-documents fed to a shell are walked too, because they run.
//!
//! When the parser rejects a command, [`parse`] falls back to a token-level
//! scan (design 13.3) and says so in [`ParseStatus::Fallback`].
//!
//! This crate decides no policy and does no I/O.

pub mod seeds;

use std::panic::{AssertUnwindSafe, catch_unwind};

use brush_parser::ast::{
    self, AndOr, Command, CommandPrefixOrSuffixItem, CompoundCommand, CompoundList,
    ExtendedTestExpr, IoFileRedirectKind, IoFileRedirectTarget, IoRedirect, SeparatorOperator,
};
use brush_parser::word::{self, WordPiece, WordPieceWithSource};
use brush_parser::{Parser, ParserOptions};
use foremain_core::command::{
    Cwd, Origin, ParseStatus, ParsedCommand, SimpleCommand, Word, split_assignment,
};

/// Nesting limit for substitutions, `bash -c` strings and here-documents.
/// Anything deeper is scanned at the token level instead.
const MAX_DEPTH: usize = 8;

/// Longest command line parsed as bash; longer input is scanned at the
/// token level. A hook must answer in milliseconds whatever it is given.
pub const MAX_LEN: usize = 256 * 1024;

/// Deeper parenthesis nesting goes to the token-level scan: the parser's
/// backtracking grows exponentially with it (found by fuzzing).
const MAX_PAREN_DEPTH: usize = 10;

/// Time budget for one call to [`parse`], shared by every nested parse it
/// makes (substitutions, `-c` strings, here-documents): once it is spent,
/// what is left is scanned at the token level.
const PARSE_BUDGET: std::time::Duration = std::time::Duration::from_millis(1500);

/// Shells whose `-c` string or standard input is a command line.
const SHELLS: &[&str] = &["bash", "sh", "zsh", "dash", "ksh", "mksh", "ash"];

/// Parse `command` as bash.
pub fn parse(command: &str) -> ParsedCommand {
    parse_within(command, PARSE_BUDGET)
}

/// [`parse`] with its time budget given, for tests.
fn parse_within(command: &str, budget: std::time::Duration) -> ParsedCommand {
    let mut w = Walker {
        out: Vec::new(),
        depth: 0,
        deadline: std::time::Instant::now() + budget,
    };
    let status = if command.len() > MAX_LEN {
        w.fallback(command, &Cwd::Session, Origin::TopLevel, &[]);
        ParseStatus::Fallback {
            error: format!("command longer than {MAX_LEN} bytes"),
        }
    } else {
        match program(command, w.deadline) {
            Ok(prog) => {
                let mut st = State::default();
                w.program(&prog, &mut st, Origin::TopLevel);
                ParseStatus::Parsed
            }
            Err(error) => {
                w.fallback(command, &Cwd::Session, Origin::TopLevel, &[]);
                ParseStatus::Fallback { error }
            }
        }
    };
    ParsedCommand {
        status,
        commands: w.out,
    }
}

fn options() -> ParserOptions {
    ParserOptions {
        // Tildes stay as written; the guard resolves `~` against the home it
        // is given.
        tilde_expansion_at_word_start: false,
        ..ParserOptions::default()
    }
}

fn program(text: &str, deadline: std::time::Instant) -> Result<ast::Program, String> {
    let Some(budget) = deadline.checked_duration_since(std::time::Instant::now()) else {
        return Err(format!(
            "the parse budget of {} ms is spent",
            PARSE_BUDGET.as_millis()
        ));
    };
    let depth = paren_depth(text);
    if depth > MAX_PAREN_DEPTH {
        return Err(format!(
            "parentheses nested {depth} deep (more than {MAX_PAREN_DEPTH})"
        ));
    }
    // The parser runs on its own thread under a time budget: a hook must
    // answer, and a pathological input must not hold it past the harness's
    // timeout (which would skip the guards). On timeout the thread is left
    // to finish; the hook process exits soon after.
    let owned = text.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("foremain-parse".into())
        .spawn(move || {
            let opts = options();
            let run =
                || Parser::new(std::io::BufReader::new(owned.as_bytes()), &opts).parse_program();
            let r = match catch_unwind(AssertUnwindSafe(run)) {
                Ok(Ok(p)) => Ok(p),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("the parser failed on this input".to_owned()),
            };
            let _ = tx.send(r);
        });
    if spawned.is_err() {
        return Err("could not start the parser thread".to_owned());
    }
    match rx.recv_timeout(budget) {
        Ok(r) => r,
        Err(_) => Err(format!(
            "the parser ran past the parse budget of {} ms",
            PARSE_BUDGET.as_millis()
        )),
    }
}

/// Deepest nesting of `(` in the text, skipping single-quoted text and the
/// plain text of double quotes (a `$(` inside double quotes still counts):
/// a commit message's parentheses are prose, not code. It may still
/// over-count, never meaningfully under-count, and the parse budget bounds
/// what it misses.
fn paren_depth(text: &str) -> usize {
    let (mut depth, mut max) = (0usize, 0usize);
    // One entry per open parenthesis: for a `$(`, the double-quote state it
    // returns to when it closes; `None` for a plain `(`.
    let mut in_dq = false;
    let mut open: Vec<Option<bool>> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '\'' if !in_dq => {
                for d in chars.by_ref() {
                    if d == '\'' {
                        break;
                    }
                }
            }
            '"' => in_dq = !in_dq,
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                open.push(Some(in_dq));
                in_dq = false;
                depth += 1;
                max = max.max(depth);
            }
            '(' if !in_dq => {
                open.push(None);
                depth += 1;
                max = max.max(depth);
            }
            ')' if !in_dq => {
                depth = depth.saturating_sub(1);
                if let Some(Some(back)) = open.pop() {
                    in_dq = back;
                }
            }
            _ => {}
        }
    }
    max
}

/// What the shell carries from one command to the next.
#[derive(Debug, Clone)]
struct State {
    cwd: Cwd,
    scope: Vec<(String, Word)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cwd: Cwd::Session,
            scope: Vec::new(),
        }
    }
}

impl State {
    /// After a branch that may or may not have run: a directory it changed
    /// is no longer known.
    fn merge_branch(&mut self, branch: &State) {
        if branch.cwd != self.cwd {
            self.cwd = Cwd::Unknown;
        }
    }
}

#[derive(Debug)]
struct Walker {
    out: Vec<SimpleCommand>,
    depth: usize,
    /// When the whole call's parse budget runs out.
    deadline: std::time::Instant,
}

impl Walker {
    fn program(&mut self, prog: &ast::Program, st: &mut State, origin: Origin) {
        for cc in &prog.complete_commands {
            self.compound_list(cc, st, origin);
        }
    }

    fn compound_list(&mut self, list: &CompoundList, st: &mut State, origin: Origin) {
        for item in &list.0 {
            if matches!(item.1, SeparatorOperator::Async) {
                self.and_or(&item.0, &mut st.clone(), origin);
            } else {
                self.and_or(&item.0, st, origin);
            }
        }
    }

    fn and_or(&mut self, list: &ast::AndOrList, st: &mut State, origin: Origin) {
        let start = st.clone();
        self.pipeline(&list.first, st, origin);
        let first_is_simple =
            list.first.seq.len() == 1 && matches!(list.first.seq[0], Command::Simple(_));
        for (i, next) in list.additional.iter().enumerate() {
            match next {
                AndOr::And(p) => self.pipeline(p, st, origin),
                AndOr::Or(p) => {
                    // Runs only when what came before failed. A lone simple
                    // command that failed changed nothing (a failed cd stays
                    // put); after anything longer, a changed directory is no
                    // longer known.
                    let mut alt = st.clone();
                    if i == 0 && first_is_simple {
                        alt.cwd = start.cwd.clone();
                    } else {
                        alt.merge_branch(&start);
                    }
                    self.pipeline(p, &mut alt, origin);
                    st.merge_branch(&alt);
                }
            }
        }
    }

    fn pipeline(&mut self, p: &ast::Pipeline, st: &mut State, origin: Origin) {
        if p.seq.len() == 1 {
            self.command(&p.seq[0], st, origin);
        } else {
            // Each part of a pipeline runs in its own subshell.
            for c in &p.seq {
                self.command(c, &mut st.clone(), origin);
            }
        }
    }

    fn command(&mut self, c: &Command, st: &mut State, origin: Origin) {
        match c {
            Command::Simple(sc) => self.simple(sc, st, origin),
            Command::Compound(cc, redirects) => {
                let mut writes = Vec::new();
                if let Some(r) = redirects {
                    for io in &r.0 {
                        let mut docs = Vec::new();
                        self.redirect(io, st, &mut docs, &mut writes);
                    }
                }
                self.compound(cc, st, origin);
                self.bare_writes(writes, st, origin);
            }
            Command::Function(f) => {
                // The body may never run; walk it anyway, in its own state.
                self.compound(&f.body.0, &mut st.clone(), origin);
            }
        }
    }

    fn branch_list(&mut self, list: &CompoundList, st: &mut State, origin: Origin) {
        let mut b = st.clone();
        self.compound_list(list, &mut b, origin);
        st.merge_branch(&b);
    }

    fn compound(&mut self, cc: &CompoundCommand, st: &mut State, origin: Origin) {
        match cc {
            CompoundCommand::BraceGroup(g) => self.compound_list(&g.list, st, origin),
            CompoundCommand::Subshell(s) => self.compound_list(&s.list, &mut st.clone(), origin),
            CompoundCommand::ForClause(f) => {
                if let Some(values) = &f.values {
                    for v in values {
                        self.word(&v.value, &st.cwd);
                    }
                }
                self.branch_list(&f.body.list, st, origin);
            }
            CompoundCommand::ArithmeticForClause(f) => self.branch_list(&f.body.list, st, origin),
            CompoundCommand::CaseClause(c) => {
                self.word(&c.value.value, &st.cwd);
                for item in &c.cases {
                    if let Some(list) = &item.cmd {
                        self.branch_list(list, st, origin);
                    }
                }
            }
            CompoundCommand::IfClause(i) => {
                self.branch_list(&i.condition, st, origin);
                self.branch_list(&i.then, st, origin);
                if let Some(elses) = &i.elses {
                    for e in elses {
                        if let Some(cond) = &e.condition {
                            self.branch_list(cond, st, origin);
                        }
                        self.branch_list(&e.body, st, origin);
                    }
                }
            }
            CompoundCommand::WhileClause(w) | CompoundCommand::UntilClause(w) => {
                self.branch_list(&w.0, st, origin);
                self.branch_list(&w.1.list, st, origin);
            }
            CompoundCommand::Coprocess(c) => self.command(&c.body, &mut st.clone(), origin),
            CompoundCommand::ExtendedTest(t) => self.test_expr(&t.expr, &st.cwd),
            CompoundCommand::Arithmetic(_) => {}
        }
    }

    fn test_expr(&mut self, e: &ExtendedTestExpr, cwd: &Cwd) {
        match e {
            ExtendedTestExpr::And(a, b) | ExtendedTestExpr::Or(a, b) => {
                self.test_expr(a, cwd);
                self.test_expr(b, cwd);
            }
            ExtendedTestExpr::Not(a) | ExtendedTestExpr::Parenthesized(a) => self.test_expr(a, cwd),
            ExtendedTestExpr::UnaryTest(_, w) => {
                self.word(&w.value, cwd);
            }
            ExtendedTestExpr::BinaryTest(_, a, b) => {
                self.word(&a.value, cwd);
                self.word(&b.value, cwd);
            }
        }
    }

    /// Resolve a word and walk the commands its substitutions run.
    fn word(&mut self, raw: &str, cwd: &Cwd) -> Word {
        let (w, subs) = resolve(raw);
        for s in subs {
            self.nested(&s, cwd, Origin::Substitution, &[]);
        }
        w
    }

    /// Parse and walk nested shell text (a substitution, a `-c` string, a
    /// here-document fed to a shell) in a subshell of the current state.
    fn nested(&mut self, text: &str, cwd: &Cwd, origin: Origin, scope: &[(String, Word)]) {
        if self.depth >= MAX_DEPTH || text.len() > MAX_LEN {
            self.fallback(text, cwd, origin, scope);
            return;
        }
        self.depth += 1;
        match program(text, self.deadline) {
            Ok(prog) => {
                let mut st = State {
                    cwd: cwd.clone(),
                    scope: scope.to_vec(),
                };
                self.program(&prog, &mut st, origin);
            }
            Err(_) => self.fallback(text, cwd, origin, scope),
        }
        self.depth -= 1;
    }

    /// Record a redirection with no command of its own to carry it (`> f`,
    /// or one on a compound command).
    fn bare_writes(&mut self, writes: Vec<Word>, st: &State, origin: Origin) {
        if writes.is_empty() {
            return;
        }
        self.out.push(SimpleCommand {
            assignments: Vec::new(),
            argv: Vec::new(),
            cwd: st.cwd.clone(),
            origin,
            stdin_docs: Vec::new(),
            scope: st.scope.clone(),
            writes,
        });
    }

    fn redirect(
        &mut self,
        io: &IoRedirect,
        st: &State,
        docs: &mut Vec<(String, bool)>,
        writes: &mut Vec<Word>,
    ) {
        match io {
            IoRedirect::File(_, kind, target) => match target {
                IoFileRedirectTarget::Filename(w) => {
                    let w = self.word(&w.value, &st.cwd);
                    if matches!(
                        kind,
                        IoFileRedirectKind::Write
                            | IoFileRedirectKind::Append
                            | IoFileRedirectKind::Clobber
                            | IoFileRedirectKind::ReadAndWrite
                    ) {
                        writes.push(w);
                    }
                }
                IoFileRedirectTarget::Duplicate(w) => {
                    let w = self.word(&w.value, &st.cwd);
                    // `>&2` and `>&-` name descriptors; `>& file` names a file.
                    let t = w.text();
                    if matches!(kind, IoFileRedirectKind::DuplicateOutput)
                        && !t.is_empty()
                        && t != "-"
                        && !t.trim_end_matches('-').chars().all(|c| c.is_ascii_digit())
                    {
                        writes.push(w);
                    }
                }
                IoFileRedirectTarget::ProcessSubstitution(_, sub) => {
                    self.compound_list(&sub.list, &mut st.clone(), Origin::Substitution);
                }
                IoFileRedirectTarget::Fd(_) => {}
            },
            IoRedirect::HereDocument(_, doc) => {
                docs.push((doc.doc.value.clone(), doc.requires_expansion));
            }
            IoRedirect::HereString(_, w) => {
                let w = self.word(&w.value, &st.cwd);
                docs.push((w.text().to_owned(), false));
            }
            IoRedirect::OutputAndError(w, _) => {
                let w = self.word(&w.value, &st.cwd);
                writes.push(w);
            }
        }
    }

    /// The assignments, words and here-documents of a simple command, with
    /// the commands its substitutions run walked on the way.
    #[allow(clippy::type_complexity)]
    fn parts(
        &mut self,
        sc: &ast::SimpleCommand,
        st: &State,
    ) -> (
        Vec<(String, Word)>,
        Vec<Word>,
        Vec<(String, bool)>,
        Vec<Word>,
    ) {
        let mut assignments = Vec::new();
        let mut argv = Vec::new();
        let mut docs: Vec<(String, bool)> = Vec::new();
        let mut writes: Vec<Word> = Vec::new();
        for item in sc.prefix.iter().flat_map(|p| p.0.iter()) {
            match item {
                CommandPrefixOrSuffixItem::AssignmentWord(a, _) => {
                    let name = match &a.name {
                        ast::AssignmentName::VariableName(n)
                        | ast::AssignmentName::ArrayElementName(n, _) => n.clone(),
                    };
                    let value = match &a.value {
                        ast::AssignmentValue::Scalar(w) => self.word(&w.value, &st.cwd),
                        ast::AssignmentValue::Array(items) => {
                            for (k, v) in items {
                                if let Some(k) = k {
                                    self.word(&k.value, &st.cwd);
                                }
                                self.word(&v.value, &st.cwd);
                            }
                            Word {
                                raw: String::new(),
                                literal: None,
                            }
                        }
                    };
                    assignments.push((name, value));
                }
                CommandPrefixOrSuffixItem::IoRedirect(io) => {
                    self.redirect(io, st, &mut docs, &mut writes);
                }
                CommandPrefixOrSuffixItem::Word(w) => argv.push(self.word(&w.value, &st.cwd)),
                CommandPrefixOrSuffixItem::ProcessSubstitution(_, sub) => {
                    self.compound_list(&sub.list, &mut st.clone(), Origin::Substitution);
                }
            }
        }
        if let Some(w) = &sc.word_or_name {
            argv.push(self.word(&w.value, &st.cwd));
        }
        for item in sc.suffix.iter().flat_map(|s| s.0.iter()) {
            match item {
                CommandPrefixOrSuffixItem::Word(w) => argv.push(self.word(&w.value, &st.cwd)),
                CommandPrefixOrSuffixItem::AssignmentWord(_, w) => {
                    argv.push(self.word(&w.value, &st.cwd));
                }
                CommandPrefixOrSuffixItem::IoRedirect(io) => {
                    self.redirect(io, st, &mut docs, &mut writes);
                }
                CommandPrefixOrSuffixItem::ProcessSubstitution(_, sub) => {
                    argv.push(Word {
                        raw: "<(...)".into(),
                        literal: None,
                    });
                    self.compound_list(&sub.list, &mut st.clone(), Origin::Substitution);
                }
            }
        }
        (assignments, argv, docs, writes)
    }

    fn simple(&mut self, sc: &ast::SimpleCommand, st: &mut State, origin: Origin) {
        let (assignments, argv, docs, writes) = self.parts(sc, st);
        if argv.is_empty() {
            // A bare assignment sets a shell variable for later commands.
            st.scope.extend(assignments);
            self.bare_writes(writes, st, origin);
            return;
        }

        let cmd = SimpleCommand {
            assignments,
            argv,
            cwd: st.cwd.clone(),
            origin,
            stdin_docs: docs.iter().map(|(d, _)| d.clone()).collect(),
            scope: st.scope.clone(),
            writes,
        };
        let name = cmd.name().map(str::to_owned);
        let eff: Vec<Word> = cmd.effective().1.to_vec();
        if let Some("export" | "declare" | "typeset" | "local" | "readonly") = name.as_deref() {
            for w in &eff[1..] {
                if let Some((k, v)) = split_assignment(w.text()) {
                    st.scope.push((
                        k.to_owned(),
                        Word {
                            raw: v.to_owned(),
                            literal: w.literal.as_ref().map(|_| v.to_owned()),
                        },
                    ));
                }
            }
        }
        let new_cwd = match name.as_deref() {
            Some("pushd") if eff.len() == 1 => Some(Cwd::Unknown),
            Some("cd" | "pushd") => Some(cd_target(&st.cwd, &eff[1..])),
            Some("popd") => Some(Cwd::Unknown),
            _ => None,
        };
        let scope = st.scope.clone();
        self.emit(cmd, &docs, &scope);
        if let Some(c) = new_cwd {
            st.cwd = c;
        }
    }

    /// Record a command, then walk what it runs: its `-c` string, a
    /// here-document fed to a shell or expanded, and `find -exec` bodies.
    fn emit(&mut self, cmd: SimpleCommand, docs: &[(String, bool)], scope: &[(String, Word)]) {
        let name = cmd.name().map(str::to_owned);
        let eff: Vec<Word> = cmd.effective().1.to_vec();
        let (shell_string, reads_stdin_as_script) = shell_input(name.as_deref(), &eff);
        let dir = cmd.run_dir();
        let execs = if name.as_deref() == Some("find") {
            find_execs(&eff, &dir)
        } else {
            Vec::new()
        };
        let origin = cmd.origin;
        self.out.push(cmd);

        match shell_string {
            Some(w) if w.literal.is_some() => {
                self.nested(w.text(), &dir, Origin::ShellString, scope);
            }
            Some(w) => self.fallback(&w.raw, &dir, Origin::ShellString, scope),
            None => {}
        }
        for (doc, expands) in docs {
            if reads_stdin_as_script {
                self.nested(doc, &dir, Origin::HeredocBody, scope);
            } else if *expands {
                // An unquoted body undergoes expansion; it is scanned
                // line by line, without quote tracking, so prose in it
                // cannot hide the commands that follow.
                self.fallback(doc, &dir, Origin::HeredocBody, scope);
            }
        }
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        for (argv, cwd) in execs {
            let sub = SimpleCommand {
                assignments: Vec::new(),
                argv,
                cwd,
                origin,
                stdin_docs: Vec::new(),
                scope: scope.to_vec(),
                writes: Vec::new(),
            };
            self.emit(sub, &[], scope);
        }
        self.depth -= 1;
    }

    /// Token-level scan (design 13.3): split at command separators and
    /// whitespace, strip quote characters, and record each piece as a simple
    /// command. No quote tracking across separators, so it errs toward
    /// finding a command where bash would see data.
    fn fallback(&mut self, text: &str, cwd: &Cwd, origin: Origin, scope: &[(String, Word)]) {
        for seg in split_segments(text) {
            let mut words: Vec<Word> = seg
                .split_whitespace()
                .map(|t| {
                    let stripped: String = t.chars().filter(|c| *c != '\'' && *c != '"').collect();
                    let literal = (!stripped.contains('$') && !stripped.contains('`'))
                        .then(|| stripped.clone());
                    Word {
                        raw: t.to_owned(),
                        literal,
                    }
                })
                .filter(|w| !w.raw.is_empty())
                .collect();
            let mut assignments = Vec::new();
            while let Some(first) = words.first() {
                match split_assignment(first.text()) {
                    Some((k, v)) if !k.is_empty() => {
                        assignments.push((
                            k.to_owned(),
                            Word {
                                raw: v.to_owned(),
                                literal: first.literal.as_ref().map(|_| v.to_owned()),
                            },
                        ));
                        words.remove(0);
                    }
                    _ => break,
                }
            }
            if words.is_empty() {
                continue;
            }
            self.out.push(SimpleCommand {
                assignments,
                argv: words,
                cwd: cwd.clone(),
                origin,
                stdin_docs: Vec::new(),
                scope: scope.to_vec(),
                writes: Vec::new(),
            });
        }
    }
}

/// For a shell or `eval`: the command-line string it runs (`-c`), and
/// whether it reads its script from standard input.
fn shell_input(name: Option<&str>, eff: &[Word]) -> (Option<Word>, bool) {
    match name {
        Some(n) if SHELLS.contains(&n) => {
            // Options that take the next word as their value.
            const VALUED: &[&str] = &["-o", "+o", "-O", "+O", "--rcfile", "--init-file"];
            let mut command_string = false;
            let mut i = 1;
            while let Some(w) = eff.get(i) {
                let t = w.text();
                if t == "--" || t == "-" {
                    i += 1;
                    break;
                }
                if VALUED.contains(&t) {
                    i += 2;
                    continue;
                }
                if t.starts_with("--") {
                    i += 1;
                    continue;
                }
                if (t.starts_with('-') || t.starts_with('+')) && t.len() > 1 {
                    // A short cluster (`-euxc`, `-ec`): `c` makes the first
                    // operand the command string; a trailing `o`/`O` takes
                    // the next word as its value.
                    command_string |= t.starts_with('-') && t[1..].contains('c');
                    i += if t.ends_with('o') || t.ends_with('O') {
                        2
                    } else {
                        1
                    };
                    continue;
                }
                break;
            }
            if command_string {
                return (eff.get(i).cloned(), false);
            }
            if eff.get(i).is_some() && !eff[i - 1].is("-s") && !eff[i - 1].is("--") {
                // A script file operand: its text is not in the command.
                return (None, false);
            }
            (None, true)
        }
        Some("eval") => {
            let text: Vec<&str> = eff[1..].iter().map(Word::text).collect();
            let literal = eff[1..]
                .iter()
                .all(|w| w.literal.is_some())
                .then(|| text.join(" "));
            (
                Some(Word {
                    raw: text.join(" "),
                    literal,
                }),
                false,
            )
        }
        _ => (None, false),
    }
}

/// The commands `find` runs with `-exec`/`-execdir`/`-ok`/`-okdir`, each
/// with the directory it runs in (`-execdir` runs in each file's directory,
/// which the text does not say).
fn find_execs(eff: &[Word], dir: &Cwd) -> Vec<(Vec<Word>, Cwd)> {
    let mut out = Vec::new();
    let mut i = 1;
    while let Some(w) = eff.get(i) {
        i += 1;
        let cwd = match w.text() {
            "-exec" | "-ok" => dir.clone(),
            "-execdir" | "-okdir" => Cwd::Unknown,
            _ => continue,
        };
        let mut body = Vec::new();
        while let Some(b) = eff.get(i) {
            i += 1;
            if b.is(";") || b.is("+") {
                break;
            }
            body.push(b.clone());
        }
        if !body.is_empty() {
            out.push((body, cwd));
        }
    }
    out
}

/// Pieces of text between command separators, for the token-level scan.
fn split_segments(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let split = match c {
            '\n' | ';' | '|' | '&' | '(' | ')' | '`' | '{' | '}' => true,
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                true
            }
            _ => false,
        };
        if split {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.retain(|s| !s.trim().is_empty());
    out
}

/// The directory after `cd`/`pushd` with these arguments.
fn cd_target(cur: &Cwd, args: &[Word]) -> Cwd {
    let operands: Vec<&Word> = args
        .iter()
        .skip_while(|w| {
            let t = w.text();
            t.starts_with('-') && t.len() > 1 && t != "--"
        })
        .filter(|w| !w.is("--"))
        .collect();
    let Some(target) = operands.first() else {
        return Cwd::Path("~".to_owned());
    };
    let Some(t) = target.literal.as_deref() else {
        return Cwd::Unknown;
    };
    if t == "-" || t.starts_with('+') {
        return Cwd::Unknown;
    }
    if t.starts_with('/') || t.starts_with('~') {
        return Cwd::Path(t.to_owned());
    }
    match cur {
        Cwd::Session => Cwd::Path(t.to_owned()),
        Cwd::Path(p) => Cwd::Path(foremain_core::path::join(p, t)),
        Cwd::Unknown => Cwd::Unknown,
    }
}

/// A word's value after quote removal, when it needs no expansion, and the
/// text of every command substitution in it.
fn resolve(raw: &str) -> (Word, Vec<String>) {
    let mut subs = Vec::new();
    let literal = match word::parse(raw, &options()) {
        Ok(pieces) => {
            let mut out = String::new();
            let known = pieces_text(&pieces, false, &mut out, &mut subs);
            known.then_some(out)
        }
        Err(_) => None,
    };
    (
        Word {
            raw: raw.to_owned(),
            literal,
        },
        subs,
    )
}

/// Append the pieces' value to `out`; false when some piece needs an
/// expansion. Substitution bodies are collected either way.
fn pieces_text(
    pieces: &[WordPieceWithSource],
    in_quotes: bool,
    out: &mut String,
    subs: &mut Vec<String>,
) -> bool {
    let mut known = true;
    for p in pieces {
        match &p.piece {
            WordPiece::Text(t) | WordPiece::SingleQuotedText(t) => out.push_str(t),
            WordPiece::AnsiCQuotedText(t) => out.push_str(&ansi_c(t)),
            WordPiece::DoubleQuotedSequence(inner)
            | WordPiece::GettextDoubleQuotedSequence(inner) => {
                known &= pieces_text(inner, true, out, subs);
            }
            WordPiece::EscapeSequence(s) => {
                let rest = s.strip_prefix('\\').unwrap_or(s);
                if in_quotes && !matches!(rest, "$" | "`" | "\"" | "\\" | "\n") {
                    out.push_str(s);
                } else if rest != "\n" {
                    out.push_str(rest);
                }
            }
            WordPiece::TildeExpansion(t) => match t {
                word::TildeExpr::Home => out.push('~'),
                _ => known = false,
            },
            WordPiece::CommandSubstitution(s) | WordPiece::BackquotedCommandSubstitution(s) => {
                subs.push(s.clone());
                known = false;
            }
            WordPiece::ParameterExpansion(_) | WordPiece::ArithmeticExpression(_) => known = false,
        }
    }
    known
}

/// Decode the escapes of an ANSI-C quoted string (`$'...'` body).
fn ansi_c(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('e' | 'E') => out.push('\x1b'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests;
