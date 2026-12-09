//! The kernel's verbs, each defined once (docs/foreleaf.md section 3): its
//! name, what it does, its parameters, the schema of its `--json` output and
//! its exit codes. The `foremain leaf` command line is built from this list,
//! and `cargo xtask leaf-surface` writes the leaf row of docs/commands.md
//! from it; later adapters (MCP tools, HTTP routes) take it as well.

/// What a parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// A positional value; `true` when required.
    Positional(bool),
    /// Any number of positional values.
    Many,
    /// `--name` with no value.
    Flag,
    /// `--name <VALUE>`, text.
    Text,
    /// `--name <VALUE>`, an unsigned number.
    Number,
    /// `--name <VALUE>`, a port.
    Port,
}

/// One parameter of a verb.
#[derive(Debug, Clone, Copy)]
pub struct Param {
    /// Its name, and its long flag when it is not positional.
    pub name: &'static str,
    /// A one-letter short flag.
    pub short: Option<char>,
    /// What it takes.
    pub takes: Takes,
    /// The placeholder in usage, such as `PAGE` or `DURATION`.
    pub value_name: Option<&'static str>,
    /// Its default value.
    pub default: Option<&'static str>,
    /// One line of help.
    pub help: &'static str,
}

/// One verb.
#[derive(Debug, Clone, Copy)]
pub struct Verb {
    /// `foremain leaf <name>`.
    pub name: &'static str,
    /// One line: what it does.
    pub about: &'static str,
    /// Its parameters, `--json` excluded: every verb takes it.
    pub params: &'static [Param],
    /// The schema of each `--json` line it prints.
    pub output: &'static [&'static str],
    /// Its exit codes.
    pub exits: &'static [(u8, &'static str)],
}

const fn positional(
    name: &'static str,
    required: bool,
    value_name: &'static str,
    help: &'static str,
) -> Param {
    Param {
        name,
        short: None,
        takes: Takes::Positional(required),
        value_name: Some(value_name),
        default: None,
        help,
    }
}

const fn flag(name: &'static str, help: &'static str) -> Param {
    Param {
        name,
        short: None,
        takes: Takes::Flag,
        value_name: None,
        default: None,
        help,
    }
}

const fn option(
    name: &'static str,
    takes: Takes,
    value_name: &'static str,
    help: &'static str,
) -> Param {
    Param {
        name,
        short: None,
        takes,
        value_name: Some(value_name),
        default: None,
        help,
    }
}

const TIMEOUT: Param = Param {
    default: Some("30m"),
    ..option(
        "timeout",
        Takes::Text,
        "DURATION",
        "How long to wait: 90s, 30m, 2h",
    )
};

const SINCE: Param = option("since", Takes::Number, "SEQ", "Only events after this seq");

/// Every verb, in the order `foremain leaf --help` lists them.
pub const VERBS: &[Verb] = &[
    Verb {
        name: "build",
        about: "Make a page from data and a template, or stamp a hand-written page with the runtime and its policy",
        params: &[
            positional(
                "page",
                false,
                "PAGE",
                "A hand-written page to stamp (- for stdin)",
            ),
            option(
                "data",
                Takes::Text,
                "JSON|-",
                "The page's data: a JSON file, or - for stdin",
            ),
            option(
                "template",
                Takes::Text,
                "NAME|FILE",
                "approve, choose, report, or a template file",
            ),
            Param {
                short: Some('o'),
                ..option(
                    "out",
                    Takes::Text,
                    "FILE",
                    "Write the page here (default stdout)",
                )
            },
            flag("rebind", "Rewrite every bound text from the data block"),
        ],
        output: &["leaf.build.v1"],
        exits: &[(0, "built"), (1, "refused"), (2, "usage")],
    },
    Verb {
        name: "check",
        about: "Verify a page; every refusal prints a code, a line and its fix",
        params: &[positional("page", true, "PAGE", "The page (- for stdin)")],
        output: &["leaf.check.v1"],
        exits: &[(0, "clean"), (1, "refused"), (2, "unreadable")],
    },
    Verb {
        name: "get",
        about: "Read a page as data, without a browser",
        params: &[
            positional("page", true, "PAGE", "The page (- for stdin)"),
            flag("data", "Only the data block"),
            flag("manifest", "Only the manifest"),
            flag("digest", "Only the digest, sha256:<hex>"),
        ],
        output: &["leaf.get.v1"],
        exits: &[(0, "read"), (2, "not a page")],
    },
    Verb {
        name: "open",
        about: "Serve the page on loopback, collect answers in its inbox, print the submitted answer and exit",
        params: &[
            positional("page", true, "PAGE", "The page"),
            flag(
                "phone",
                "Print the address under serve.origin, with a QR code, for a phone on the private network",
            ),
            TIMEOUT,
            option(
                "port",
                Takes::Port,
                "PORT",
                "Loopback port (default 4174; 0 picks a free one)",
            ),
            option(
                "since",
                Takes::Number,
                "SEQ",
                "Return a submit after this seq (default: the inbox's last, so only a new answer)",
            ),
        ],
        output: &["leaf.event.v1"],
        exits: &[
            (0, "answered"),
            (1, "refused"),
            (2, "unreadable, or no phone address"),
            (4, "timed out"),
        ],
    },
    Verb {
        name: "wait",
        about: "Block until the page's inbox holds a submitted answer, and print it",
        params: &[
            positional("page", true, "PAGE", "The page, or its digest"),
            TIMEOUT,
            SINCE,
            flag("any", "Return on any event, not only a submit"),
        ],
        output: &["leaf.event.v1"],
        exits: &[(0, "answered"), (2, "no page"), (4, "timed out")],
    },
    Verb {
        name: "events",
        about: "Print the page's inbox",
        params: &[
            positional("page", true, "PAGE", "The page, or its digest"),
            SINCE,
            flag("follow", "Keep printing new events"),
            flag("state", "The latest value of each control, per viewer"),
            option(
                "match",
                Takes::Text,
                "EXPR",
                "Only events whose address <digest>/<control> matches; * one part, ** any",
            ),
        ],
        output: &["leaf.event.v1", "leaf.state.v1"],
        exits: &[(0, "printed"), (2, "no page")],
    },
    Verb {
        name: "answer",
        about: "Answer from the terminal (a bare control name presses a button or submit), or append answers copied out of a page (-)",
        params: &[
            positional("page", true, "PAGE", "The page, or its digest"),
            Param {
                takes: Takes::Many,
                ..positional(
                    "answers",
                    false,
                    "CONTROL[=VALUE]",
                    "Answers in order; - reads copied answers on stdin",
                )
            },
        ],
        output: &["leaf.event.v1"],
        exits: &[(0, "appended"), (1, "refused"), (2, "no page")],
    },
    Verb {
        name: "explain",
        about: "What a LEAF- code means, its cause and its fix",
        params: &[positional(
            "code",
            true,
            "CODE",
            "A code such as LEAF-012, or 012",
        )],
        output: &["leaf.explain.v1"],
        exits: &[(0, "explained"), (2, "no such code")],
    },
];

/// The verb `name`.
pub fn verb(name: &str) -> Option<&'static Verb> {
    VERBS.iter().find(|v| v.name == name)
}

/// The leaf row of docs/commands.md.
pub fn commands_row() -> String {
    let names: Vec<&str> = VERBS.iter().map(|v| v.name).collect();
    format!(
        "| Pages people answer | `foremain leaf {}`: an agent makes a page from JSON, a person answers it in a browser or on a phone (`open --phone`), the agent reads the answer as a `leaf.event.v1` line; refusals are `LEAF-` codes ([foreleaf.md](foreleaf.md), [leaf-errors.md](leaf-errors.md)) |",
        names.join("\\|")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_params_are_unique() {
        let mut names: Vec<&str> = VERBS.iter().map(|v| v.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), VERBS.len());
        for v in VERBS {
            let mut p: Vec<&str> = v.params.iter().map(|p| p.name).collect();
            p.sort_unstable();
            p.dedup();
            assert_eq!(p.len(), v.params.len(), "{}", v.name);
            assert!(
                !p.contains(&"json"),
                "{}: --json is added to every verb",
                v.name
            );
            assert!(!v.output.is_empty() && !v.exits.is_empty(), "{}", v.name);
        }
    }
}
