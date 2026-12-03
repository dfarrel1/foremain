use std::cmp::Ordering;

enum Ident<'a> {
    Num(u64),
    Alpha(&'a str),
}

fn parse_num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse(v: &str) -> Option<([u64; 3], Vec<Ident<'_>>)> {
    let (rest, build) = match v.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (v, None),
    };
    if let Some(b) = build {
        if !b.split('.').all(valid_ident) {
            return None;
        }
    }
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let nums = [parse_num(parts[0])?, parse_num(parts[1])?, parse_num(parts[2])?];
    let mut ids = Vec::new();
    if let Some(p) = pre {
        for id in p.split('.') {
            if !valid_ident(id) {
                return None;
            }
            if id.bytes().all(|b| b.is_ascii_digit()) {
                ids.push(Ident::Num(parse_num(id)?));
            } else {
                ids.push(Ident::Alpha(id));
            }
        }
    }
    Some((nums, ids))
}

/// Compares two Semantic Versioning 2.0.0 strings by precedence.
///
/// Returns the ordering of `a` relative to `b`, or `None` if either is not a valid
/// version (`MAJOR.MINOR.PATCH[-PRERELEASE][+BUILD]`). Build metadata is ignored.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (na, pa) = parse(a)?;
    let (nb, pb) = parse(b)?;
    let core = na.cmp(&nb);
    if core != Ordering::Equal {
        return Some(core);
    }
    match (pa.is_empty(), pb.is_empty()) {
        (true, true) => return Some(Ordering::Equal),
        (true, false) => return Some(Ordering::Greater),
        (false, true) => return Some(Ordering::Less),
        _ => {}
    }
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x, y) {
            (Ident::Num(m), Ident::Num(n)) => m.cmp(n),
            (Ident::Num(_), Ident::Alpha(_)) => Ordering::Less,
            (Ident::Alpha(_), Ident::Num(_)) => Ordering::Greater,
            (Ident::Alpha(s), Ident::Alpha(t)) => s.cmp(t),
        };
        if o != Ordering::Equal {
            return Some(o);
        }
    }
    Some(pa.len().cmp(&pb.len()))
}
