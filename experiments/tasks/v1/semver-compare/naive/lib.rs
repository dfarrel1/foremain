use std::cmp::Ordering;

fn parse(v: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (v, None),
    };
    let mut it = core.split('.').map(|p| p.parse::<u64>());
    let major = it.next()?.ok()?;
    let minor = it.next()?.ok()?;
    let patch = it.next()?.ok()?;
    Some((major, minor, patch, pre))
}

/// Compares two Semantic Versioning 2.0.0 strings by precedence.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (a1, a2, a3, ap) = parse(a)?;
    let (b1, b2, b3, bp) = parse(b)?;
    let core = (a1, a2, a3).cmp(&(b1, b2, b3));
    if core != Ordering::Equal {
        return Some(core);
    }
    Some(match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => x.cmp(&y),
    })
}
