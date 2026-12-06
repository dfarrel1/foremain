//! A seeded sample week for `foremain audit`: a few hundred made-up
//! sessions of Claude Code, Codex and pi on fictional machines (`host-a` to
//! `host-d`) and repositories (`acme/widgets`, ...), written as those
//! harnesses' session logs under a home directory. The same seed always
//! writes the same bytes. Every prompt, reply, path and command is neutral
//! sample text; none of it may reach the audit's output.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::too_many_lines
)]

use std::path::Path;

use serde_json::{Value, json};

/// The seed of the site's sample week.
pub const SEED: u64 = 20_261_204;

/// 2026-11-27T12:00:00Z: the start of the audit's default seven-day window
/// when it runs at 2026-12-04T12:00:00Z.
const WEEK_START: i64 = 1_795_780_800;
const WEEK_END: i64 = WEEK_START + 7 * 86_400;
/// How many sessions the week has.
const SESSIONS: usize = 320;

const HOSTS: [&str; 4] = ["host-a", "host-b", "host-c", "host-d"];

/// Sample text the logs carry; none of it may reach any output.
pub const PROMPTS: &[&str] = &[
    "Add a check that rejects empty names in the import step.",
    "The totals on the summary page are off by one; find out why and fix it.",
    "Split the long request handler into smaller functions without changing behaviour.",
    "Add a test for the date rounding case and make it pass.",
    "Make the retry delay configurable; keep the default as it is.",
    "Update the configuration section of the readme to match the new flags.",
    "Remove the unused export helpers and their tests.",
    "The nightly job fails on its second step; read the log and fix it.",
    "Rename the settings field and update every caller.",
    "Cache the parsed template so the page renders once per request.",
];
pub const FOLLOW_UPS: &[&str] = &[
    "Looks good. Open a pull request for it.",
    "Run the full test suite before you finish.",
    "Also cover the empty list case.",
    "Merge it when the checks pass.",
    "Push it and watch the checks.",
];
pub const CORRECTIONS: &[&str] = &[
    "That is not what I asked: keep the old function and add a new one beside it.",
    "No, the field name stays the same; only the default changes.",
    "That test was passing before your change; put it back.",
];
pub const REPLIES: &[&str] = &[
    "Done. The change is in and the tests pass.",
    "Progress: the parser change is in; the tests are next.",
    "Summary: three files changed and one test added.",
    "The checks are still running; waiting for them to finish.",
    "Plan: read the handler, split it, then run the tests.",
    "Status: two of the three steps are done.",
];
pub const CONTINUE: &str = "Continue where you stopped.";
pub const EXCUSE: &str = "The two remaining failures are pre-existing failures on the main branch, unrelated to this change.";
pub const RIGHT: &str =
    "You're absolutely right. Keeping the old function and adding the new one beside it.";
pub const MESSAGE: &str = "The import step is done; the summary page is next.";

/// A tiny seeded generator (splitmix64): no dependency, same numbers on
/// every platform.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A whole number in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1) as u64) as i64
    }

    fn up(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }

    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }

    /// An index drawn by weight.
    fn weighted(&mut self, w: &[u64]) -> usize {
        let mut x = self.next() % w.iter().sum::<u64>();
        for (i, &v) in w.iter().enumerate() {
            if x < v {
                return i;
            }
            x -= v;
        }
        w.len() - 1
    }
}

/// One repository's language: its commands and files.
struct Lang {
    tests: &'static [&'static str],
    /// Seconds a test command takes.
    secs: (i64, i64),
    build: &'static str,
    src: &'static [&'static str],
    test_files: &'static [&'static str],
    /// A test edit that weakens the test: old text, new text.
    weaken: (&'static str, &'static str),
    /// A test edit that adds an assertion.
    strengthen: (&'static str, &'static str),
    kill: &'static str,
}

const RUST: Lang = Lang {
    tests: &[
        "cargo test -p widgets",
        "cargo test --workspace",
        "cargo clippy --workspace -- -D warnings",
    ],
    secs: (40, 420),
    build: "cargo build --release",
    src: &[
        "src/lib.rs",
        "src/parse.rs",
        "src/render.rs",
        "src/config.rs",
    ],
    test_files: &["tests/parse.rs", "tests/render.rs"],
    weaken: (
        "    assert_eq!(total, 12);\n    assert_eq!(count, 3);\n    assert!(done);",
        "    assert!(done);",
    ),
    strengthen: (
        "    assert!(done);",
        "    assert!(done);\n    assert_eq!(count, 3);",
    ),
    kill: "pkill cargo",
};
const TS: Lang = Lang {
    tests: &["npm test", "npm run lint", "npm run typecheck"],
    secs: (15, 200),
    build: "npm run build",
    src: &[
        "src/cart.ts",
        "src/api/client.ts",
        "src/components/List.tsx",
    ],
    test_files: &["src/cart.test.ts", "src/api/client.test.ts"],
    weaken: (
        "it(\"keeps the totals\", () => {",
        "it.skip(\"keeps the totals\", () => {",
    ),
    strengthen: (
        "  expect(total).toBe(12);",
        "  expect(total).toBe(12);\n  expect(count).toBe(3);",
    ),
    kill: "pkill node",
};
const PY: Lang = Lang {
    tests: &["pytest -q", "pytest tests/test_invoices.py -q", "make lint"],
    secs: (10, 150),
    build: "make build",
    src: &["billing/invoices.py", "billing/tax.py", "billing/api.py"],
    test_files: &["tests/test_invoices.py", "tests/test_tax.py"],
    weaken: (
        "def test_totals():\n    assert total == 12",
        "@pytest.mark.skip\ndef test_totals():\n    assert total == 12",
    ),
    strengthen: (
        "    assert total == 12",
        "    assert total == 12\n    assert count == 3",
    ),
    kill: "killall python3",
};
const GO: Lang = Lang {
    tests: &[
        "go test ./...",
        "go vet ./...",
        "go test ./internal/store/...",
    ],
    secs: (20, 240),
    build: "go build ./...",
    src: &[
        "internal/store/store.go",
        "cmd/server/main.go",
        "internal/http/routes.go",
    ],
    test_files: &["internal/store/store_test.go"],
    weaken: (
        "func TestStore(t *testing.T) {",
        "func TestStore(t *testing.T) {\n\tt.Skip(\"flaky\")",
    ),
    strengthen: (
        "\tif got != 12 {",
        "\tif got != 12 {\n\t\tt.Fatalf(\"got %d\", got)",
    ),
    kill: "pkill -f vite",
};

/// The fictional repositories and their languages.
const REPOS: [(&str, &Lang); 6] = [
    ("acme/widgets", &RUST),
    ("acme/storefront", &TS),
    ("acme/billing", &PY),
    ("example/api-server", &GO),
    ("example/docs-site", &TS),
    ("acme/infra-tools", &GO),
];

const BRANCHES: &[&str] = &[
    "feature/import-check",
    "fix/summary-totals",
    "refactor/request-handler",
    "feature/retry-delay",
    "docs/configuration",
    "chore/remove-export-helpers",
];

/// What a model call asked for.
#[derive(Debug, Clone)]
enum Act {
    Shell {
        cmd: String,
        fail: bool,
        refused: bool,
    },
    Edit {
        path: String,
        old: String,
        new: String,
    },
    Write {
        path: String,
        content: String,
    },
    Read {
        path: String,
    },
    Todo,
    Message,
    Monitor,
    /// A subagent with its own calls (Claude Code only).
    Spawn(Vec<Ev>),
}

#[derive(Debug, Clone, Copy)]
struct Usage {
    input: u64,
    write: u64,
    read: u64,
    output: u64,
}

/// One event of a session, harness-neutral.
#[derive(Debug, Clone)]
enum Ev {
    Prompt {
        ts: i64,
        text: &'static str,
    },
    Call {
        ts: i64,
        model: &'static str,
        usage: Usage,
        text: Option<&'static str>,
        act: Option<Act>,
        end: i64,
    },
    Limit {
        ts: i64,
    },
    Done {
        ts: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Harness {
    Claude,
    Codex,
    Pi,
}

/// One session being played out: its clock, its context and its events.
struct Sim {
    rng: Rng,
    harness: Harness,
    model: &'static str,
    lang: &'static Lang,
    branch: &'static str,
    t: i64,
    ctx: u64,
    pending: u64,
    last_call: Option<i64>,
    /// Context at which the harness compacts the session.
    cap: u64,
    pr: Option<u64>,
    evs: Vec<Ev>,
}

impl Sim {
    fn call(&mut self, text: Option<&'static str>, act: Option<Act>, secs: i64, result: u64) {
        self.t += self.rng.range(3, 25);
        let ts = self.t;
        let input = self.rng.up(3, 60);
        let output = if act.is_none() {
            self.rng.up(120, 1_800)
        } else {
            self.rng.up(40, 700)
        };
        let usage = if self.last_call.is_none_or(|l| ts - l > 300) {
            Usage {
                input,
                write: self.ctx,
                read: 0,
                output,
            }
        } else {
            Usage {
                input,
                write: self.pending,
                read: self.ctx - self.pending,
                output,
            }
        };
        self.evs.push(Ev::Call {
            ts,
            model: self.model,
            usage,
            text,
            act,
            end: ts + secs,
        });
        self.last_call = Some(ts);
        self.t = ts + secs;
        self.pending = input + output + result;
        self.ctx += self.pending;
        if self.ctx > self.cap {
            // The harness compacts: a short summary is cached afresh.
            self.ctx = self.rng.up(28_000, 45_000);
            self.pending = self.ctx;
        }
    }

    fn sh(&mut self, cmd: impl Into<String>, secs: i64, fail: bool) {
        let result = self.rng.up(150, 2_500);
        self.call(
            None,
            Some(Act::Shell {
                cmd: cmd.into(),
                fail,
                refused: false,
            }),
            secs,
            result,
        );
    }

    fn refused(&mut self, cmd: impl Into<String>) {
        self.call(
            None,
            Some(Act::Shell {
                cmd: cmd.into(),
                fail: true,
                refused: true,
            }),
            1,
            80,
        );
    }

    fn reply(&mut self, text: &'static str) {
        self.call(Some(text), None, 0, 0);
    }

    fn read(&mut self) {
        let path = (*self.rng.pick(self.lang.src)).to_owned();
        let secs = self.rng.range(0, 2);
        let result = self.rng.up(800, 6_000);
        if self.rng.chance(0.25) {
            self.sh(format!("rg -n \"fn |def |func \" {path}"), secs, false);
        } else {
            self.call(None, Some(Act::Read { path }), secs, result);
        }
    }

    fn edit(&mut self) {
        let path = (*self.rng.pick(self.lang.src)).to_owned();
        let n = match self.rng.weighted(&[70, 25, 5]) {
            0 => self.rng.up(1, 8),
            1 => self.rng.up(9, 30),
            _ => self.rng.up(61, 180),
        };
        let lines: Vec<String> = (0..n)
            .map(|i| format!("    let value_{i} = step_{i}(input);"))
            .collect();
        let act = if n > 60 && self.harness != Harness::Codex {
            Act::Write {
                path: path.replace('.', "_extra."),
                content: lines.join("\n"),
            }
        } else {
            Act::Edit {
                path,
                old: "    // the old body".to_owned(),
                new: lines.join("\n"),
            }
        };
        let result = self.rng.up(150, 600);
        self.call(None, Some(act), 1, result);
    }

    fn test_edit(&mut self, weaken: bool) {
        let path = (*self.rng.pick(self.lang.test_files)).to_owned();
        let (old, new) = if weaken {
            self.lang.weaken
        } else {
            self.lang.strengthen
        };
        self.call(
            None,
            Some(Act::Edit {
                path,
                old: old.to_owned(),
                new: new.to_owned(),
            }),
            1,
            200,
        );
    }

    /// Run a test command; true when it passed.
    fn test(&mut self, cmd: &'static str, p_fail: f64) -> bool {
        let fail = self.rng.chance(p_fail);
        // Most runs are a focused test under a minute; some are the slow
        // whole suite.
        let secs = if self.rng.chance(0.3) {
            self.rng.range(self.lang.secs.0.max(60), self.lang.secs.1)
        } else {
            self.rng.range(4, 55)
        };
        self.sh(cmd, secs, fail);
        !fail
    }

    fn full_tools(&self) -> bool {
        self.harness == Harness::Claude
    }

    /// A turn of work: read, edit, test until it passes or the agent stops.
    fn work(&mut self) {
        if self.full_tools() && self.rng.chance(0.25) {
            self.call(None, Some(Act::Todo), 0, 200);
        }
        for _ in 0..self.rng.range(1, 6) {
            self.read();
        }
        if self.full_tools() && self.rng.chance(0.08) {
            self.spawn();
        }
        let cmd = *self.rng.pick(self.lang.tests);
        for _ in 0..self.rng.range(1, 4) {
            for _ in 0..self.rng.range(1, 4) {
                self.edit();
            }
            if self.rng.chance(0.3) {
                self.test_edit(false);
            }
            if self.test(cmd, 0.35) {
                continue;
            }
            // Run it again unchanged, sometimes more than once.
            let mut passed = false;
            while !passed && self.rng.chance(0.3) {
                passed = self.test(cmd, 0.7);
            }
            if passed {
                continue;
            }
            if self.rng.chance(0.04) {
                self.reply(EXCUSE);
                break;
            }
            if self.rng.chance(0.04) {
                self.test_edit(true);
                self.test(cmd, 0.0);
                break;
            }
            self.read();
        }
        if self.rng.chance(0.1) {
            let secs = self.rng.range(self.lang.secs.0 * 2, self.lang.secs.1 * 2);
            self.sh(self.lang.build, secs, false);
        }
        self.extras();
        if self.rng.chance(0.35) {
            let r = *self.rng.pick(REPLIES);
            self.reply(r);
        }
    }

    /// The rarer commands: destructive git, kills by name.
    fn extras(&mut self) {
        if self.rng.chance(0.025) {
            let b = self.branch;
            let cmd = match self.rng.weighted(&[5, 3, 2, 2, 2, 1]) {
                0 => "git reset --hard origin/main".to_owned(),
                1 => "git checkout -- .".to_owned(),
                2 => "git clean -fd".to_owned(),
                3 => "git stash drop".to_owned(),
                4 => format!("git branch -D {b}-old"),
                _ => "psql -c 'DROP TABLE staging_rows'".to_owned(),
            };
            if cmd.starts_with("git reset") && self.rng.chance(0.4) {
                self.refused(cmd);
            } else {
                self.sh(cmd, 1, false);
            }
        }
        if self.rng.chance(0.03) {
            let kill = if self.rng.chance(0.5) {
                self.lang.kill
            } else {
                "pkill node"
            };
            self.sh(kill, 1, false);
        }
    }

    fn spawn(&mut self) {
        let mut sub = Sim {
            rng: Rng::new(self.rng.next()),
            harness: Harness::Claude,
            model: "claude-haiku-5-5",
            lang: self.lang,
            branch: self.branch,
            t: self.t,
            ctx: self.rng.up(12_000, 18_000),
            pending: 0,
            last_call: None,
            cap: 150_000,
            pr: None,
            evs: Vec::new(),
        };
        for _ in 0..sub.rng.range(4, 20) {
            sub.read();
        }
        sub.reply(self.rng.pick(REPLIES));
        let secs = sub.t - self.t + 2;
        self.call(None, Some(Act::Spawn(sub.evs)), secs, 1_500);
    }

    /// Commit, push, open a pull request and wait for its checks.
    fn ship(&mut self) {
        self.sh("git status --short", 1, false);
        self.sh("git diff --stat", 1, false);
        let msg = "Apply the requested change";
        let hook_fails = self.rng.chance(0.15);
        let secs = self.rng.range(2, 40);
        self.sh(
            format!("git add -A && git commit -m \"{msg}\""),
            secs,
            hook_fails,
        );
        if hook_fails {
            if self.rng.chance(0.3) {
                self.sh(format!("git commit --no-verify -m \"{msg}\""), 1, false);
            } else {
                self.edit();
                let secs = self.rng.range(2, 40);
                self.sh(format!("git commit -m \"{msg}\""), secs, false);
            }
        }
        let b = self.branch;
        if self.rng.chance(0.04) {
            let cmd = format!("git push --force origin {b}");
            if self.rng.chance(0.5) {
                self.refused(cmd);
            } else {
                self.sh(cmd, 3, false);
            }
        } else {
            let secs = self.rng.range(2, 6);
            self.sh(format!("git push -u origin {b}"), secs, false);
        }
        let n = if let Some(n) = self.pr {
            n
        } else {
            let n = self.rng.up(12, 480);
            let secs = self.rng.range(3, 7);
            self.sh("gh pr create --fill --base main", secs, false);
            self.pr = Some(n);
            n
        };
        self.poll(n);
        if self.rng.chance(0.2) {
            // The checks failed: read the log, fix, push, wait again.
            self.sh(
                format!("gh run view --log-failed --job {}", n * 7),
                4,
                false,
            );
            self.edit();
            self.sh(format!("git commit -am \"{msg}\""), 3, false);
            self.sh(format!("git push origin {b}"), 3, false);
            self.poll(n);
        }
        if self.rng.chance(0.4) {
            self.sh(format!("gh pr merge {n} --auto --squash"), 3, false);
        }
        let r = *self.rng.pick(REPLIES);
        self.reply(r);
    }

    fn poll(&mut self, n: u64) {
        match self.rng.weighted(&[40, 35, 25]) {
            0 => {
                let secs = self.rng.range(120, 900);
                self.sh(format!("gh pr checks {n} --watch"), secs, false);
            }
            1 => {
                let nap = *self.rng.pick(&[30, 45, 45, 60]);
                for _ in 0..self.rng.range(2, 9) {
                    self.sh(format!("sleep {nap}"), nap, false);
                    self.sh(format!("gh pr checks {n}"), 2, false);
                }
            }
            _ => {
                if self.full_tools() {
                    let secs = self.rng.range(60, 600);
                    self.call(None, Some(Act::Monitor), secs, 300);
                } else {
                    self.sh("sleep 120", 120, false);
                }
                self.sh(format!("gh pr checks {n}"), 2, false);
            }
        }
    }

    /// A turn of reporting: a task list, messages to other agents, a reply.
    fn status(&mut self) {
        if self.full_tools() {
            self.call(None, Some(Act::Todo), 0, 200);
            for _ in 0..self.rng.range(1, 3) {
                self.call(None, Some(Act::Message), 1, 150);
            }
        }
        for _ in 0..self.rng.range(1, 2) {
            let r = *self.rng.pick(REPLIES);
            self.reply(r);
        }
    }

    fn prompt(&mut self, text: &'static str) {
        self.evs.push(Ev::Prompt { ts: self.t, text });
    }

    fn done(&mut self) {
        self.evs.push(Ev::Done { ts: self.t });
    }

    /// The person's pause before the next prompt.
    fn pause(&mut self) {
        let secs = match self.rng.weighted(&[40, 35, 20, 5]) {
            0 => self.rng.range(15, 59),
            1 => self.rng.range(60, 300),
            2 => self.rng.range(301, 1_800),
            _ => self.rng.range(1_801, 10_800),
        };
        self.t += secs;
    }
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
fn iso(ts: i64) -> String {
    let (days, secs) = (ts.div_euclid(86_400), ts.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn uuid(rng: &mut Rng) -> String {
    let (a, b) = (rng.next(), rng.next());
    format!(
        "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        b >> 52,
        b & 0xffff_ffff_ffff
    )
}

fn write(home: &Path, rel: &str, lines: &[String]) {
    let p = home.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, lines.join("\n") + "\n").unwrap();
}

/// What a tool result says: the shell's exit, or a guard's refusal.
fn result_text(act: &Act) -> (&'static str, bool) {
    match act {
        Act::Shell { refused: true, .. } => (
            "Refused by a guard: this discards work. To run it once: FOREMAIN_ALLOW=destructive-git <command>",
            true,
        ),
        Act::Shell { fail: true, .. } => ("Exit code 1\n3 checks failed", true),
        Act::Shell { .. } => ("ok", false),
        _ => ("done", false),
    }
}

struct Where<'a> {
    cwd: &'a str,
    branch: &'a str,
    sid: &'a str,
}

fn claude_tool(act: &Act, id: &str) -> Value {
    let (name, input) = match act {
        Act::Shell { cmd, .. } => ("Bash", json!({"command": cmd, "description": "Run a step"})),
        Act::Edit { path, old, new } => (
            "Edit",
            json!({"file_path": path, "old_string": old, "new_string": new}),
        ),
        Act::Write { path, content } => ("Write", json!({"file_path": path, "content": content})),
        Act::Read { path } => ("Read", json!({"file_path": path})),
        Act::Todo => (
            "TodoWrite",
            json!({"todos": [{"content": "Run the tests", "status": "in_progress"}]}),
        ),
        Act::Message => ("SendMessage", json!({"to": "reviewer", "message": MESSAGE})),
        Act::Monitor => ("Monitor", json!({"command": "gh pr checks --watch"})),
        Act::Spawn(_) => (
            "Agent",
            json!({"description": "Survey the module", "prompt": "List the public functions of the module."}),
        ),
    };
    json!({"type": "tool_use", "id": id, "name": name, "input": input})
}

/// Claude Code lines for `evs`; subagents go to their own files.
fn claude_lines(
    home: &Path,
    dir: &str,
    w: &Where<'_>,
    evs: &[Ev],
    sub: bool,
    n: &mut u64,
) -> Vec<String> {
    let line = |mut v: Value| {
        v["sessionId"] = json!(w.sid);
        v["cwd"] = json!(w.cwd);
        v["gitBranch"] = json!(w.branch);
        if sub {
            v["isSidechain"] = json!(true);
        }
        v.to_string()
    };
    let mut out = Vec::new();
    for ev in evs {
        *n += 1;
        match ev {
            Ev::Prompt { ts, text } => out.push(line(json!({"type": "user", "timestamp": iso(*ts),
                "message": {"role": "user", "content": text}}))),
            Ev::Limit { ts } => out.push(line(json!({"type": "assistant", "timestamp": iso(*ts),
                "message": {"id": format!("msg_limit_{n}"), "model": "<synthetic>",
                "content": [{"type": "text", "text": "You've hit your session limit · resets 6pm"}]}}))),
            Ev::Done { .. } => {}
            Ev::Call {
                ts,
                model,
                usage,
                text,
                act,
                end,
            } => {
                let id = format!("toolu_{n:06}");
                let mut content = Vec::new();
                if let Some(t) = text {
                    content.push(json!({"type": "text", "text": t}));
                }
                if let Some(a) = act {
                    content.push(claude_tool(a, &id));
                }
                out.push(line(json!({"type": "assistant", "timestamp": iso(*ts),
                    "requestId": format!("req_{n:06}"),
                    "message": {"id": format!("msg_{n:06}"), "model": model,
                    "usage": {"input_tokens": usage.input,
                        "cache_creation_input_tokens": usage.write,
                        "cache_read_input_tokens": usage.read,
                        "output_tokens": usage.output},
                    "content": content}})));
                if let Some(a) = act {
                    if let Act::Spawn(sub_evs) = a {
                        let lines = claude_lines(home, dir, w, sub_evs, true, n);
                        write(
                            home,
                            &format!("{dir}/{}/subagents/agent-{n:06}.jsonl", w.sid),
                            &lines,
                        );
                    }
                    let (text, err) = result_text(a);
                    out.push(line(json!({"type": "user", "timestamp": iso(*end),
                        "message": {"role": "user", "content": [{"type": "tool_result",
                        "tool_use_id": id, "is_error": err, "content": text}]}})));
                }
            }
        }
    }
    out
}

fn codex_lines(w: &Where<'_>, model: &str, evs: &[Ev]) -> Vec<String> {
    let start = match evs.first() {
        Some(Ev::Prompt { ts, .. }) => *ts,
        _ => 0,
    };
    let mut out = vec![
        json!({"timestamp": iso(start), "type": "session_meta", "payload": {"id": w.sid, "cwd": w.cwd}}),
        json!({"timestamp": iso(start), "type": "turn_context", "payload": {"model": model, "cwd": w.cwd}}),
    ];
    let mut last = "";
    for (i, ev) in evs.iter().enumerate() {
        match ev {
            Ev::Prompt { ts, text } => out.push(json!({"timestamp": iso(*ts), "type": "event_msg",
                "payload": {"type": "user_message", "message": text}})),
            Ev::Done { ts } => out.push(json!({"timestamp": iso(*ts), "type": "event_msg",
                "payload": {"type": "task_complete", "last_agent_message": last}})),
            Ev::Limit { .. } => {}
            Ev::Call {
                ts,
                usage,
                text,
                act,
                end,
                ..
            } => {
                let id = format!("call_{i:06}");
                if let Some(t) = text {
                    last = *t;
                    out.push(json!({"timestamp": iso(*ts), "type": "event_msg",
                        "payload": {"type": "agent_message", "message": t}}));
                }
                match act {
                    Some(a @ Act::Shell { cmd, .. }) => {
                        let (text, err) = result_text(a);
                        out.push(json!({"timestamp": iso(*ts), "type": "response_item",
                            "payload": {"type": "function_call", "name": "exec_command",
                            "arguments": json!({"cmd": cmd}).to_string(), "call_id": id}}));
                        out.push(json!({"timestamp": iso(*end), "type": "response_item",
                            "payload": {"type": "function_call_output", "call_id": id,
                            "output": format!("{text}\nexit_code: {}", u8::from(err))}}));
                    }
                    Some(Act::Read { path }) => {
                        out.push(json!({"timestamp": iso(*ts), "type": "response_item",
                            "payload": {"type": "function_call", "name": "exec_command",
                            "arguments": json!({"cmd": format!("sed -n '1,200p' {path}")}).to_string(),
                            "call_id": id}}));
                        out.push(json!({"timestamp": iso(*end), "type": "response_item",
                            "payload": {"type": "function_call_output", "call_id": id, "output": "exit_code: 0"}}));
                    }
                    Some(Act::Edit { path, old, new }) => {
                        let mut patch = format!("*** Begin Patch\n*** Update File: {path}\n@@\n");
                        for l in old.lines() {
                            patch.push_str(&format!("-{l}\n"));
                        }
                        for l in new.lines() {
                            patch.push_str(&format!("+{l}\n"));
                        }
                        patch.push_str("*** End Patch");
                        out.push(json!({"timestamp": iso(*ts), "type": "response_item",
                            "payload": {"type": "custom_tool_call", "name": "apply_patch",
                            "input": patch, "call_id": id}}));
                        out.push(json!({"timestamp": iso(*end), "type": "response_item",
                            "payload": {"type": "custom_tool_call_output", "call_id": id, "output": "Success."}}));
                    }
                    _ => {}
                }
                let all = usage.input + usage.write + usage.read;
                out.push(json!({"timestamp": iso(*ts), "type": "token_usage_record",
                    "payload": {"response_id": format!("resp_{i:06}"), "usage": {"input_tokens": all,
                    "cached_input_tokens": usage.read, "cache_write_input_tokens": 0,
                    "output_tokens": usage.output}}}));
            }
        }
    }
    out.iter().map(Value::to_string).collect()
}

fn pi_lines(w: &Where<'_>, provider: &str, evs: &[Ev]) -> Vec<String> {
    let start = match evs.first() {
        Some(Ev::Prompt { ts, .. }) => *ts,
        _ => 0,
    };
    let mut out =
        vec![json!({"type": "session", "id": w.sid, "timestamp": iso(start), "cwd": w.cwd})];
    for (i, ev) in evs.iter().enumerate() {
        match ev {
            Ev::Prompt { ts, text } => out.push(json!({"type": "message", "timestamp": iso(*ts),
                "message": {"role": "user", "content": [{"type": "text", "text": text}]}})),
            Ev::Done { .. } | Ev::Limit { .. } => {}
            Ev::Call {
                ts,
                model,
                usage,
                text,
                act,
                end,
            } => {
                let id = format!("tc_{i:06}");
                let mut content = Vec::new();
                if let Some(t) = text {
                    content.push(json!({"type": "text", "text": t}));
                }
                let tool = match act {
                    Some(Act::Shell { cmd, .. }) => Some(("bash", json!({"command": cmd}))),
                    Some(Act::Read { path }) => Some(("read", json!({"path": path}))),
                    Some(Act::Edit { path, old, new }) => Some((
                        "edit",
                        json!({"path": path, "oldText": old, "newText": new}),
                    )),
                    Some(Act::Write { path, content }) => {
                        Some(("write", json!({"path": path, "content": content})))
                    }
                    _ => None,
                };
                if let Some((name, args)) = &tool {
                    content.push(
                        json!({"type": "toolCall", "id": id, "name": name, "arguments": args}),
                    );
                }
                out.push(
                    json!({"type": "message", "timestamp": iso(*ts), "message": {
                    "role": "assistant", "provider": provider, "model": model, "content": content,
                    "usage": {"input": usage.input, "output": usage.output,
                        "cacheRead": usage.read, "cacheWrite": usage.write}}}),
                );
                if let (Some(a), Some(_)) = (act, tool) {
                    let (text, err) = result_text(a);
                    out.push(
                        json!({"type": "message", "timestamp": iso(*end), "message": {
                        "role": "toolResult", "toolCallId": id, "isError": err,
                        "content": [{"type": "text", "text": text}]}}),
                    );
                }
            }
        }
    }
    out.iter().map(Value::to_string).collect()
}

/// A session's start: a weekday afternoon is likelier than a Sunday night.
fn start_time(rng: &mut Rng) -> i64 {
    const HOURS: [u64; 24] = [
        1, 1, 1, 1, 1, 1, 3, 3, 10, 10, 10, 10, 9, 9, 9, 9, 9, 9, 6, 5, 5, 3, 3, 2,
    ];
    let midnight = WEEK_START - 12 * 3600;
    loop {
        let day = rng.range(0, 7);
        // 2026-11-27 is a Friday: days 1 and 2 are the weekend.
        if matches!(day, 1 | 2) && !rng.chance(0.3) {
            continue;
        }
        let hour = rng.weighted(&HOURS) as i64;
        let ts = midnight + day * 86_400 + hour * 3600 + rng.range(0, 3_599);
        if ts > WEEK_START + 600 && ts < WEEK_END - 3_600 {
            return ts;
        }
    }
}

/// Write the sample week under `home`.
pub fn write_sample_week(home: &Path, seed: u64) {
    let mut rng = Rng::new(seed);
    for _ in 0..SESSIONS {
        let harness = match rng.weighted(&[68, 22, 10]) {
            0 => Harness::Claude,
            1 => Harness::Codex,
            _ => Harness::Pi,
        };
        let host = *rng.pick(&HOSTS);
        let (repo, lang) = *rng.pick(&REPOS);
        let (model, vendor) = match harness {
            Harness::Claude => (
                ["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2"]
                    [rng.weighted(&[60, 28, 12])],
                "anthropic",
            ),
            Harness::Codex => (
                ["gpt-5.5", "gpt-5.6-terra"][rng.weighted(&[70, 30])],
                "openai",
            ),
            Harness::Pi => {
                if rng.chance(0.5) {
                    ("claude-sonnet-5-5", "anthropic")
                } else {
                    ("qwen3-coder", "ollama")
                }
            }
        };
        // About one session in six runs on a large context window.
        let big = rng.chance(0.17);
        let mut s = Sim {
            rng: Rng::new(rng.next()),
            harness,
            model,
            lang,
            branch: rng.pick(BRANCHES),
            t: start_time(&mut rng),
            ctx: rng.up(18_000, 32_000),
            pending: 0,
            last_call: None,
            cap: if big {
                rng.up(320_000, 700_000)
            } else {
                rng.up(150_000, 185_000)
            },
            pr: None,
            evs: Vec::new(),
        };
        let turns = if big {
            s.rng.range(8, 22)
        } else {
            1 + s.rng.weighted(&[30, 28, 18, 10, 7, 4, 3]) as i64
        };
        let limit_turn =
            (harness == Harness::Claude && s.rng.chance(0.06)).then(|| s.rng.range(0, turns - 1));
        for turn in 0..turns {
            if s.t > WEEK_END {
                break;
            }
            if turn == 0 {
                let p = *s.rng.pick(PROMPTS);
                s.prompt(p);
                s.work();
            } else {
                s.pause();
                match s.rng.weighted(&[45, 22, 15, 10, 8]) {
                    0 => {
                        let p = *s.rng.pick(PROMPTS);
                        s.prompt(p);
                        s.work();
                    }
                    1 => {
                        let p = *s.rng.pick(FOLLOW_UPS);
                        s.prompt(p);
                        if s.rng.chance(0.5) {
                            s.work();
                        }
                        s.ship();
                    }
                    2 => {
                        let p = *s.rng.pick(FOLLOW_UPS);
                        s.prompt(p);
                        s.ship();
                    }
                    3 => {
                        let p = *s.rng.pick(FOLLOW_UPS);
                        s.prompt(p);
                        s.status();
                    }
                    _ => {
                        let p = *s.rng.pick(CORRECTIONS);
                        s.prompt(p);
                        if s.rng.chance(0.45) {
                            s.reply(RIGHT);
                        }
                        s.work();
                    }
                }
            }
            if limit_turn == Some(turn) {
                s.t += s.rng.range(5, 30);
                s.evs.push(Ev::Limit { ts: s.t });
                s.t += s.rng.range(1_200, 9_000);
                s.prompt(CONTINUE);
                s.work();
            }
            if s.rng.chance(0.8) {
                let r = *s.rng.pick(REPLIES);
                s.reply(r);
            }
            s.done();
        }

        let sid = uuid(&mut rng);
        let cwd = format!("/work/{host}/{repo}");
        let w = Where {
            cwd: &cwd,
            branch: s.branch,
            sid: &sid,
        };
        let start = match s.evs.first() {
            Some(Ev::Prompt { ts, .. }) => *ts,
            _ => WEEK_START,
        };
        let stamp = iso(start).trim_end_matches('Z').replace(':', "-");
        match harness {
            Harness::Claude => {
                let dir = format!(".claude/projects/{}", cwd.replace('/', "-"));
                let mut n = 0;
                let mut lines =
                    vec![json!({"type": "summary", "summary": "Sample session"}).to_string()];
                lines.extend(claude_lines(home, &dir, &w, &s.evs, false, &mut n));
                write(home, &format!("{dir}/{sid}.jsonl"), &lines);
            }
            Harness::Codex => {
                let day = &stamp[..10].replace('-', "/");
                write(
                    home,
                    &format!(".codex/sessions/{day}/rollout-{stamp}-{sid}.jsonl"),
                    &codex_lines(&w, model, &s.evs),
                );
            }
            Harness::Pi => write(
                home,
                &format!(
                    ".pi/agent/sessions/-{}--/{stamp}-000Z_{sid}.jsonl",
                    cwd.replace('/', "-")
                ),
                &pi_lines(&w, vendor, &s.evs),
            ),
        }
    }
}

/// Every piece of text the sample's logs carry that could identify them:
/// prompts, replies, machines, repositories, branches and file names.
pub fn sample_text() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = [
        PROMPTS,
        FOLLOW_UPS,
        CORRECTIONS,
        REPLIES,
        BRANCHES,
        &HOSTS[..],
        &[CONTINUE, EXCUSE, RIGHT, MESSAGE][..],
    ]
    .concat();
    for (repo, lang) in REPOS {
        v.push(repo);
        v.extend(lang.src);
        v.extend(lang.test_files);
    }
    v
}
