//! Number formats shared by the receipt, the JSON's text lines and the
//! share image.

/// Agent time, always in hours and minutes, because it is summed over
/// sessions that run at once and can exceed the window: `45m`, `3h 05m`,
/// `621h`.
pub fn hours(secs: i64) -> String {
    let m = secs.max(0) / 60;
    if secs > 0 && m == 0 {
        "<1m".to_owned()
    } else if m < 60 {
        format!("{m}m")
    } else if m < 100 * 60 {
        format!("{}h {:02}m", m / 60, m % 60)
    } else {
        format!("{}h", count((m / 60) as u64))
    }
}

/// `3h 05m of agent time`.
pub fn agent_time(secs: i64) -> String {
    format!("{} of agent time", hours(secs))
}

/// `$1,234` (whole dollars from $10), `$4.20` below.
pub fn money(x: f64) -> String {
    if x < 10.0 {
        return format!("${x:.2}");
    }
    format!("${}", group(x.round() as u64))
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `1,234`.
pub fn count(n: u64) -> String {
    group(n)
}

/// `1 call`, `2,140 calls`.
pub fn pl(n: u64, one: &str) -> String {
    pl_as(n, one, &format!("{one}s"))
}

/// [`pl`] for a word whose plural is not `one` + `s`: `reply`, `replies`.
pub fn pl_as(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", count(n))
    }
}

/// `1.8G`, `356M`, `42k`, `900`.
pub fn tokens(x: f64) -> String {
    if x >= 1e9 {
        format!("{:.1}G", x / 1e9)
    } else if x >= 1e6 {
        format!("{:.0}M", x / 1e6)
    } else if x >= 1e3 {
        format!("{:.0}k", x / 1e3)
    } else {
        format!("{x:.0}")
    }
}

/// `35%`, `<1%` for a small non-zero share, `0%`.
pub fn pct(part: f64, whole: f64) -> String {
    if whole <= 0.0 || part <= 0.0 {
        return "0%".to_owned();
    }
    let p = 100.0 * part / whole;
    if p < 1.0 {
        "<1%".to_owned()
    } else {
        format!("{p:.0}%")
    }
}

/// A share from 0 to 1 as `pct`.
pub fn share(s: f64) -> String {
    pct(s, 1.0)
}

/// `2026-12-01`: the local date of a unix time at a UTC offset.
pub fn day(ts: i64, offset: i64) -> String {
    foremain_core::time::utc_seconds(ts + offset)
        .get(..10)
        .unwrap_or("")
        .to_owned()
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `1 Dec` from `2026-12-01`.
pub fn short_day(d: &str) -> String {
    let m: usize = d.get(5..7).and_then(|x| x.parse().ok()).unwrap_or(1);
    let dd: u32 = d.get(8..10).and_then(|x| x.parse().ok()).unwrap_or(1);
    format!("{dd} {}", MONTHS[m.clamp(1, 12) - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formats() {
        assert_eq!(hours(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(hours(45 * 60), "45m");
        assert_eq!(hours(25 * 86400 + 21 * 3600), "621h");
        assert_eq!(money(1234.4), "$1,234");
        assert_eq!(money(4.2), "$4.20");
        assert_eq!(count(25393), "25,393");
        assert_eq!(count(7), "7");
        assert_eq!(pl(1, "call"), "1 call");
        assert_eq!(pl(2140, "call"), "2,140 calls");
        assert_eq!(tokens(1.84e9), "1.8G");
        assert_eq!(pct(1.0, 400.0), "<1%");
        assert_eq!(pct(35.4, 100.0), "35%");
        assert_eq!(short_day("2026-12-01"), "1 Dec");
        assert_eq!(day(1_764_547_200, 0), "2025-12-01");
    }
}
