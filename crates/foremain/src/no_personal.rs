//! `foremain ci no-personal`: list the tree's files, scan each with
//! `foremain-core`, print `file:line` findings.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use foremain_core::personal::{Finding, Kind, parse_needles, scan_text};
use foremain_git::Outcome;
use serde::Serialize;

/// Directories never scanned when the tree is not a git checkout.
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules"];

/// Third-party files kept byte for byte as their project published them, by
/// path and the SHA-256 of the published file. The scan skips such a file only
/// while its bytes match, so any edit to it is scanned again.
const VENDORED: &[(&str, &str)] = &[
    (
        // three.js r160 (MIT), npm three@0.160.0 build/three.module.min.js: the Web
        // Audio property names in it hold a listed word as a substring.
        "site/history/vendor/three/three.module.min.js",
        "3e690ac7d180b0aadf0891bea39eec643e29e2d3e75c99b18689518665f69ba6",
    ),
    (
        // gitleaks config/gitleaks.toml at commit 5f6ec56 (MIT): its rules
        // name the public hosts their tokens are used with.
        "crates/foremain-core/src/redact/gitleaks/gitleaks.toml",
        "e163e53b9e7e8a8511e77271e2b323ed057759542a6d988258afe3a1fa329caf",
    ),
    (
        // betterleaks config/betterleaks.toml at commit 6412114 (MIT): its
        // rules name the public hosts their tokens are checked against.
        "crates/foremain-core/src/redact/betterleaks/betterleaks.toml",
        "f0066ecd7557b8c85e307d3b3a3dfe599d19e6c87077b5c494735e81e1383110",
    ),
];

/// Whether `rel` is a [`VENDORED`] file with exactly its published bytes.
fn is_vendored(rel: &str, bytes: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    VENDORED
        .iter()
        .any(|(path, sum)| *path == rel && hex::encode(Sha256::digest(bytes)) == *sum)
}

/// Result of a scan.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Files read.
    pub files_scanned: usize,
    /// Every finding, in file order.
    pub findings: Vec<Finding>,
}

/// The files to scan, relative to `root`, with `/` separators. In a git
/// checkout: tracked files plus untracked files git does not ignore. Elsewhere:
/// every file, skipping [`SKIP_DIRS`].
pub fn list_files(root: &Path) -> std::io::Result<Vec<String>> {
    let args = [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
        "--deduplicate",
    ];
    let inside = matches!(
        foremain_git::git(
            ["rev-parse", "--show-prefix"],
            Some(root),
            Duration::from_secs(10)
        ),
        Outcome::Success(_)
    );
    if inside {
        return match foremain_git::git(args, Some(root), Duration::from_secs(30)) {
            Outcome::Success(o) => {
                let mut files: Vec<String> = o
                    .stdout
                    .split('\0')
                    .filter(|s| !s.is_empty() && root.join(s).is_file())
                    .map(str::to_owned)
                    .collect();
                files.sort();
                Ok(files)
            }
            other => Err(std::io::Error::other(format!(
                "git ls-files did not succeed: {other:?}"
            ))),
        };
    }
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let path = entry.path();
        if ty.is_dir() {
            let name = entry.file_name();
            if !SKIP_DIRS.iter().any(|s| name == *s) {
                walk(root, &path, out)?;
            }
        } else if ty.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push(parts.join("/"));
        }
    }
    Ok(())
}

/// The default needles file: `${XDG_CONFIG_HOME:-$HOME/.config}/foremain/needles`.
pub fn default_needles_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    foremain_sys::paths::Paths::from_lookup(env)
        .config()
        .ok()
        .map(|p| p.join("needles"))
}

/// Scan `root` with the given needles text.
pub fn scan(root: &Path, needles_text: Option<&str>) -> std::io::Result<Report> {
    let needles = needles_text.map_or_else(Vec::new, parse_needles);
    let files = list_files(root)?;
    let mut findings = Vec::new();
    let mut files_scanned = 0;
    for rel in &files {
        let bytes = std::fs::read(root.join(rel))?;
        if bytes.iter().take(8192).any(|b| *b == 0) || is_vendored(rel, &bytes) {
            continue;
        }
        files_scanned += 1;
        findings.extend(scan_text(rel, &String::from_utf8_lossy(&bytes), &needles));
    }
    Ok(Report {
        files_scanned,
        findings,
    })
}

/// `foremain ci no-personal`. Exit 0 clean, 1 on findings, 2 on an error.
pub fn run_cli(root: &str, needles: Option<&str>, json: bool) -> ExitCode {
    let env = |k: &str| std::env::var(k).ok();
    let needles_path = needles
        .map(PathBuf::from)
        .or_else(|| default_needles_path(&env).filter(|p| p.is_file()));
    let needles_text = match &needles_path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!(
                    "foremain ci no-personal: cannot read needles file {}: {e}",
                    p.display()
                );
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let report = match scan(Path::new(root), needles_text.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("foremain ci no-personal: cannot scan {root}: {e}");
            return ExitCode::from(2);
        }
    };
    if json {
        match serde_json::to_string_pretty(&crate::output::stamped(
            foremain_core::schema::Output::NoPersonal,
            &report,
        )) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("foremain ci no-personal: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        print!("{}", render(&report, needles_path.is_some()));
    }
    if report.findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Render findings for a terminal: one `file:line` per finding, then why and
/// fix once per kind found.
pub fn render(report: &Report, used_needles: bool) -> String {
    let mut s = String::new();
    for f in &report.findings {
        s.push_str(&format!("{f}\n"));
    }
    let needles_note = if used_needles { ", with needles" } else { "" };
    if report.findings.is_empty() {
        s.push_str(&format!(
            "no-personal: {} files scanned{needles_note}, no findings\n",
            report.files_scanned
        ));
        return s;
    }
    for kind in [
        Kind::HomePath,
        Kind::Email,
        Kind::Host,
        Kind::Needle,
        Kind::QuotedWords,
    ] {
        if report.findings.iter().any(|f| f.kind == kind) {
            s.push_str(&format!("\nwhy: {}\nfix: {}\n", kind.why(), kind.fix()));
        }
    }
    s.push_str(&format!(
        "\nno-personal: {} findings in {} files scanned{needles_note}. A line that must keep its text can carry the marker `{}`.\n",
        report.findings.len(),
        report.files_scanned,
        foremain_core::personal::ALLOW_MARKER
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir_all(r.join("docs")).unwrap();
        fs::create_dir_all(r.join("target/debug")).unwrap();
        fs::write(r.join("README.md"), "clean text on host-a\n").unwrap();
        fs::write(r.join("docs/notes.md"), "a\nsee /Users/alice/x\n").unwrap(); // no-personal: allow
        fs::write(r.join("LICENSE-MIT"), "alice@acme.com\n").unwrap(); // no-personal: allow
        fs::write(r.join("target/debug/out.txt"), "/home/bob/x\n").unwrap(); // no-personal: allow
        fs::write(r.join("blob.bin"), b"\0/home/bob\0").unwrap(); // no-personal: allow
        t
    }

    #[test]
    fn walk_finds_findings_and_skips_target_binaries_and_license_emails() {
        let t = fixture();
        let r = scan(t.path(), None).unwrap();
        assert_eq!(r.files_scanned, 3);
        assert_eq!(r.findings.len(), 1);
        let want = "docs/notes.md:2: home path: /Users/alice"; // no-personal: allow
        assert_eq!(r.findings[0].to_string(), want);
        let text = render(&r, false);
        assert!(text.contains("why: an absolute home path"));
        assert!(text.contains("fix: "));
    }

    #[test]
    fn needles_find_private_strings_without_printing_them() {
        let t = fixture();
        let r = scan(t.path(), Some("# mine\nclean TEXT\n")).unwrap();
        let needle: Vec<_> = r
            .findings
            .iter()
            .filter(|f| f.kind == Kind::Needle)
            .collect();
        assert_eq!(needle.len(), 1);
        assert_eq!(needle[0].path, "README.md");
        assert!(!render(&r, true).to_lowercase().contains("clean text"));
    }

    #[test]
    fn git_checkout_respects_gitignore() {
        let t = fixture();
        let r = t.path();
        fs::write(r.join(".gitignore"), "docs/\ntarget/\n").unwrap();
        let ok = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(r)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let files = list_files(r).unwrap();
        assert!(files.contains(&"README.md".to_owned()));
        assert!(!files.iter().any(|f| f.starts_with("docs/")));
        assert_eq!(scan(r, None).unwrap().findings, Vec::new());
    }

    #[test]
    fn clean_tree_reports_no_findings() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("a.md"), "nothing here\n").unwrap();
        let r = scan(t.path(), None).unwrap();
        assert_eq!(r.findings, Vec::new());
        assert!(render(&r, false).contains("1 files scanned, no findings"));
    }

    #[test]
    fn default_needles_path_uses_xdg_then_home() {
        let env = |k: &str| (k == "XDG_CONFIG_HOME").then(|| "/x".to_owned());
        assert_eq!(
            default_needles_path(&env),
            Some(PathBuf::from("/x/foremain/needles"))
        );
        let env = |k: &str| (k == "HOME").then(|| "/h".to_owned());
        assert_eq!(
            default_needles_path(&env),
            Some(PathBuf::from("/h/.config/foremain/needles"))
        );
    }

    #[test]
    fn a_vendored_file_is_skipped_only_while_its_bytes_match() {
        let (path, _) = VENDORED[0];
        let tree = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        assert!(
            is_vendored(path, &fs::read(tree).unwrap()),
            "{path} differs from its published bytes"
        );
        assert!(!is_vendored(path, b"anything else"));
        assert!(!is_vendored("site/other.js", b""));
        let r = std::env::temp_dir().join(format!("np-vendored-{}", std::process::id()));
        let _ = fs::remove_dir_all(&r);
        let f = r.join(path);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, "see /Users/alice/x\n").unwrap(); // no-personal: allow
        let report = scan(&r, None).unwrap();
        assert_eq!(
            report.findings.len(),
            1,
            "an edited vendored file is scanned"
        );
        fs::remove_dir_all(&r).unwrap();
    }
}
