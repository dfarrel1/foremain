//! The four numbers on the first screen, measured from the tree.
//!
//! | Key | Measured as |
//! |---|---|
//! | `adapters` | the entries of `ADAPTERS` in `crates/foremain/src/adapter_cmd.rs`: the harnesses `foremain adapter install` accepts |
//! | `guard-cases` | the sum of the case minimums in `t.finish(<suite>, <n>)` in `crates/foremain/tests/parity_guards.rs`: the guard corpus each harness's hook input replays (a suite fails when fewer cases run) |
//! | `tests` | the `#[test]` functions under `crates/`, rounded down to a multiple of 50, written `<n>+` |
//! | `skills` | the directories under `skills/` that hold a `SKILL.md` |

use std::fs;
use std::path::Path;

use crate::root;

fn read(rel: &str) -> Result<String, String> {
    fs::read_to_string(root().join(rel)).map_err(|e| format!("{rel}: {e}"))
}

fn adapters() -> Result<String, String> {
    let src = read("crates/foremain/src/adapter_cmd.rs")?;
    let start = src
        .find("pub const ADAPTERS: &[&str] = &[")
        .ok_or("crates/foremain/src/adapter_cmd.rs: no `pub const ADAPTERS`")?;
    let body = &src[start..];
    let end = body.find("];").ok_or("ADAPTERS: no closing `];`")?;
    let quotes = body[..end].matches('"').count();
    Ok((quotes / 2).to_string())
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

fn tests() -> Result<String, String> {
    let mut n = 0;
    count_tests(&root().join("crates"), &mut n);
    if n == 0 {
        return Err("crates/: no #[test] functions found".into());
    }
    Ok(format!("{}+", n / 50 * 50))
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
