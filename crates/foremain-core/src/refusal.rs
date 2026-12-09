//! How a command says no: one [`Refusal`] (what, why, the fix, and a
//! stable [`Code`]) and one table of exit codes ([`Exit`]).
//!
//! Every command prints a refusal the same way:
//!
//! ```text
//! foremain <command>: <what>
//!   why: <why>
//!   fix: <fix>
//! ```
//!
//! and leaves with the code [`Exit`] gives its kind of outcome. A code names
//! a refusal that scripts and the error catalogue can rely on; its text may
//! change, its name may not.

use std::fmt;

/// What a command's exit status means. One table for every command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Done; nothing wrong.
    Ok,
    /// Refused, failed, or a check found problems.
    Failed,
    /// The command line is wrong, or the command is designed and not built.
    Usage,
    /// A time limit passed before the thing waited for happened.
    TimeLimit,
    /// The program to run was found and could not be started.
    NotExecutable,
    /// The program to run was not found.
    NotFound,
}

impl Exit {
    /// Every row of the table, in code order.
    pub const ALL: [Exit; 6] = [
        Exit::Ok,
        Exit::Failed,
        Exit::Usage,
        Exit::TimeLimit,
        Exit::NotExecutable,
        Exit::NotFound,
    ];

    /// The process exit code.
    pub const fn code(self) -> u8 {
        match self {
            Exit::Ok => 0,
            Exit::Failed => 1,
            Exit::Usage => 2,
            Exit::TimeLimit => 3,
            Exit::NotExecutable => 126,
            Exit::NotFound => 127,
        }
    }

    /// One line on what the code means.
    pub const fn meaning(self) -> &'static str {
        match self {
            Exit::Ok => "done; nothing wrong",
            Exit::Failed => "refused, failed, or a check found problems",
            Exit::Usage => "the command line is wrong, or the command is designed and not built",
            Exit::TimeLimit => "a time limit passed before the thing waited for happened",
            Exit::NotExecutable => "the program to run was found and could not be started",
            Exit::NotFound => "the program to run was not found",
        }
    }
}

/// A stable name for a kind of refusal. Variants are added, never renamed
/// or removed; the catalogue page lists each with what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Code {
    /// The command is not in a git repository it needs.
    NotARepo,
    /// The repository's marker file cannot be used.
    BadMarker,
    /// A path foremAIn needs (home, state, config) cannot be found.
    NoPath,
    /// The user config does not parse.
    BadUserConfig,
    /// The forge cannot do the operation or answered with an error.
    Forge,
    /// A remote the command needs is missing or unreachable.
    NoRemote,
    /// Input the command reads (a file, standard input) is not what it takes.
    BadInput,
    /// A write was refused because it could lose work or break a session.
    Unsafe,
    /// A refusal not yet given its own code.
    Other,
}

impl Code {
    /// Every code, in catalogue order.
    pub const ALL: [Code; 9] = [
        Code::NotARepo,
        Code::BadMarker,
        Code::NoPath,
        Code::BadUserConfig,
        Code::Forge,
        Code::NoRemote,
        Code::BadInput,
        Code::Unsafe,
        Code::Other,
    ];

    /// The code as scripts and the catalogue see it.
    pub const fn id(self) -> &'static str {
        match self {
            Code::NotARepo => "not-a-repo",
            Code::BadMarker => "bad-marker",
            Code::NoPath => "no-path",
            Code::BadUserConfig => "bad-user-config",
            Code::Forge => "forge",
            Code::NoRemote => "no-remote",
            Code::BadInput => "bad-input",
            Code::Unsafe => "unsafe",
            Code::Other => "other",
        }
    }

    /// What the code means, for the catalogue.
    pub const fn meaning(self) -> &'static str {
        match self {
            Code::NotARepo => "the command is not in a git repository it needs",
            Code::BadMarker => "the repository's marker file cannot be used",
            Code::NoPath => "a path foremAIn needs (home, state, config) cannot be found",
            Code::BadUserConfig => "the user config does not parse",
            Code::Forge => "the forge cannot do the operation or answered with an error",
            Code::NoRemote => "a remote the command needs is missing or unreachable",
            Code::BadInput => "input the command reads is not what it takes",
            Code::Unsafe => "a write was refused because it could lose work or break a session",
            Code::Other => "a refusal not yet given its own code",
        }
    }
}

/// A refusal: what was refused, why, and the exact fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Its kind.
    pub code: Code,
    /// What was refused or failed.
    pub what: String,
    /// Why it matters.
    pub why: String,
    /// What to run or change.
    pub fix: String,
}

impl Refusal {
    /// A refusal of kind `code`.
    pub fn new(
        code: Code,
        what: impl Into<String>,
        why: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            code,
            what: what.into(),
            why: why.into(),
            fix: fix.into(),
        }
    }

    /// The text a command prints, `foremain <command>: ...`.
    pub fn render(&self, command: &str) -> String {
        format!("foremain {command}: {self}")
    }

    /// The exit status a refusal leaves with.
    pub const fn exit(&self) -> Exit {
        Exit::Failed
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\n  why: {}\n  fix: {}", self.what, self.why, self.fix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_refusal_renders_what_why_and_fix() {
        let r = Refusal::new(
            Code::NoRemote,
            "no remote",
            "a forge is found through one",
            "git remote add origin <url>",
        );
        assert_eq!(
            r.render("forge status"),
            "foremain forge status: no remote\n  why: a forge is found through one\n  fix: git remote add origin <url>"
        );
        assert_eq!(r.exit().code(), 1);
    }

    #[test]
    fn codes_and_exits_are_listed_once_with_distinct_ids() {
        let ids: BTreeSet<&str> = Code::ALL.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), Code::ALL.len());
        assert!(
            ids.iter()
                .all(|i| i.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
        );
        let codes: BTreeSet<u8> = Exit::ALL.iter().map(|e| e.code()).collect();
        assert_eq!(codes.len(), Exit::ALL.len());
        let mut sorted = Exit::ALL.to_vec();
        sorted.sort_by_key(|e| e.code());
        assert_eq!(sorted, Exit::ALL.to_vec(), "keep Exit::ALL in code order");
    }
}
