//! A harness's config files as `adapter install|uninstall|status` sees them:
//! a file as read ([`FileState`]), what a step would do to it
//! ([`FileChange`]), what status says about it ([`Status`]), and which files
//! a harness is wired through ([`FileWiring`]). The functions here take files
//! already read and touch no filesystem.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// A file as read: its path and its text, `None` when absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileState {
    /// Where the file is.
    pub path: PathBuf,
    /// Its text; `None` when the file does not exist.
    pub text: Option<String>,
}

/// What a step would do to one file: its text before and after, `None` when
/// absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// Where the file is.
    pub path: PathBuf,
    /// Its text now; `None` when the file does not exist.
    pub before: Option<String>,
    /// Its text after the step; `None` when the step removes it.
    pub after: Option<String>,
}

impl FileChange {
    /// True when the step changes the file.
    pub fn changed(&self) -> bool {
        self.before != self.after
    }
}

/// What `adapter status` says about a harness's wiring: the lines it prints
/// and whether everything is in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The lines to print, in order.
    pub lines: Vec<String>,
    /// True when the wiring is complete.
    pub ok: bool,
}

/// Where `adapter install|uninstall|status` wires a harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Project-level files under a repository's root (the default).
    Project,
    /// The person's own config (`--user`).
    User,
}

impl Scope {
    /// How messages name the scope.
    pub fn name(self) -> &'static str {
        match self {
            Scope::Project => "project-level",
            Scope::User => "user-level",
        }
    }
}

/// What a wired file's path and contents are decided from: the scope, the
/// repository, the home directory, the variables, the command line, and
/// the few filesystem facts a wiring asks for. The command supplies them.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    /// The scope being wired.
    pub scope: Scope,
    /// The repository's root; `None` with `--user`, and in project scope
    /// when the wiring goes ahead without one
    /// ([`FileWiring::without_repository`]).
    pub root: Option<&'a Path>,
    /// The home directory; `None` when `HOME` is unset or empty.
    pub home: Option<&'a Path>,
    /// Looks a variable up.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// An option's value on the command line (`hermes-home`), as given.
    pub arg: &'a dyn Fn(&str) -> Option<String>,
    /// The bus the repository declares; `None` when it declares none or
    /// there is no repository.
    pub declared_bus: &'a dyn Fn() -> Option<String>,
    /// The path with every link resolved; `None` when it does not exist.
    pub canonical: &'a dyn Fn(&Path) -> Option<PathBuf>,
    /// Whether the path is a file.
    pub is_file: &'a dyn Fn(&Path) -> bool,
}

impl std::fmt::Debug for Place<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Place")
            .field("scope", &self.scope)
            .field("root", &self.root)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

impl Place<'_> {
    /// The home directory, or why there is none.
    pub fn home(&self) -> Result<&Path, String> {
        self.home.ok_or_else(|| "HOME is not set".to_owned())
    }

    /// A variable's value; `None` when unset or empty.
    pub fn var(&self, key: &str) -> Option<String> {
        (self.env)(key).filter(|v| !v.is_empty())
    }
}

#[cfg(test)]
impl<'a> Place<'a> {
    /// A place for a test: no options on the command line, no declared
    /// bus, and nothing on disk.
    pub(crate) fn bare(
        scope: Scope,
        root: Option<&'a Path>,
        home: Option<&'a Path>,
        env: &'a dyn Fn(&str) -> Option<String>,
    ) -> Self {
        fn no_arg(_: &str) -> Option<String> {
            None
        }
        fn no_bus() -> Option<String> {
            None
        }
        fn absent(_: &Path) -> Option<PathBuf> {
            None
        }
        fn no_file(_: &Path) -> bool {
            false
        }
        Place {
            scope,
            root,
            home,
            env,
            arg: &no_arg,
            declared_bus: &no_bus,
            canonical: &absent,
            is_file: &no_file,
        }
    }
}

/// What an install or uninstall is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Install; uninstall when false.
    pub install: bool,
    /// `--force-enable`: turn foremAIn's entries back on where the person
    /// turned them off.
    pub force_enable: bool,
    /// The scope being wired.
    pub scope: Scope,
}

/// The change a step makes to a file as read, and a note install prints
/// before the changes (empty for none).
pub type ChangeFn = fn(&FileState, Step, &Place<'_>) -> Result<(FileChange, String), String>;

/// A line said from the wired files as read (in order, an unreadable one as
/// absent) and the place.
pub type NoteFn = fn(&[FileState], &Place<'_>) -> String;

/// One config file a harness's wiring changes.
#[derive(Debug, Clone, Copy)]
pub struct WiredFile {
    /// The scopes the file is wired in.
    pub scopes: &'static [Scope],
    /// Where the file is; the error says what is missing.
    pub path: fn(&Place<'_>) -> Result<PathBuf, String>,
    /// The change a step makes to the file as read, and a note install
    /// prints before the changes (empty for none).
    pub change: ChangeFn,
    /// What status says about the file as read.
    pub status: fn(&FileState, &Place<'_>) -> Status,
    /// Whether status reads a file it cannot read as absent; otherwise the
    /// read error is a failing line.
    pub unreadable_is_absent: bool,
}

/// Why the command refuses, and the fix it says with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    /// Why.
    pub why: &'static str,
    /// The fix.
    pub fix: &'static str,
}

/// Why a change to a config file foremAIn parses is refused.
pub const UNPARSED: Refused = Refused {
    why: "foremAIn changes only files it can parse, and never replaces one",
    fix: "fix or move the file, then re-run",
};

/// What project scope says when no repository is found and `--repo` is not
/// given, for a wiring that goes ahead without its instruction file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WithoutRepository {
    /// The line status says in place of the instruction file's.
    pub status: &'static str,
    /// The line install and uninstall say before the changes.
    pub change: &'static str,
}

/// A harness wired through config files: the files
/// `adapter install|uninstall|status` reads, changes and checks. The command
/// reads and writes them; everything here is decided from files already
/// read.
#[derive(Debug, Clone, Copy)]
pub struct FileWiring {
    /// The files, in the order they are read, changed and reported.
    pub files: &'static [WiredFile],
    /// The instruction file under a repository's root that carries
    /// foremAIn's managed block, after the files, in project scope.
    pub instructions: Option<&'static str>,
    /// Why project scope needs a repository, said when none is found.
    pub needs_repository: &'static str,
    /// The fix said with it.
    pub needs_repository_fix: &'static str,
    /// `Some` when project scope goes ahead without a repository: the files
    /// are wired and the instruction file is left alone. A `--repo` that
    /// names no repository is still refused.
    pub without_repository: Option<WithoutRepository>,
    /// Why a file with no path is refused, for every verb, its path's
    /// error saying what is missing; `None` says the error as a failing
    /// status line and refuses a change with [`FileWiring::refused`].
    pub unplaced: Option<Refused>,
    /// Why a change is refused: a file that cannot be read or changed.
    pub refused: Refused,
    /// Said after `done.` when an install is applied; starts with a
    /// newline.
    pub installed_note: Option<NoteFn>,
    /// The line status ends with.
    pub status_note: Option<NoteFn>,
}

impl FileWiring {
    /// The scopes some file is wired in, project first.
    pub fn scopes(&self) -> Vec<Scope> {
        [Scope::Project, Scope::User]
            .into_iter()
            .filter(|s| self.files.iter().any(|f| f.scopes.contains(s)))
            .collect()
    }

    /// The files wired in `scope`, in order.
    pub fn files_in(&self, scope: Scope) -> impl Iterator<Item = &'static WiredFile> + use<> {
        let files = self.files;
        files.iter().filter(move |f| f.scopes.contains(&scope))
    }
}

/// The change a step makes, with no note.
pub(crate) fn without_note(
    change: Result<FileChange, String>,
) -> Result<(FileChange, String), String> {
    change.map(|c| (c, String::new()))
}

/// `v` as pretty JSON with a trailing newline: how foremAIn writes a config
/// file.
pub fn pretty_json(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

/// `text` parsed as JSON. The error names `path`.
pub fn parse_json(path: &Path, text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON: {e}", path.display()))
}

/// `text` parsed as JSON; blank text is an empty object. The error names
/// `path`.
pub fn parse_json_or_empty(path: &Path, text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    parse_json(path, text)
}

/// The text a JSON config file has after a step that left `doc`: the file's
/// own bytes when `doc` equals what it already held, no file when uninstall
/// left it `empty`, otherwise `doc` as pretty JSON.
pub fn json_after(before: Option<&str>, doc: &Value, install: bool, empty: bool) -> Option<String> {
    let unchanged = before
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == *doc);
    match before {
        Some(b) if unchanged => Some(b.to_owned()),
        _ if !install && empty => None,
        _ => Some(pretty_json(doc)),
    }
}

/// The change install (`merge`) or uninstall (`strip`) makes to a JSON
/// config file, and what `merge` returned. An absent file starts as `{}`; a
/// `merge` error names the file.
pub(crate) fn json_change<T>(
    file: &FileState,
    install: bool,
    merge: impl FnOnce(&mut Value) -> Result<T, String>,
    strip: impl FnOnce(&mut Value),
) -> Result<(FileChange, Option<T>), String> {
    let mut doc = match &file.text {
        Some(t) => parse_json_or_empty(&file.path, t)?,
        None => serde_json::json!({}),
    };
    let merged = if install {
        Some(merge(&mut doc).map_err(|e| format!("{}: {e}", file.path.display()))?)
    } else {
        strip(&mut doc);
        None
    };
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(file.text.as_deref(), &doc, install, empty);
    let change = FileChange {
        path: file.path.clone(),
        before: file.text.clone(),
        after,
    };
    Ok((change, merged))
}

/// The status line of a JSON hooks file read with `parse` (`<path>: N of M
/// events wired`, its parse error, or `<path>: absent`), and the parsed
/// document when there is one.
pub(crate) fn wired_status(
    file: &FileState,
    parse: fn(&Path, &str) -> Result<Value, String>,
    wired: fn(&Value) -> (Vec<&'static str>, Vec<&'static str>),
) -> (Status, Option<Value>) {
    let Some(text) = &file.text else {
        let line = format!("{}: absent", file.path.display());
        return (
            Status {
                lines: vec![line],
                ok: false,
            },
            None,
        );
    };
    match parse(&file.path, text) {
        Ok(doc) => {
            let (have, lack) = wired(&doc);
            let line = format!(
                "{}: {} of {} events wired{}",
                file.path.display(),
                have.len(),
                have.len() + lack.len(),
                if lack.is_empty() {
                    String::new()
                } else {
                    format!(" (missing: {})", lack.join(", "))
                }
            );
            let status = Status {
                lines: vec![line],
                ok: lack.is_empty(),
            };
            (status, Some(doc))
        }
        Err(e) => (
            Status {
                lines: vec![e],
                ok: false,
            },
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_text_is_an_empty_object_and_bad_json_names_the_file() {
        let p = Path::new("/r/x.json");
        assert_eq!(
            parse_json_or_empty(p, " \n").unwrap(),
            serde_json::json!({})
        );
        let e = parse_json_or_empty(p, "{").unwrap_err();
        assert!(e.starts_with("/r/x.json is not valid JSON: "), "{e}");
    }

    #[test]
    fn parse_json_refuses_blank_text_with_the_same_error_shape() {
        let p = Path::new("/r/x.json");
        assert_eq!(
            parse_json(p, "{\"a\":1}").unwrap(),
            serde_json::json!({"a": 1})
        );
        let e = parse_json(p, "").unwrap_err();
        assert!(e.starts_with("/r/x.json is not valid JSON: "), "{e}");
    }

    #[test]
    fn json_after_keeps_equal_bytes_and_drops_an_emptied_file() {
        let doc = serde_json::json!({"a": 1});
        assert_eq!(
            json_after(Some("{ \"a\" :1 }"), &doc, true, false).as_deref(),
            Some("{ \"a\" :1 }")
        );
        assert_eq!(
            json_after(None, &doc, true, false).as_deref(),
            Some("{\n  \"a\": 1\n}\n")
        );
        let empty = serde_json::json!({});
        assert_eq!(json_after(Some("{\"b\":2}"), &empty, false, true), None);
        assert_eq!(
            json_after(Some("{\"b\":2}"), &empty, true, true).as_deref(),
            Some("{}\n")
        );
    }
}
