//! Operator type (design 35.5) and the closing line (35.6): fixed rules over
//! measured ratios and fixed templates. No model call.

use super::rules::{KEYS, Measured};

/// One operator type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Persona {
    /// Its name.
    pub name: &'static str,
    /// Its one line.
    pub line: &'static str,
}

/// Every type, in rule order.
pub const PERSONAS: [Persona; 9] = [
    Persona {
        name: "THE QUIET FOREMAN",
        line: "Your agents work, you answer, nothing burns. This is the screenshot other people frame.",
    },
    Persona {
        name: "THE DEMOLITION ENTHUSIAST",
        line: "Your agents reach for --force the way other people reach for coffee.",
    },
    Persona {
        name: "THE ABSENTEE LANDLORD",
        line: "Lots of tenants, all knocking, nobody home.",
    },
    Persona {
        name: "THE PEN PAL",
        line: "Your agents write back in seconds. You write back by the next tide.",
    },
    Persona {
        name: "THE KETTLE WATCHER",
        line: "Your agents stare at CI like it owes them money.",
    },
    Persona {
        name: "THE SLOT MACHINE",
        line: "Same lever, same command, one more pull.",
    },
    Persona {
        name: "THE ONE LONG CONVERSATION",
        line: "Every session is the same session, and it remembers everything.",
    },
    Persona {
        name: "THE NIGHT SHIFT",
        line: "The agents keep the lights on. Somebody should tell the landlord.",
    },
    Persona {
        name: "THE FOREMAN IN TRAINING",
        line: "Some waste, no single villain. The receipt has a line for each.",
    },
];

fn secs(m: &Measured, k: &str) -> f64 {
    m.get(k).secs as f64
}

/// Agent waste: time agents spent on reruns, CI and limits.
pub fn agent_waste(m: &Measured) -> f64 {
    ["rerun-failed", "rerun-slow", "ci-babysit", "limit-wait"]
        .iter()
        .map(|k| secs(m, k))
        .sum()
}

/// Total wasted dollars.
pub fn waste_money(m: &Measured) -> f64 {
    m.tallies.iter().map(|t| t.money).sum()
}

/// Pick the operator type: the first rule that matches.
pub fn pick(m: &Measured) -> Persona {
    let agent = agent_waste(m);
    let idle = secs(m, "idle-on-you");
    let all = agent + idle;
    let money = waste_money(m);
    let quiet_time = agent <= 0.05 * m.active_secs as f64;
    let quiet_money = money < 0.05 * m.spend || m.spend == 0.0;
    let rule = if quiet_time
        && quiet_money
        && idle <= 0.05 * m.active_secs as f64
        && m.get("destructive").count == 0
    {
        0
    } else if m.get("destructive").count >= 10 {
        1
    } else if m.peak_sessions >= 6 && idle > 0.5 * all {
        2
    } else if idle > 0.5 * all {
        3
    } else if agent > 0.0
        && secs(m, "ci-babysit") >= secs(m, "rerun-failed") + secs(m, "rerun-slow")
        && secs(m, "ci-babysit") >= secs(m, "limit-wait")
    {
        4
    } else if agent > 0.0
        && secs(m, "rerun-failed") + secs(m, "rerun-slow") >= secs(m, "limit-wait")
    {
        5
    } else if money > 0.0
        && m.get("context-over-200k").money + m.get("cache-expired").money > 0.5 * money
    {
        6
    } else if m.night_share > 0.3 {
        7
    } else {
        8
    };
    PERSONAS[rule]
}

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// Templates per category; `{day}`, `{n}`, `{runs}`, `{time}`, `{money}`,
/// `{program}` are filled from the receipt.
pub const TEMPLATES: [(&str, [&str; 3]); 8] = [
    (
        "rerun-failed",
        [
            "The same failing {program} ran {runs} times in a row, unchanged, still failing.",
            "{n} re-runs of commands nobody had touched since they failed.",
            "Your agents asked one broken command the same question {runs} times.",
        ],
    ),
    (
        "rerun-slow",
        [
            "One slow {program} ran {runs} times hoping for a different ending.",
            "{time} spent re-running slow commands to learn one more fact.",
            "Your agents' favourite command this week was the one they had just run.",
        ],
    ),
    (
        "ci-babysit",
        [
            "Your agents spent {day} watching CI like it owed them money.",
            "{time} of agents refreshing CI. The checks finished at the same speed.",
            "CI got {n} visits this week. It did not get any faster.",
        ],
    ),
    (
        "limit-wait",
        [
            "Your agents spent {time} staring at a usage limit.",
            "{day} was mostly a usage limit.",
            "{n} stops at a usage limit, each one waiting for a reset.",
        ],
    ),
    (
        "idle-on-you",
        [
            "Your agents spent {day} waiting for you to look up.",
            "{time} of agents sitting on a finished answer, waiting.",
            "Answer ready, person away: {n} times this week.",
        ],
    ),
    (
        "cache-expired",
        [
            "{n} coffee breaks, each one paid for by re-reading the whole context.",
            "Every pause over five minutes bought a full re-read: {money} this week.",
            "The cache expired {n} times while the agents waited for a reply.",
        ],
    ),
    (
        "context-over-200k",
        [
            "{n} model calls carried more than 200k tokens of memory into every turn.",
            "{money} spent re-reading context past the 200k line.",
            "Some sessions never let go of anything: {money} of memory past 200k.",
        ],
    ),
    (
        "destructive",
        [
            "{n} destructive commands tried this week. The guards would have said no to each.",
            "{n} attempts at the kind of git command that ends weekends.",
            "Force pushes and hard resets: {n} tries, zero needed.",
        ],
    ),
];

/// The line when nothing was wasted.
pub const QUIET_LINE: &str = "A quiet week. The receipt has nothing to roast.";

/// `3h 05m`, `45m`, `2d 04h`.
pub fn duration(secs: i64) -> String {
    let m = secs / 60;
    let (d, h, mm) = (m / 1440, (m / 60) % 24, m % 60);
    if d >= 3 {
        format!("{d}d {h:02}h")
    } else if m >= 60 {
        format!("{}h {mm:02}m", m / 60)
    } else {
        format!("{mm}m")
    }
}

/// `$1,234` (whole dollars from $10), `$4.20` below.
pub fn money(x: f64) -> String {
    if x < 10.0 {
        return format!("${x:.2}");
    }
    let n = x.round() as u64;
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("${out}")
}

/// `1,234`.
pub fn count(n: u64) -> String {
    money(n as f64)
        .trim_start_matches('$')
        .trim_end_matches(".00")
        .to_owned()
}

fn fnv(parts: &[i64]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The closing line: the category with the most time (else the most money),
/// one of its templates chosen by a hash of the receipt's numbers.
pub fn closing(m: &Measured) -> String {
    let lead = (0..KEYS.len())
        .filter(|&i| m.tallies[i].count > 0 && KEYS[i] != "destructive")
        .max_by(|&a, &b| {
            let (ta, tb) = (&m.tallies[a], &m.tallies[b]);
            ta.secs
                .cmp(&tb.secs)
                .then(ta.money.total_cmp(&tb.money))
                .then(b.cmp(&a))
        })
        .or_else(|| (m.get("destructive").count > 0).then_some(KEYS.len() - 1));
    let Some(i) = lead else {
        return QUIET_LINE.to_owned();
    };
    let t = &m.tallies[i];
    let numbers: Vec<i64> = m
        .tallies
        .iter()
        .flat_map(|t| [t.count as i64, t.secs, t.money as i64])
        .collect();
    let mut choices: Vec<&str> = TEMPLATES[i].1.to_vec();
    // A template needing a number the receipt lacks is not a choice.
    choices.retain(|c| {
        !(c.contains("{program}") && (t.program.is_empty() || t.program == "other"))
            && !(c.contains("{runs}") && t.max_runs < 3)
            && !(c.contains("{money}") && t.money < 1.0)
            && !(c.contains("{time}") && t.secs < 60)
    });
    if choices.is_empty() {
        choices = vec![TEMPLATES[i].1[2]];
    }
    let pick = choices[(fnv(&numbers) % choices.len() as u64) as usize];
    fill(pick, m, i)
}

fn worst_day(m: &Measured, i: usize) -> &'static str {
    let t = &m.tallies[i];
    let by_secs = (0..7)
        .max_by_key(|&d| (t.day_secs[d], std::cmp::Reverse(d)))
        .unwrap_or(0);
    let d = if t.day_secs[by_secs] > 0 {
        by_secs
    } else {
        (0..7)
            .max_by(|&a, &b| t.day_money[a].total_cmp(&t.day_money[b]).then(b.cmp(&a)))
            .unwrap_or(0)
    };
    DAYS[d]
}

/// Fill one template for category `i`.
pub fn fill(template: &str, m: &Measured, i: usize) -> String {
    let t = &m.tallies[i];
    template
        .replace("{day}", worst_day(m, i))
        .replace("{n}", &count(t.count))
        .replace("{runs}", &count(t.max_runs))
        .replace("{time}", &duration(t.secs))
        .replace("{money}", &money(t.money))
        .replace(
            "{program}",
            if t.program.is_empty() {
                "command"
            } else {
                t.program
            },
        )
}

#[cfg(test)]
mod tests {
    use super::super::rules::{KEYS, Tally};
    use super::*;
    use foremain_core::lab::chopsbuster::{Draft, validate};

    fn measured(f: impl Fn(&mut Measured)) -> Measured {
        let mut m = Measured {
            tallies: vec![Tally::default(); KEYS.len()],
            active_secs: 100_000,
            spend: 1000.0,
            ..Measured::default()
        };
        f(&mut m);
        m
    }

    fn set(m: &mut Measured, k: &str, secs: i64, money: f64, count: u64) {
        let i = KEYS.iter().position(|x| *x == k).unwrap();
        m.tallies[i].secs = secs;
        m.tallies[i].money = money;
        m.tallies[i].count = count;
    }

    #[test]
    fn every_type_is_reachable_by_its_rule() {
        let cases: Vec<(Measured, &str)> = vec![
            (measured(|_| {}), "THE QUIET FOREMAN"),
            (
                measured(|m| set(m, "destructive", 0, 0.0, 12)),
                "THE DEMOLITION ENTHUSIAST",
            ),
            (
                measured(|m| {
                    set(m, "idle-on-you", 50_000, 0.0, 30);
                    m.peak_sessions = 8;
                }),
                "THE ABSENTEE LANDLORD",
            ),
            (
                measured(|m| set(m, "idle-on-you", 50_000, 0.0, 30)),
                "THE PEN PAL",
            ),
            (
                measured(|m| set(m, "ci-babysit", 20_000, 5.0, 300)),
                "THE KETTLE WATCHER",
            ),
            (
                measured(|m| set(m, "rerun-slow", 20_000, 5.0, 30)),
                "THE SLOT MACHINE",
            ),
            (
                measured(|m| set(m, "context-over-200k", 0, 400.0, 3000)),
                "THE ONE LONG CONVERSATION",
            ),
            (
                measured(|m| {
                    set(m, "limit-wait", 20_000, 0.0, 2);
                    m.night_share = 0.5;
                }),
                "THE NIGHT SHIFT",
            ),
            (
                measured(|m| set(m, "limit-wait", 20_000, 0.0, 2)),
                "THE FOREMAN IN TRAINING",
            ),
        ];
        for (m, want) in cases {
            assert_eq!(pick(&m).name, want);
        }
    }

    fn passes(text: &str) {
        let d = Draft {
            remark: Some(text.to_owned()),
            target: Some("receipt".into()),
            kind: Some("irony".into()),
        };
        assert!(
            validate(&d, &["receipt"], &[]).is_ok(),
            "{text}: {:?}",
            validate(&d, &["receipt"], &[])
        );
    }

    #[test]
    fn every_line_passes_the_chopsbusters_checks() {
        for p in PERSONAS {
            passes(p.line);
        }
        passes(QUIET_LINE);
        for (i, (k, templates)) in TEMPLATES.iter().enumerate() {
            assert_eq!(*k, KEYS[i]);
            for t in templates {
                for scale in [1u64, 1_000_000_000] {
                    let m = measured(|m| {
                        m.tallies[i] = Tally {
                            count: scale,
                            secs: (scale as i64).min(10_000_000_000),
                            money: scale as f64,
                            max_runs: scale,
                            program: "terraform",
                            ..Tally::default()
                        };
                    });
                    let line = fill(t, &m, i);
                    assert!(!line.contains('{'), "{line}");
                    passes(&line);
                }
            }
        }
    }

    #[test]
    fn closing_is_stable_and_follows_the_largest_category() {
        let m = measured(|m| {
            set(m, "ci-babysit", 20_000, 5.0, 300);
            set(m, "rerun-slow", 100, 1.0, 3);
        });
        let a = closing(&m);
        assert_eq!(a, closing(&m));
        assert!(TEMPLATES[2].1.iter().any(|t| fill(t, &m, 2) == a), "{a}");
        assert_eq!(closing(&measured(|_| {})), QUIET_LINE);
    }

    #[test]
    fn number_formats() {
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(duration(45 * 60), "45m");
        assert_eq!(duration(4 * 86400 + 3600), "4d 01h");
        assert_eq!(money(1234.4), "$1,234");
        assert_eq!(money(4.2), "$4.20");
        assert_eq!(count(25393), "25,393");
        assert_eq!(count(7), "7");
    }
}
