//! The four numbers on the first screen, measured from the tree.
//!
//! | Key | Measured as |
//! |---|---|
//! | `adapters` | the harnesses `foremain adapter install` accepts: the length of `Harness::ALL` in `crates/foremain-core/src/harness.rs` (its first definition, the release list; the `test-harness` one that follows adds a test-only harness) plus the entries of `OTHER_ADAPTERS` in `crates/foremain/src/adapter_cmd.rs` |
//! | `guard-cases` | the sum of the case minimums in `t.finish(<suite>, <n>)` in `crates/foremain/tests/parity_guards.rs`: the guard corpus each harness's hook input replays (a suite fails when fewer cases run) |
//! | `tests` | the `#[test]` functions under `crates/`, rounded down to a multiple of 50, written `<n>+` |
//!
//! A `<n>+` figure is a floor. The page may lag the tree by up to
//! [`FLOOR_LAG`] steps, so a pull request that adds tests does not have to
//! touch the page; it fails when it claims more than the tree holds or lags
//! further. The pages workflow writes the current figure into the page it
//! publishes, so the live page is never behind.
//! | `skills` | the directories under `skills/` that hold a `SKILL.md` |

use std::fs;
use std::path::Path;

use crate::root;

fn read(rel: &str) -> Result<String, String> {
    fs::read_to_string(root().join(rel)).map_err(|e| format!("{rel}: {e}"))
}

fn adapters() -> Result<String, String> {
    let core = read("crates/foremain-core/src/harness.rs")?;
    let tag = "pub const ALL: [Harness; ";
    let start = core
        .find(tag)
        .ok_or("crates/foremain-core/src/harness.rs: no `pub const ALL: [Harness; <n>]`")?;
    let harnesses: usize = core[start + tag.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .map_err(|e| format!("Harness::ALL: no length: {e}"))?;
    let src = read("crates/foremain/src/adapter_cmd.rs")?;
    let start = src
        .find("const OTHER_ADAPTERS: [&str; ")
        .ok_or("crates/foremain/src/adapter_cmd.rs: no `const OTHER_ADAPTERS`")?;
    let body = &src[start..];
    let open = body.find("= [").ok_or("OTHER_ADAPTERS: no opening `= [`")?;
    let end = body.find("];").ok_or("OTHER_ADAPTERS: no closing `];`")?;
    let quotes = body[open..end].matches('"').count();
    Ok((harnesses + quotes / 2).to_string())
}

fn guard_cases() -> Result<String, String> {
    let src = read("crates/foremain/tests/parity_guards.rs")?;
    let mut total = 0u32;
    let mut suites = 0;
    for (i, _) in src.match_indices("t.finish(\"") {
        let rest = &src[i..];
        let Some(comma) = rest.find(',') else {
            continue;
        };
        let n: String = rest[comma + 1..]
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(n) = n.parse::<u32>() {
            total += n;
            suites += 1;
        }
    }
    if suites == 0 {
        return Err("crates/foremain/tests/parity_guards.rs: no `t.finish(<suite>, <n>)`".into());
    }
    Ok(total.to_string())
}

fn count_tests(dir: &Path, n: &mut usize) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|f| f == "target") {
                continue;
            }
            count_tests(&p, n);
        } else if p.extension().is_some_and(|x| x == "rs")
            && let Ok(text) = fs::read_to_string(&p)
        {
            *n += text.lines().filter(|l| l.trim() == "#[test]").count();
        }
    }
}

/// The step a `<n>+` figure is rounded down to.
const STEP: usize = 50;

/// How many steps a `<n>+` figure on the page may lag the tree.
pub const FLOOR_LAG: usize = 2;

/// Whether the page's `said` agrees with the tree's `measured`; the reason
/// when it does not. Exact figures must match. A `<n>+` floor must not exceed
/// the tree, and may lag it by at most [`FLOOR_LAG`] steps.
pub fn agrees(said: &str, measured: &str) -> Result<(), String> {
    let floor = |v: &str| v.strip_suffix('+').and_then(|n| n.parse::<usize>().ok());
    match (floor(said), floor(measured)) {
        (Some(s), Some(m)) if s > m => Err(format!("says {said}, more than the tree's {measured}")),
        (Some(s), Some(m)) if m - s > FLOOR_LAG * STEP => Err(format!(
            "says {said}, more than {FLOOR_LAG} steps of {STEP} behind the tree's {measured}"
        )),
        (Some(_), Some(_)) => Ok(()),
        _ if said == measured => Ok(()),
        _ => Err(format!("says {said}, the tree gives {measured}")),
    }
}

fn tests() -> Result<String, String> {
    let mut n = 0;
    count_tests(&root().join("crates"), &mut n);
    if n == 0 {
        return Err("crates/: no #[test] functions found".into());
    }
    Ok(format!("{}+", n / STEP * STEP))
}

fn skills() -> Result<String, String> {
    let rd = fs::read_dir(root().join("skills")).map_err(|e| format!("skills/: {e}"))?;
    let n = rd
        .flatten()
        .filter(|e| e.path().join("SKILL.md").is_file())
        .count();
    Ok(n.to_string())
}

/// Every key and the text the page must show for it.
pub fn all() -> Result<Vec<(&'static str, String)>, String> {
    Ok(vec![
        ("adapters", adapters()?),
        ("guard-cases", guard_cases()?),
        ("tests", tests()?),
        ("skills", skills()?),
    ])
}

#[cfg(test)]
mod tests {
    use super::agrees;

    #[test]
    fn a_floor_may_lag_two_steps_and_never_overclaim() {
        assert!(agrees("1200+", "1200+").is_ok());
        assert!(agrees("1200+", "1250+").is_ok());
        assert!(agrees("1200+", "1300+").is_ok());
        assert!(agrees("1200+", "1350+").is_err());
        assert!(agrees("1250+", "1200+").is_err());
        assert!(agrees("7", "7").is_ok());
        assert!(agrees("7", "8").is_err());
    }
}
