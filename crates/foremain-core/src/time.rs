//! Timestamps as track records carry them.
//!
//! Records written by today's `work` tool hold Go `time.Time` values: parsed
//! from any YAML timestamp form and written back as RFC 3339 with nanosecond
//! precision, trailing zeros dropped, the zone offset kept (`Z` when it is
//! zero). This module parses and formats exactly those forms, so a record
//! foremAIn rewrites is byte-identical to the one `work` would have written.
//!
//! No clock is read here: the current time comes in as an argument.

use std::fmt;

/// Seconds from 0001-01-01T00:00:00Z (Go's zero time) to the Unix epoch.
const GO_ZERO_UNIX: i64 = -62_135_596_800;

/// A point in time with the zone offset it was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timestamp {
    /// Seconds since 1970-01-01T00:00:00Z.
    pub unix: i64,
    /// Nanoseconds within the second, `0..1_000_000_000`.
    pub nanos: u32,
    /// Offset from UTC in seconds, as written.
    pub offset: i32,
}

impl Default for Timestamp {
    /// Go's zero time, which is what a record without the field holds.
    fn default() -> Self {
        Self::ZERO
    }
}

impl Timestamp {
    /// Go's zero time, `0001-01-01T00:00:00Z`: what `work` writes for a
    /// required time field that a record does not have.
    pub const ZERO: Timestamp = Timestamp {
        unix: GO_ZERO_UNIX,
        nanos: 0,
        offset: 0,
    };

    /// A UTC timestamp at whole seconds, as `work` takes the current time.
    pub fn from_unix(unix: i64) -> Self {
        Self {
            unix,
            nanos: 0,
            offset: 0,
        }
    }

    /// True for Go's zero time.
    pub fn is_zero(&self) -> bool {
        self.unix == GO_ZERO_UNIX && self.nanos == 0
    }

    /// Parse one of the timestamp forms YAML readers of these records accept:
    /// `YYYY-M-DTh:m:s[.frac](Z|±hh:mm)` (also with a lower-case `t`),
    /// `YYYY-M-D h:m:s[.frac]` (UTC), and `YYYY-M-D` (UTC midnight).
    /// Month, day, hour, minute and second may have one or two digits; the
    /// year has exactly four.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        let mut p = Cursor { b, i: 0 };
        let year = p.fixed(4)?;
        p.lit(b'-')?;
        let month = p.short()?;
        p.lit(b'-')?;
        let day = p.short()?;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        if p.done() {
            return Some(Self::from_civil(year, month, day, 0, 0, 0, 0, 0));
        }
        let zoned = match p.next()? {
            b'T' | b't' => true,
            b' ' => false,
            _ => return None,
        };
        let hour = p.short()?;
        p.lit(b':')?;
        let minute = p.short()?;
        p.lit(b':')?;
        let second = p.short()?;
        if hour >= 24 || minute >= 60 || second >= 60 {
            return None;
        }
        let nanos = p.fraction();
        let offset = if zoned { p.zone()? } else { 0 };
        if !p.done() {
            return None;
        }
        Some(Self::from_civil(
            year, month, day, hour, minute, second, nanos, offset,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn from_civil(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        nanos: u32,
        offset: i32,
    ) -> Self {
        let local = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
        Self {
            unix: local - i64::from(offset),
            nanos,
            offset,
        }
    }

    /// Seconds since the Unix epoch as a float-free comparison key.
    pub fn sort_key(&self) -> (i64, u32) {
        (self.unix, self.nanos)
    }

    /// The same instant written in UTC at whole seconds, as Go's
    /// `time.RFC3339` prints it in `work list` (`2026-05-01T10:00:00Z`, or
    /// with the record's own offset).
    pub fn rfc3339_seconds(&self) -> String {
        let mut t = *self;
        t.nanos = 0;
        t.to_string()
    }
}

impl fmt::Display for Timestamp {
    /// Go's `time.RFC3339Nano`: `2006-01-02T15:04:05.999999999Z07:00`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let local = self.unix + i64::from(self.offset);
        let days = local.div_euclid(86_400);
        let secs = local.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        )?;
        if self.nanos != 0 {
            let frac = format!("{:09}", self.nanos);
            write!(f, ".{}", frac.trim_end_matches('0'))?;
        }
        if self.offset == 0 {
            f.write_str("Z")
        } else {
            let sign = if self.offset < 0 { '-' } else { '+' };
            let off = self.offset.unsigned_abs();
            write!(f, "{sign}{:02}:{:02}", off / 3600, off / 60 % 60)
        }
    }
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn done(&self) -> bool {
        self.i == self.b.len()
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }
    fn lit(&mut self, c: u8) -> Option<()> {
        (self.next()? == c).then_some(())
    }
    fn digit(&mut self) -> Option<i64> {
        match self.peek() {
            Some(c @ b'0'..=b'9') => {
                self.i += 1;
                Some(i64::from(c - b'0'))
            }
            _ => None,
        }
    }
    fn fixed(&mut self, n: usize) -> Option<i64> {
        let mut v = 0;
        for _ in 0..n {
            v = v * 10 + self.digit()?;
        }
        Some(v)
    }
    /// One or two digits.
    fn short(&mut self) -> Option<i64> {
        let first = self.digit()?;
        Some(match self.digit() {
            Some(second) => first * 10 + second,
            None => first,
        })
    }
    /// An optional `.digits` or `,digits` fraction; digits past the ninth
    /// are read and dropped.
    fn fraction(&mut self) -> u32 {
        let starts = matches!(self.peek(), Some(b'.' | b','))
            && matches!(self.b.get(self.i + 1), Some(b'0'..=b'9'));
        if !starts {
            return 0;
        }
        self.i += 1;
        let mut nanos: u32 = 0;
        let mut n = 0;
        while let Some(c @ b'0'..=b'9') = self.peek() {
            if n < 9 {
                nanos = nanos * 10 + u32::from(c - b'0');
                n += 1;
            }
            self.i += 1;
        }
        while n < 9 {
            nanos *= 10;
            n += 1;
        }
        nanos
    }
    /// `Z`, or `±hh:mm`.
    fn zone(&mut self) -> Option<i32> {
        match self.next()? {
            b'Z' => Some(0),
            sign @ (b'+' | b'-') => {
                let h = self.fixed(2)?;
                self.lit(b':')?;
                let m = self.fixed(2)?;
                if h > 24 || m > 60 {
                    return None;
                }
                let o = i32::try_from(h * 3600 + m * 60).ok()?;
                Some(if sign == b'-' { -o } else { o })
            }
            _ => None,
        }
    }
}

/// Seconds since the Unix epoch written as RFC 3339 UTC at whole seconds
/// (`2026-01-02T03:04:05Z`): the form session records, bus events and
/// audit lines carry, which readers compare as strings.
pub fn utc_seconds(unix: i64) -> String {
    let (y, m, d) = civil_from_days(unix.div_euclid(86_400));
    let rem = unix.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Parse exactly the form [`utc_seconds`] writes back to Unix seconds.
pub fn parse_utc_seconds(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant).
/// The one civil-date conversion in foremAIn; every formatter uses it.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`]: `(year, month, day)`.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(s: &str) -> Option<String> {
        Timestamp::parse(s).map(|t| t.to_string())
    }

    #[test]
    fn zero_time_formats_like_go() {
        assert_eq!(Timestamp::ZERO.to_string(), "0001-01-01T00:00:00Z");
        assert!(Timestamp::ZERO.is_zero());
        assert_eq!(
            round("0001-01-01T00:00:00Z").unwrap(),
            "0001-01-01T00:00:00Z"
        );
    }

    #[test]
    fn forms_normalize_like_go_rfc3339nano() {
        let cases = [
            ("2026-05-21T13:00:00Z", "2026-05-21T13:00:00Z"),
            ("2026-05-21t13:00:00Z", "2026-05-21T13:00:00Z"),
            ("2026-5-1T1:2:3Z", "2026-05-01T01:02:03Z"),
            ("2026-05-21T13:00:00.500Z", "2026-05-21T13:00:00.5Z"),
            ("2026-05-21T13:00:00,25Z", "2026-05-21T13:00:00.25Z"),
            (
                "2026-05-21T13:00:00.1234567891Z",
                "2026-05-21T13:00:00.123456789Z",
            ),
            ("2026-05-21T13:00:00+02:00", "2026-05-21T13:00:00+02:00"),
            ("2026-05-21T13:00:00-07:30", "2026-05-21T13:00:00-07:30"),
            ("2026-05-21T13:00:00+00:00", "2026-05-21T13:00:00Z"),
            ("2026-05-21 13:00:00", "2026-05-21T13:00:00Z"),
            ("2026-05-21", "2026-05-21T00:00:00Z"),
            ("2024-02-29", "2024-02-29T00:00:00Z"),
        ];
        for (input, want) in cases {
            assert_eq!(round(input).as_deref(), Some(want), "{input}");
        }
    }

    #[test]
    fn invalid_forms_are_refused() {
        for s in [
            "",
            "soon",
            "26-05-21",
            "2026-13-01",
            "2025-02-29",
            "2026-05-32",
            "2026-05-21T24:00:00Z",
            "2026-05-21T13:60:00Z",
            "2026-05-21T13:00:60Z",
            "2026-05-21T13:00:00",
            "2026-05-21 13:00:00Z",
            "2026-05-21T13:00:00+0200",
            "2026-05-21T13:00:00Zx",
            "2026-005-21",
        ] {
            assert_eq!(Timestamp::parse(s), None, "{s}");
        }
    }

    #[test]
    fn offsets_name_the_same_instant() {
        let a = Timestamp::parse("2026-05-21T13:00:00+02:00").unwrap();
        let b = Timestamp::parse("2026-05-21T11:00:00Z").unwrap();
        assert_eq!(a.unix, b.unix);
        assert_eq!(
            Timestamp::from_unix(b.unix).to_string(),
            "2026-05-21T11:00:00Z"
        );
    }

    #[test]
    fn civil_round_trips_across_eras() {
        for days in [-719_162, -1, 0, 1, 10_957, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }
}
