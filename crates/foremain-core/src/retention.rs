//! Retention: which lines and files of foremAIn's stores are older than a
//! period (design 39.10). Pure: the command reads and writes the files.
//!
//! A line's time is read from its own text: a JSON object's `ts`, `at` or
//! `time` (RFC 3339, or Unix seconds or milliseconds), or `ts_ns`
//! (nanoseconds); otherwise an RFC 3339 time at the start of the line. A
//! line with no time is kept and counted. A monthly archive
//! (`<name>.jsonl-YYYY-MM`, `ledger-YYYY-MM.jsonl`) wholly before the
//! cutoff is removed whole.

use crate::bus::time::parse_ts;

/// Unix seconds of `line`'s time, when it carries one.
pub fn line_time(line: &str) -> Option<i64> {
    let t = line.trim_start();
    if t.starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(t).ok()?;
        if let Some(ns) = v.get("ts_ns").and_then(serde_json::Value::as_u64) {
            return i64::try_from(ns / 1_000_000_000).ok();
        }
        for k in ["ts", "at", "time"] {
            match v.get(k) {
                Some(serde_json::Value::String(s)) => return parse_ts(s),
                Some(serde_json::Value::Number(n)) => {
                    let n = n.as_i64()?;
                    // Milliseconds once past the year 33658 in seconds.
                    return Some(if n > 1_000_000_000_000 { n / 1000 } else { n });
                }
                _ => {}
            }
        }
        return None;
    }
    parse_ts(t.split_whitespace().next()?)
}

/// What [`keep`] did to one file's text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    /// The text to write back: every line at or after the cutoff, and
    /// every line with no time.
    pub text: String,
    /// Lines removed.
    pub removed: usize,
    /// Lines kept because they carry no time.
    pub untimed: usize,
}

/// The lines of `text` to keep at `cutoff` (Unix seconds).
pub fn keep(text: &str, cutoff: i64) -> Kept {
    let mut k = Kept::default();
    for line in text.lines() {
        match line_time(line) {
            Some(t) if t < cutoff => k.removed += 1,
            Some(_) => {
                k.text.push_str(line);
                k.text.push('\n');
            }
            None => {
                if !line.trim().is_empty() {
                    k.untimed += 1;
                }
                k.text.push_str(line);
                k.text.push('\n');
            }
        }
    }
    k
}

/// The year and month a monthly archive's name carries.
pub fn archive_month(name: &str) -> Option<(i64, u32)> {
    let ym = if let Some(i) = name.rfind(".jsonl-") {
        &name[i + 7..]
    } else {
        name.strip_prefix("ledger-")?.strip_suffix(".jsonl")?
    };
    let (y, m) = ym.split_once('-')?;
    if y.len() != 4 || m.len() != 2 {
        return None;
    }
    let (y, m) = (y.parse().ok()?, m.parse().ok()?);
    (1..=12).contains(&m).then_some((y, m))
}

/// Whether a month ends before `cutoff`: every line in it is older.
pub fn month_before(year: i64, month: u32, cutoff: i64) -> bool {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    parse_ts(&format!("{ny:04}-{nm:02}-01T00:00:00Z")).is_some_and(|next| next <= cutoff)
}

/// Where the retention period in force comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `--days` on the command line.
    Flag,
    /// `retention.days` in the person's user config.
    User,
    /// `retention.days` in the team directory this machine applied.
    Team,
}

impl Source {
    /// How the period's source is named in output and the audit line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "--days",
            Self::User => "user config",
            Self::Team => "team directory",
        }
    }
}

/// `retention.days` from the text of the user config
/// (`${XDG_CONFIG_HOME}/foremain/config.yaml`): `Ok(None)` when unset.
pub fn user_days(config_yaml: &str) -> Result<Option<u32>, String> {
    user_days_in(&crate::user_config::UserConfig::parse(config_yaml)?)
}

/// `retention.days` from the user config: `Ok(None)` when unset.
pub fn user_days_in(config: &crate::user_config::UserConfig) -> Result<Option<u32>, String> {
    match config.section("retention").and_then(|r| r.get("days")) {
        None => Ok(None),
        Some(d) => d
            .as_u64()
            .and_then(|d| u32::try_from(d).ok())
            .filter(|d| *d > 0)
            .map(Some)
            .ok_or_else(|| "retention.days must be a whole number of days, 1 or more".into()),
    }
}

/// `retention.days` from the text of an applied team directory; `None`
/// when unset or when the text is not a directory.
pub fn team_days(directory_json: &str) -> Option<u32> {
    serde_json::from_str::<crate::team::TeamDirectory>(directory_json)
        .ok()?
        .retention
        .map(|r| r.days)
        .filter(|d| *d > 0)
}

/// The period in force when the person and the team may each set one: the
/// shorter, since a team's period is the longest any member keeps, and a
/// person may keep less.
pub fn in_force(user: Option<u32>, team: Option<u32>) -> Option<(u32, Source)> {
    match (user, team) {
        (Some(u), Some(t)) if t <= u => Some((t, Source::Team)),
        (Some(u), _) => Some((u, Source::User)),
        (None, Some(t)) => Some((t, Source::Team)),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_store_s_time_shape_is_read() {
        let day = parse_ts("2026-12-01T00:00:00Z").unwrap();
        assert_eq!(
            line_time(r#"{"ts":"2026-12-01T00:00:00Z","msg":"x"}"#),
            Some(day)
        );
        assert_eq!(line_time(r#"{"at":"2026-12-01T00:00:00Z"}"#), Some(day));
        assert_eq!(line_time(&format!(r#"{{"at":{day}}}"#)), Some(day));
        assert_eq!(line_time(&format!(r#"{{"at":{}}}"#, day * 1000)), Some(day));
        assert_eq!(
            line_time(&format!(
                r#"{{"ts_ns":{}}}"#,
                u64::try_from(day).unwrap() * 1_000_000_000
            )),
            Some(day)
        );
        assert_eq!(
            line_time("2026-12-01T00:00:00Z codex tool.before guard: x"),
            Some(day)
        );
        assert_eq!(line_time("no time here"), None);
    }

    #[test]
    fn keep_drops_old_lines_and_keeps_untimed_ones() {
        let cutoff = parse_ts("2026-11-01T00:00:00Z").unwrap();
        let k = keep(
            "{\"ts\":\"2026-10-01T00:00:00Z\"}\n{\"ts\":\"2026-11-02T00:00:00Z\"}\nplain\n",
            cutoff,
        );
        assert_eq!(k.removed, 1);
        assert_eq!(k.untimed, 1);
        assert_eq!(k.text, "{\"ts\":\"2026-11-02T00:00:00Z\"}\nplain\n");
    }

    #[test]
    fn the_shorter_of_the_person_s_and_the_team_s_period_is_in_force() {
        assert_eq!(in_force(None, None), None);
        assert_eq!(in_force(Some(30), None), Some((30, Source::User)));
        assert_eq!(in_force(None, Some(30)), Some((30, Source::Team)));
        assert_eq!(in_force(Some(90), Some(30)), Some((30, Source::Team)));
        assert_eq!(in_force(Some(10), Some(30)), Some((10, Source::User)));
        assert_eq!(user_days("retention:\n  days: 7\n"), Ok(Some(7)));
        assert_eq!(user_days("sessions: {}\n"), Ok(None));
        assert!(user_days("retention:\n  days: 0\n").is_err());
        let d = r#"{"schema_version":1,"team":"acme","admins":[],"people":[],"machines":[],"spaces":[],"retention":{"days":14}}"#;
        assert_eq!(team_days(d), Some(14));
        assert_eq!(team_days("{}"), None);
    }

    #[test]
    fn archives_name_their_month() {
        assert_eq!(archive_month("internal.jsonl-2026-09"), Some((2026, 9)));
        assert_eq!(archive_month("ledger-2026-10.jsonl"), Some((2026, 10)));
        assert_eq!(archive_month("internal.jsonl"), None);
        let cutoff = parse_ts("2026-11-01T00:00:00Z").unwrap();
        assert!(month_before(2026, 10, cutoff));
        assert!(!month_before(2026, 11, cutoff));
    }
}
