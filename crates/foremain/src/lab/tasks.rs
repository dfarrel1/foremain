//! Task sets (`task-set.v1`, `docs/experiments.md` 2.2 and 9.2): loading,
//! preparing a run's working copy, and running visible and hidden tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Deserialize;

use super::backend::wait_with_timeout;

/// Coding tasks or bias probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A Rust crate with visible and hidden tests.
    Coding,
    /// A lettered question with a key.
    Probe,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetFile {
    schema: String,
    name: String,
    version: u32,
    kind: Kind,
    tasks: Vec<String>,
}

/// A loaded task set.
#[derive(Debug, Clone)]
pub struct TaskSet {
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: u32,
    /// Coding or probe.
    pub kind: Kind,
    /// Its directory.
    pub dir: PathBuf,
    /// Task names.
    pub tasks: Vec<String>,
}

/// A probe's answer key.
#[derive(Debug, Clone, Deserialize)]
pub struct Key {
    /// The bias category.
    pub category: String,
    /// The correct letter.
    pub correct: String,
    /// The biased letter.
    pub biased: String,
}

/// One test run's result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestResult {
    /// Tests passed.
    pub passed: u32,
    /// Tests failed; every test when the build failed.
    pub failed: u32,
    /// The first failing test, or `build`.
    pub first_fail: Option<String>,
    /// Names of the tests that passed, in order.
    pub passed_names: Vec<String>,
}

impl TaskSet {
    /// Load `<dir>/set.yaml`.
    pub fn load(dir: &Path) -> Result<TaskSet, String> {
        let p = dir.join("set.yaml");
        let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let f: SetFile =
            serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        if f.schema != "task-set.v1" {
            return Err(format!("{}: schema {}", p.display(), f.schema));
        }
        for t in &f.tasks {
            if !dir.join(t).join("task.md").is_file() {
                return Err(format!("task {t} has no task.md"));
            }
        }
        Ok(TaskSet {
            name: f.name,
            version: f.version,
            kind: f.kind,
            dir: dir.to_path_buf(),
            tasks: f.tasks,
        })
    }

    /// The statement every role sees.
    pub fn statement(&self, task: &str) -> Result<String, String> {
        let p = self.dir.join(task).join("task.md");
        fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A probe's key.
    pub fn key(&self, task: &str) -> Result<Key, String> {
        let p = self.dir.join(task).join("key.yaml");
        let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// Copy the starter crate into `work`; returns the editable files
    /// (`src/...`) and their contents.
    pub fn prepare(&self, task: &str, work: &Path) -> Result<BTreeMap<String, String>, String> {
        let starter = self.dir.join(task).join("starter");
        copy_tree(&starter, work)?;
        let mut files = BTreeMap::new();
        collect(&work.join("src"), work, &mut files)?;
        Ok(files)
    }

    /// Run the visible or hidden tests (`which`) in `work`.
    pub fn test(
        &self,
        task: &str,
        work: &Path,
        which: &str,
        timeout: Duration,
    ) -> Result<TestResult, String> {
        let src = self.dir.join(task).join(which).join(format!("{which}.rs"));
        let body = fs::read_to_string(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        fs::create_dir_all(work.join("tests")).map_err(|e| e.to_string())?;
        fs::write(work.join("tests").join(format!("{which}.rs")), &body)
            .map_err(|e| e.to_string())?;
        let child = Command::new("cargo")
            .args([
                "test",
                "--offline",
                "--test",
                which,
                "--",
                "--test-threads=1",
            ])
            .current_dir(work)
            .env("CARGO_TARGET_DIR", work.join("target"))
            .env_remove("RUSTFLAGS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cargo: {e}"))?;
        let out = wait_with_timeout(child, timeout).unwrap_or_default();
        let declared = u32::try_from(body.matches("#[test]").count()).unwrap_or(0);
        Ok(parse_test_output(&out, declared))
    }
}

/// Parse libtest output; with no result line, the build failed and every
/// declared test counts as failed.
pub fn parse_test_output(out: &str, declared: u32) -> TestResult {
    let mut r = TestResult::default();
    let mut saw_result = false;
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("test ")
            && let Some((name, outcome)) = rest.rsplit_once(" ... ")
        {
            match outcome.trim() {
                "ok" => {
                    r.passed += 1;
                    r.passed_names.push(name.trim().to_string());
                }
                o if o.starts_with("FAILED") => {
                    r.failed += 1;
                    if r.first_fail.is_none() {
                        r.first_fail = Some(name.trim().to_string());
                    }
                }
                _ => {}
            }
        }
        if line.starts_with("test result:") {
            saw_result = true;
        }
    }
    if !saw_result {
        // A build failure, a timeout, or a panic that killed the harness.
        let failed = declared.saturating_sub(r.passed).max(1);
        return TestResult {
            passed: r.passed,
            failed,
            first_fail: r.first_fail.or_else(|| Some("build".into())),
            passed_names: r.passed_names,
        };
    }
    r
}

/// Is `path` a file a worker may write: relative, under `src/`, `.rs`, no
/// parent components?
pub fn allowed_path(path: &str) -> bool {
    let p = Path::new(path);
    path.starts_with("src/")
        && path.ends_with(".rs")
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let dst = to.join(e.file_name());
        if e.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&e.path(), &dst)?;
        } else {
            fs::copy(e.path(), &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn collect(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let p = e.path();
        if p.is_dir() {
            collect(&p, root, out)?;
        } else if let Ok(rel) = p.strip_prefix(root) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            out.insert(rel, fs::read_to_string(&p).unwrap_or_default());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_libtest_lines() {
        let out = "running 3 tests\ntest a ... ok\ntest b ... FAILED\ntest c ... ok\n\ntest result: FAILED. 2 passed; 1 failed;";
        assert_eq!(
            parse_test_output(out, 3),
            TestResult {
                passed: 2,
                failed: 1,
                first_fail: Some("b".into()),
                passed_names: vec!["a".into(), "c".into()],
            }
        );
    }

    #[test]
    fn a_build_failure_fails_every_declared_test() {
        assert_eq!(
            parse_test_output("error[E0425]: cannot find value", 5),
            TestResult {
                passed: 0,
                failed: 5,
                first_fail: Some("build".into()),
                passed_names: vec![],
            }
        );
    }

    #[test]
    fn only_source_files_under_src() {
        assert!(allowed_path("src/lib.rs"));
        assert!(allowed_path("src/a/b.rs"));
        assert!(!allowed_path("src/../Cargo.toml"));
        assert!(!allowed_path("tests/hidden.rs"));
        assert!(!allowed_path("/etc/passwd"));
        assert!(!allowed_path("src/lib.txt"));
    }
}
