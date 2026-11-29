//! `foremain next-id`: which record numbers are claimed on every remote
//! branch, which is free next, and which numbers two documents both claim.
//!
//! Listing the records directory of one checkout shows only what has merged;
//! another session's unmerged branch may already hold the next number. The
//! CLI lists the record files on every remote-tracking ref and hands the
//! paths here.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

/// A kind of numbered record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// `NNNN-<slug>.md` under the ADR directory.
    Adr,
    /// `F-NNN-<slug>.md` under the findings directory.
    Finding,
}

impl Kind {
    /// The name used on the command line and in output.
    pub fn name(self) -> &'static str {
        match self {
            Self::Adr => "ADR",
            Self::Finding => "finding",
        }
    }

    /// Parse a command-line kind.
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "adr" | "adrs" => Some(Self::Adr),
            "finding" | "findings" | "f" => Some(Self::Finding),
            _ => None,
        }
    }

    /// The identifier text for number `n` (`0012`, `F-012`).
    pub fn format(self, n: u32) -> String {
        match self {
            Self::Adr => format!("{n:04}"),
            Self::Finding => format!("F-{n:03}"),
        }
    }
}

/// Where each kind lives in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Directory of ADRs, no trailing slash.
    pub adr_dir: String,
    /// Directory of findings, no trailing slash.
    pub findings_dir: String,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            adr_dir: "docs/adr".to_owned(),
            findings_dir: "docs/findings".to_owned(),
        }
    }
}

/// One record file seen on one ref.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Claim {
    /// Its kind.
    pub kind: Kind,
    /// Its number.
    pub number: u32,
    /// The slug after the number.
    pub slug: String,
    /// The ref it was seen on, without `refs/remotes/`.
    pub refname: String,
}

/// Parse a path printed by `git ls-tree -r --name-only` as a record.
pub fn parse_path(layout: &Layout, path: &str, refname: &str) -> Option<Claim> {
    let (kind, rest) = if let Some(r) = path
        .strip_prefix(layout.adr_dir.trim_end_matches('/'))
        .and_then(|r| r.strip_prefix('/'))
    {
        (Kind::Adr, r)
    } else {
        let r = path
            .strip_prefix(layout.findings_dir.trim_end_matches('/'))?
            .strip_prefix('/')?;
        (Kind::Finding, r)
    };
    if rest.contains('/') {
        return None;
    }
    let stem = rest.strip_suffix(".md")?;
    let (digits, width, after) = match kind {
        Kind::Adr => (stem.get(..4)?, 4, stem.get(4..)?),
        Kind::Finding => (stem.strip_prefix("F-")?.get(..3)?, 3, stem.get(5..)?),
    };
    if digits.len() != width || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let slug = after.strip_prefix('-')?;
    Some(Claim {
        kind,
        number: digits.parse().ok()?,
        slug: slug.to_owned(),
        refname: refname.to_owned(),
    })
}

/// Claimed numbers of one kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KindSummary {
    /// Distinct numbers claimed.
    pub claimed: usize,
    /// The highest, formatted.
    pub highest: Option<String>,
    /// The next free number, formatted.
    pub next: String,
}

/// One document claiming a collided number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollisionDoc {
    /// Its slug.
    pub slug: String,
    /// On a trunk ref: merged, keeps the number.
    pub merged: bool,
    /// How many refs carry it.
    pub refs: usize,
    /// One of them.
    pub example: String,
}

/// One number claimed by two or more different documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Collision {
    /// Kind.
    pub kind: Kind,
    /// Formatted number.
    pub id: String,
    /// Each document, in first-seen order.
    pub docs: Vec<CollisionDoc>,
}

/// The whole answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdReport {
    /// Remote-tracking refs scanned.
    pub refs_scanned: usize,
    /// ADRs.
    pub adr: KindSummary,
    /// Findings.
    pub finding: KindSummary,
    /// Numbers claimed by two documents.
    pub collisions: Vec<Collision>,
}

impl IdReport {
    /// The summary for one kind.
    pub fn kind(&self, k: Kind) -> &KindSummary {
        match k {
            Kind::Adr => &self.adr,
            Kind::Finding => &self.finding,
        }
    }
}

/// Summarize claims. A ref is a trunk ref when it ends with `/<trunk>`.
pub fn summarize(claims: &[Claim], refs_scanned: usize, trunk: &str) -> IdReport {
    let kind_summary = |k: Kind| {
        let nums: BTreeSet<u32> = claims
            .iter()
            .filter(|c| c.kind == k)
            .map(|c| c.number)
            .collect();
        let highest = nums.iter().next_back().copied();
        KindSummary {
            claimed: nums.len(),
            highest: highest.map(|n| k.format(n)),
            next: k.format(highest.map_or(1, |n| n + 1)),
        }
    };
    let suffix = format!("/{trunk}");
    let mut by_id: BTreeMap<(Kind, u32), Vec<&Claim>> = BTreeMap::new();
    for c in claims {
        by_id.entry((c.kind, c.number)).or_default().push(c);
    }
    let mut collisions = Vec::new();
    for ((kind, number), cs) in by_id {
        let mut docs: Vec<CollisionDoc> = Vec::new();
        let mut seen = BTreeSet::new();
        for c in &cs {
            if seen.insert((c.slug.as_str(), c.refname.as_str())) {
                if let Some(d) = docs.iter_mut().find(|d| d.slug == c.slug) {
                    d.refs += 1;
                    d.merged |= c.refname.ends_with(&suffix);
                } else {
                    docs.push(CollisionDoc {
                        slug: c.slug.clone(),
                        merged: c.refname.ends_with(&suffix),
                        refs: 1,
                        example: c.refname.clone(),
                    });
                }
            }
        }
        if docs.len() > 1 {
            collisions.push(Collision {
                kind,
                id: kind.format(number),
                docs,
            });
        }
    }
    IdReport {
        refs_scanned,
        adr: kind_summary(Kind::Adr),
        finding: kind_summary(Kind::Finding),
        collisions,
    }
}

/// Render the collisions section.
pub fn render_collisions(r: &IdReport) -> String {
    if r.collisions.is_empty() {
        return String::new();
    }
    let mut s = String::from("COLLISIONS: one number, two different documents:\n");
    for c in &r.collisions {
        s.push_str(&format!("  {} {}\n", c.kind.name(), c.id));
        for d in &c.docs {
            s.push_str(&format!(
                "      {:<52} {}  ({} ref{}, e.g. {})\n",
                d.slug,
                if d.merged {
                    "MERGED   keeps the number"
                } else {
                    "unmerged moves to a free number"
                },
                d.refs,
                if d.refs == 1 { "" } else { "s" },
                d.example
            ));
        }
    }
    s.push_str(
        "\n  Merged beats unmerged: renaming a merged record breaks every inbound link,\n  renaming an unmerged one is a rebase. Tell the unmerged claimant on the bus.\n\n",
    );
    s
}

/// Render the full answer.
pub fn render(r: &IdReport, remotes: &[String]) -> String {
    let mut s = render_collisions(r);
    s.push_str(&format!(
        "scanned {} remote-tracking refs across: {}\n",
        r.refs_scanned,
        remotes.join(" ")
    ));
    for (label, k) in [("ADRs", &r.adr), ("findings", &r.finding)] {
        s.push_str(&format!(
            "  {label:<17} {}  highest {}\n",
            k.claimed,
            k.highest.as_deref().unwrap_or("none")
        ));
    }
    s.push_str("\nNEXT FREE (claim it on the bus before you write the file):\n");
    s.push_str(&format!("  ADR      {}\n", r.adr.next));
    s.push_str(&format!("  finding  {}\n", r.finding.next));
    s.push_str("\n(local refs only; --fetch for today's branches. A retracted record still uses its number.)\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l() -> Layout {
        Layout::default()
    }

    #[test]
    fn parses_adrs_and_findings_only_in_their_dirs() {
        let c = parse_path(&l(), "docs/adr/0007-a-b.md", "origin/main").unwrap();
        assert_eq!((c.kind, c.number, c.slug.as_str()), (Kind::Adr, 7, "a-b"));
        let c = parse_path(&l(), "docs/findings/F-012-x.md", "origin/side").unwrap();
        assert_eq!((c.kind, c.number), (Kind::Finding, 12));
        for bad in [
            "docs/adr/INDEX.md",
            "docs/adr/007-short.md",
            "docs/adr/sub/0001-x.md",
            "docs/adr/0001-x.txt",
            "docs/adr/00011-x.md",
            "docs/findings/F-12-x.md",
            "other/0001-x.md",
        ] {
            assert!(parse_path(&l(), bad, "r").is_none(), "{bad}");
        }
    }

    #[test]
    fn next_and_highest_across_refs() {
        let claims = vec![
            parse_path(&l(), "docs/adr/0007-a.md", "origin/main").unwrap(),
            parse_path(&l(), "docs/adr/0009-b.md", "origin/side").unwrap(),
            parse_path(&l(), "docs/findings/F-012-x.md", "origin/main").unwrap(),
        ];
        let r = summarize(&claims, 3, "main");
        assert_eq!(r.adr.next, "0010");
        assert_eq!(r.adr.highest.as_deref(), Some("0009"));
        assert_eq!(r.finding.next, "F-013");
        assert_eq!(r.collisions, vec![]);
        let empty = summarize(&[], 0, "main");
        assert_eq!(
            (empty.adr.next.as_str(), empty.finding.next.as_str()),
            ("0001", "F-001")
        );
    }

    #[test]
    fn same_doc_on_many_refs_is_not_a_collision_two_docs_are() {
        let claims = vec![
            parse_path(&l(), "docs/adr/0003-x.md", "origin/main").unwrap(),
            parse_path(&l(), "docs/adr/0003-x.md", "origin/a").unwrap(),
            parse_path(&l(), "docs/adr/0003-x.md", "up/main").unwrap(),
        ];
        assert_eq!(summarize(&claims, 3, "main").collisions, vec![]);
        let mut claims = claims;
        claims.push(parse_path(&l(), "docs/adr/0003-y.md", "origin/b").unwrap());
        let r = summarize(&claims, 4, "main");
        assert_eq!(r.collisions.len(), 1);
        let c = &r.collisions[0];
        assert_eq!(c.id, "0003");
        assert_eq!(c.docs[0].slug, "x");
        assert!(c.docs[0].merged);
        assert_eq!(c.docs[0].refs, 3);
        assert!(!c.docs[1].merged);
        let text = render(&r, &["origin".into(), "up".into()]);
        assert!(text.contains("COLLISIONS"));
        assert!(text.contains("unmerged moves"));
        assert!(text.contains("  ADR      0004\n"));
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(Kind::parse("ADR"), Some(Kind::Adr));
        assert_eq!(Kind::parse("findings"), Some(Kind::Finding));
        assert_eq!(Kind::parse("x"), None);
    }
}
