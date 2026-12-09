//! The `LEAF-` catalogue (`errors.yaml`, compiled in) and the refusal a
//! check or a receiver reports.

use serde::{Deserialize, Serialize};

/// The catalogue's source.
pub const CATALOGUE: &str = include_str!("../errors.yaml");

/// One catalogue entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// `LEAF-nnn`.
    pub code: String,
    /// What it refuses.
    pub title: String,
    /// Why.
    pub cause: String,
    /// What fixes it.
    pub fix: String,
}

/// The catalogue, parsed once.
static ENTRIES: std::sync::LazyLock<Vec<Entry>> =
    std::sync::LazyLock::new(|| serde_norway::from_str(CATALOGUE).expect("errors.yaml parses"));

/// Every entry, in catalogue order.
pub fn catalogue() -> &'static [Entry] {
    &ENTRIES
}

/// The entry for `code` (`LEAF-012`, `leaf-012` or `012`).
pub fn explain(code: &str) -> Option<Entry> {
    let c = code.trim().to_ascii_uppercase();
    let c = if c.starts_with("LEAF-") {
        c
    } else {
        format!("LEAF-{c}")
    };
    catalogue().iter().find(|e| e.code == c).cloned()
}

/// The catalogue as Markdown: docs/leaf-errors.md.
pub fn markdown() -> String {
    let mut s = String::from(
        "# foreleaf refusal codes\n\nGenerated from `crates/foremain-leaf/errors.yaml` by `cargo xtask leaf-errors`; `foremain leaf explain <code>` prints the same text. See [foreleaf.md](foreleaf.md) section 2.2.\n\n| Code | Refuses | Cause | Fix |\n|---|---|---|---|\n",
    );
    for e in catalogue() {
        let cell = |t: &str| t.replace('|', "\\|");
        s.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            e.code,
            cell(&e.title),
            cell(&e.cause),
            cell(&e.fix)
        ));
    }
    s
}

/// One refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    /// `LEAF-nnn`.
    pub code: &'static str,
    /// The page line it concerns, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// What is wrong, in a line.
    pub message: String,
    /// The evidence, when it helps (page text and data value).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The command or change that fixes it.
    pub fix: String,
}

impl Refusal {
    /// A refusal with the catalogue's fix.
    pub fn new(code: &'static str, line: Option<usize>, message: impl Into<String>) -> Refusal {
        let fix = catalogue()
            .iter()
            .find(|e| e.code == code)
            .map_or_else(String::new, |e| e.fix.clone());
        Refusal {
            code,
            line,
            message: message.into(),
            detail: None,
            fix,
        }
    }

    /// With evidence.
    #[must_use]
    pub fn detail(mut self, d: impl Into<String>) -> Refusal {
        self.detail = Some(d.into());
        self
    }

    /// With a specific fix.
    #[must_use]
    pub fn fix(mut self, f: impl Into<String>) -> Refusal {
        self.fix = f.into();
        self
    }

    /// The refusal as `check` prints it, under the file name `file`.
    pub fn render(&self, file: &str) -> String {
        let at = self
            .line
            .map_or_else(|| file.to_owned(), |l| format!("{file}:{l}"));
        let mut s = format!("{at}  {}  {}\n", self.code, self.message);
        if let Some(d) = &self.detail {
            for l in d.lines() {
                s.push_str(&format!("  {l}\n"));
            }
        }
        s.push_str(&format!(
            "  fix:  {}\n",
            self.fix.replace("<page.html>", file)
        ));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_in_the_source_is_in_the_catalogue() {
        let codes: Vec<String> = catalogue().iter().map(|e| e.code.clone()).collect();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap();
            for (i, _) in text.match_indices("\"LEAF-") {
                let code = &text[i + 1..i + 9];
                if !code[5..].bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                assert!(
                    codes.iter().any(|c| c == code),
                    "{} uses {code}, which errors.yaml lacks",
                    f.path().display()
                );
            }
        }
    }

    #[test]
    fn the_generated_reference_is_current() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/leaf-errors.md");
        let have = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            have == markdown(),
            "docs/leaf-errors.md is out of date\nfix: cargo xtask leaf-errors"
        );
    }

    #[test]
    fn explain_takes_short_forms() {
        assert_eq!(explain("012").unwrap().code, "LEAF-012");
        assert_eq!(explain("leaf-001").unwrap().code, "LEAF-001");
        assert!(explain(&format!("LEAF-{}", 999)).is_none());
    }
}
