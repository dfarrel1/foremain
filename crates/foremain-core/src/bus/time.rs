//! Event timestamps: RFC 3339, UTC, whole seconds when written
//! (`2006-01-02T15:04:05Z`). Readers compare `ts` as a string, so the written
//! form never varies.

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Seconds since the epoch of `YYYY-MM-DDTHH:MM:SS...`, UTC assumed; what
/// follows the seconds is ignored.
pub fn parse_ts(ts: &str) -> Option<i64> {
    if ts.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| ts.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    Some(days * 86400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?)
}

/// The written form of a time: RFC 3339, UTC, whole seconds.
pub fn format_ts(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    let s = secs.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        (s / 60) % 60,
        s % 60
    )
}

/// Whether `s` is an RFC 3339 date-time as Go's `time.Parse(time.RFC3339, s)`
/// accepts it: `YYYY-MM-DDTHH:MM:SS`, optional fraction, then `Z` or `±HH:MM`.
pub fn valid_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|v| v.parse::<u32>().ok());
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || b[10] != b'T'
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    let in_range = |r: std::ops::Range<usize>, lo: u32, hi: u32| {
        num(r).is_some_and(|v| (lo..=hi).contains(&v))
    };
    if !(in_range(5..7, 1, 12)
        && in_range(8..10, 1, 31)
        && in_range(11..13, 0, 23)
        && in_range(14..16, 0, 59)
        && in_range(17..19, 0, 59))
    {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        let start = i + 1;
        i = start;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    match &b[i..] {
        b"Z" => true,
        [sign, ..] if (*sign == b'+' || *sign == b'-') && b.len() - i == 6 => {
            digits(i + 1..i + 3)
                && b[i + 3] == b':'
                && digits(i + 4..i + 6)
                && num(i + 1..i + 3).is_some_and(|v| v <= 23)
                && num(i + 4..i + 6).is_some_and(|v| v <= 59)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        let t = parse_ts("2026-11-11T14:02:07Z").unwrap();
        assert_eq!(format_ts(t), "2026-11-11T14:02:07Z");
        assert_eq!(format_ts(t - 86400), "2026-11-10T14:02:07Z");
        assert_eq!(
            format_ts(parse_ts("2024-03-01T00:00:00Z").unwrap() - 1),
            "2024-02-29T23:59:59Z"
        );
    }

    #[test]
    fn rfc3339() {
        for ok in [
            "2026-11-11T14:02:07Z",
            "2026-11-11T14:02:07.123Z",
            "2026-11-11T14:02:08.123+02:00",
            "2026-11-11T14:02:08-05:30",
        ] {
            assert!(valid_rfc3339(ok), "{ok}");
        }
        for bad in [
            "",
            "2026-11-11",
            "2026-11-11 14:02:07Z",
            "2026-13-11T14:02:07Z",
            "2026-11-11T14:02:07",
            "2026-11-11T14:02:07.Z",
            "2026-11-11T14:02:07+0200",
        ] {
            assert!(!valid_rfc3339(bad), "{bad}");
        }
    }
}
