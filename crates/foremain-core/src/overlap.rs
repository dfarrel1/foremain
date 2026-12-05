//! `foremain pr overlap`: which open pull requests conflict with trunk, and
//! which touch the same files as a branch or as each other.
//!
//! The CLI computes, per pull request, its changed files
//! (`git diff --name-only trunk...head`) and whether `git merge-tree` merges
//! it into trunk cleanly. A step that failed is reported as unknown, never as
//! "no conflict".

use std::collections::BTreeMap;

use serde::Serialize;

/// What is known about one open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrFacts {
    /// Number.
    pub number: u64,
    /// Head branch.
    pub branch: String,
    /// Changed files, or why they could not be listed.
    pub files: Result<Vec<String>, String>,
    /// `Ok(true)` when it conflicts with trunk, `Err` when unknown.
    pub conflicts: Result<bool, String>,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Finding {
    /// The pull request does not merge cleanly into trunk.
    ConflictsWithTrunk {
        /// Number.
        number: u64,
        /// Head branch.
        branch: String,
    },
    /// A step failed; overlap and conflicts for it are unknown.
    Unknown {
        /// Number.
        number: u64,
        /// Head branch.
        branch: String,
        /// Why.
        why: String,
    },
    /// The given branch and this pull request change the same file.
    Overlap {
        /// Number.
        number: u64,
        /// The file.
        file: String,
    },
    /// Two or more pull requests change the same file.
    Shared {
        /// The file.
        file: String,
        /// The pull requests.
        numbers: Vec<u64>,
    },
}

impl Finding {
    /// One line for a terminal.
    pub fn line(&self) -> String {
        match self {
            Self::ConflictsWithTrunk { number, branch } => {
                format!("CONFLICTS-WITH-TRUNK #{number} {branch}")
            }
            Self::Unknown {
                number,
                branch,
                why,
            } => format!("UNKNOWN #{number} {branch}: {why}"),
            Self::Overlap { number, file } => format!("OVERLAP #{number} {file}"),
            Self::Shared { file, numbers } => format!(
                "SHARED {file}: {}",
                numbers
                    .iter()
                    .map(|n| format!("#{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        }
    }
}

/// Decide. `ignore` names files never reported as overlapping (exact
/// paths); `branch_files` is the given branch's changed files, when one was
/// named.
pub fn analyze(
    prs: &[PrFacts],
    ignore: &[String],
    branch_files: Option<&[String]>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    for p in prs {
        let why = match (&p.files, &p.conflicts) {
            (Err(e), _) | (_, Err(e)) => Some(e.clone()),
            _ => None,
        };
        if let Some(why) = why {
            out.push(Finding::Unknown {
                number: p.number,
                branch: p.branch.clone(),
                why,
            });
        } else if p.conflicts == Ok(true) {
            out.push(Finding::ConflictsWithTrunk {
                number: p.number,
                branch: p.branch.clone(),
            });
        }
    }
    let kept = |f: &String| !ignore.iter().any(|i| i == f);
    let mut by_file: BTreeMap<&String, Vec<u64>> = BTreeMap::new();
    for p in prs {
        if let Ok(files) = &p.files {
            for f in files.iter().filter(|f| kept(f)) {
                by_file.entry(f).or_default().push(p.number);
            }
        }
    }
    match branch_files {
        Some(mine) => {
            let mut seen = std::collections::BTreeSet::new();
            for f in mine.iter().filter(|f| kept(f)) {
                for n in by_file.get(f).into_iter().flatten() {
                    if seen.insert((*n, f.clone())) {
                        out.push(Finding::Overlap {
                            number: *n,
                            file: f.clone(),
                        });
                    }
                }
            }
        }
        None => {
            for (f, ns) in by_file {
                if ns.len() > 1 {
                    out.push(Finding::Shared {
                        file: f.clone(),
                        numbers: ns,
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(n: u64, files: &[&str], conflicts: bool) -> PrFacts {
        PrFacts {
            number: n,
            branch: format!("b{n}"),
            files: Ok(files.iter().map(|s| (*s).to_owned()).collect()),
            conflicts: Ok(conflicts),
        }
    }

    #[test]
    fn shared_files_conflicts_and_ignore() {
        let prs = vec![
            pr(1, &["a.rs", "README.md"], false),
            pr(2, &["a.rs", "README.md", "b.rs"], true),
            pr(3, &["c.rs"], false),
        ];
        let f = analyze(&prs, &["README.md".into()], None);
        let lines: Vec<String> = f.iter().map(Finding::line).collect();
        assert_eq!(
            lines,
            vec!["CONFLICTS-WITH-TRUNK #2 b2", "SHARED a.rs: #1 #2"]
        );
    }

    #[test]
    fn overlap_with_a_branch() {
        let prs = vec![pr(1, &["a.rs"], false), pr(2, &["b.rs"], false)];
        let mine = vec!["b.rs".to_owned(), "z.rs".to_owned()];
        let lines: Vec<String> = analyze(&prs, &[], Some(&mine))
            .iter()
            .map(Finding::line)
            .collect();
        assert_eq!(lines, vec!["OVERLAP #2 b.rs"]);
    }

    #[test]
    fn failures_are_unknown_never_clean() {
        let prs = vec![PrFacts {
            number: 9,
            branch: "gone".into(),
            files: Err("origin/gone not fetched".into()),
            conflicts: Ok(false),
        }];
        let lines: Vec<String> = analyze(&prs, &[], None).iter().map(Finding::line).collect();
        assert_eq!(lines, vec!["UNKNOWN #9 gone: origin/gone not fetched"]);
    }
}
