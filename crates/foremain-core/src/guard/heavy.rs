//! What `guard.build-placement` counts as heavy work (design 30.9): which
//! commands are test suites, builds, media work, headless browsers, Python
//! with a model library, or a search of the whole home folder. Each command
//! is judged by its own words, and for a Python or Node script by the
//! libraries the script imports.

use std::sync::LazyLock;

use regex::Regex;

use super::GuardContext;
use crate::command::{Cwd, SimpleCommand, Word, basename};
use crate::path;

/// Cargo subcommands that compile the workspace, with their short names.
pub const CARGO_HEAVY: [&str; 10] = [
    "build", "b", "test", "t", "check", "c", "clippy", "nextest", "bench", "llvm-cov",
];

/// Cargo's own options that take a separate value.
const CARGO_VALUES: &[&str] = &[
    "--color",
    "--config",
    "--manifest-path",
    "--target-dir",
    "-C",
    "-Z",
];

/// Reads the start of a script by absolute path; `None` when it cannot.
pub type ReadScript<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What one command is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    /// Heavy work a build machine can do.
    Heavy(String),
    /// Heavy work only a Mac can do.
    MacOnly(String),
    /// A recursive search of the whole home folder. `at` is the index of
    /// the word (after wrappers) that names it; `None` when it is the
    /// folder the command runs in.
    HomeSearch { what: String, at: Option<usize> },
}

/// The words a command runs with, after wrappers.
pub(super) fn words(cmd: &SimpleCommand) -> Vec<String> {
    let (_, argv) = cmd.effective();
    argv.iter().map(|w| w.text().to_owned()).collect()
}

/// True for a command that only prints a version or help, runs on another
/// machine (`ssh`), or is already a foremAIn job.
pub(super) fn exempt(words: &[&str]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return true;
    };
    match basename(first) {
        "ssh" => return true,
        "foremain" if rest.iter().find(|w| !w.starts_with('-')) == Some(&"job") => return true,
        _ => {}
    }
    if let [one] = rest
        && ["-h", "-V", "-help", "version", "help"].contains(one)
    {
        return true;
    }
    rest.iter()
        .take_while(|w| **w != "--")
        .any(|w| ["--version", "--help", "-version"].contains(w))
}

/// The first word that is not an option, with what follows it.
/// `values` are the options that take a separate value.
fn operand<'a, 'b>(args: &'b [&'a str], values: &[&str]) -> Option<(&'a str, &'b [&'a str])> {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        if values.contains(w) {
            i += 2;
        } else if w.starts_with('-') || w.starts_with('+') {
            i += 1;
        } else {
            return Some((w, &args[i + 1..]));
        }
    }
    None
}

/// Drop package runners (`npx`, `uv run`, `pnpm exec`) so the tool they
/// start is judged by its own name.
fn without_runner<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    // Each pass drops at least one word, so this ends.
    while let Some((first, rest)) = words.split_first() {
        let (subs, values): (&[&str], &[&str]) = match basename(first) {
            "npx" | "bunx" => (&[], &["-p", "--package"]),
            "arch" => (&[], &[]),
            "npm" | "pnpm" | "yarn" => (
                &["exec", "dlx", "x"],
                &["--filter", "-F", "-C", "--dir", "--prefix", "--cwd"],
            ),
            "bun" => (&["x"], &["--cwd"]),
            "uv" => (&["run"], &["--directory", "--project"]),
            "uvx" => (&[], &["--from", "--with", "-p", "--python"]),
            "poetry" | "pipenv" | "pdm" | "hatch" | "rye" => (&["run"], &["-C", "-P"]),
            "bundle" => (&["exec"], &[]),
            _ => return words,
        };
        let tail = if subs.is_empty() {
            rest
        } else {
            match operand(rest, values) {
                Some((sub, tail)) if subs.contains(&sub) => tail,
                _ => return words,
            }
        };
        let run_values: &[&str] = if basename(first) == "uv" {
            &[
                "--with",
                "--with-requirements",
                "--with-editable",
                "--python",
                "-p",
                "--extra",
                "--group",
                "--package",
                "--env-file",
                "--directory",
                "--project",
            ]
        } else {
            values
        };
        let Some((_, after)) = operand(tail, run_values) else {
            return words;
        };
        words = &tail[tail.len() - after.len() - 1..];
    }
    words
}

/// A script name in `package.json` that tests or builds.
fn heavy_script(name: &str) -> bool {
    ["test", "tests", "build", "bundle", "e2e"].contains(&name.split(':').next().unwrap_or(""))
}

static PY_HEAVY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?m)(?:^|;)[ \t]*(?:from[ \t]+|import[ \t]+(?:[\w. \t]+,[ \t]*)*)(torch|torchvision|torchaudio|transformers|diffusers|tensorflow|jax|whisper|demucs|playwright|selenium|pyppeteer)\b",
    )
    .ok()
});

static JS_HEAVY: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?:\brequire\(|\bfrom|\bimport\(?)\s*['"](puppeteer|puppeteer-core|playwright|playwright-core|playwright-chromium|@playwright/test)['"]"#,
    )
    .ok()
});

/// The heavy library `code` imports.
fn imports(re: &LazyLock<Option<Regex>>, code: &str) -> Option<String> {
    let found = re.as_ref()?.captures(code)?;
    Some(found.get(1)?.as_str().to_owned())
}

/// The absolute folder a command runs in, when the text says.
fn run_dir(cmd: &SimpleCommand, ctx: &GuardContext) -> Option<String> {
    match cmd.run_dir() {
        Cwd::Session => Some(ctx.cwd.clone()),
        Cwd::Path(p) => {
            let p = path::expand_tilde(&p, ctx.home.as_deref())?;
            Some(path::normalize(&path::join(&ctx.cwd, &p)))
        }
        Cwd::Unknown => None,
    }
}

/// Python or Node: judged by the code given, else by the script it runs.
fn interpreter(
    cmd: &SimpleCommand,
    name: &str,
    args: &[&str],
    ctx: &GuardContext,
    read: ReadScript,
) -> Option<String> {
    let python = name != "node";
    let (re, code_flags, values): (_, &[&str], &[&str]) = if python {
        (&PY_HEAVY, &["-c"], &["-W", "-X"])
    } else {
        (
            &JS_HEAVY,
            &["-e", "--eval", "-p", "--print", "-pe"],
            &["-r", "--require", "--import", "--loader", "-C"],
        )
    };
    let mut i = 0;
    while let Some(w) = args.get(i) {
        if code_flags.contains(w) {
            let lib = imports(re, args.get(i + 1)?)?;
            return Some(format!("{name} with {lib}"));
        }
        if python && *w == "-m" {
            let module = args.get(i + 1)?;
            let heavy = [
                "pytest",
                "unittest",
                "tox",
                "nox",
                "torch.distributed.run",
                "torch.distributed.launch",
                "whisper",
                "demucs",
                "PyInstaller",
            ];
            return heavy
                .contains(module)
                .then(|| format!("{name} -m {module}"));
        }
        if !python && *w == "--test" {
            return Some("node --test".to_owned());
        }
        if !python && ["--check", "-c"].contains(w) {
            return None;
        }
        if values.contains(w) {
            i += 2;
        } else if w.starts_with('-') && *w != "-" {
            i += 1;
        } else {
            break;
        }
    }
    let (code, shown) = match args.get(i) {
        Some(file) if *file != "-" => {
            let file = path::expand_tilde(file, ctx.home.as_deref())?;
            let full = if file.starts_with('/') {
                file.clone()
            } else {
                path::join(&run_dir(cmd, ctx)?, &file)
            };
            (read(&path::normalize(&full))?, basename(&file).to_owned())
        }
        _ => (
            cmd.stdin_docs.join("\n"),
            "a script on its input".to_owned(),
        ),
    };
    let lib = imports(re, &code)?;
    Some(format!("{name} running {shown}, which uses {lib}"))
}

/// ffmpeg, except where it only prints what a file or itself holds, or uses
/// this machine's own microphone, camera, screen or speakers.
fn ffmpeg(args: &[&str]) -> bool {
    let local = ["avfoundation", "audiotoolbox"];
    if args.iter().any(|a| local.contains(a)) {
        return false;
    }
    let mut i = 0;
    let mut other = false;
    while let Some(a) = args.get(i) {
        match *a {
            "-i" | "-v" | "-loglevel" => i += 1,
            "-hide_banner" => {}
            "-L" | "-formats" | "-codecs" | "-encoders" | "-decoders" | "-filters" | "-devices"
            | "-protocols" | "-pix_fmts" | "-layouts" | "-bsfs" | "-muxers" | "-demuxers"
            | "-hwaccels" | "-buildconf" | "-h" => return false,
            _ => other = true,
        }
        i += 1;
    }
    other
}

/// True when `word`, in a command run in `dir`, is the home folder or a
/// folder above it.
fn covers_home(word: &str, dir: Option<&str>, home: &str) -> bool {
    let w = word.trim_matches('"');
    let w = w
        .strip_prefix("$HOME")
        .or_else(|| w.strip_prefix("${HOME}"))
        .map_or_else(|| w.to_owned(), |rest| format!("~{rest}"));
    let Some(p) = path::expand_tilde(&w, Some(home)) else {
        return false;
    };
    let full = match (p.starts_with('/'), dir) {
        (true, _) => p,
        (false, Some(d)) => path::join(d, &p),
        (false, None) => return false,
    };
    path::is_within(&path::normalize(home), &path::normalize(&full))
}

/// A depth limit of one or two levels.
fn shallow(args: &[&str]) -> bool {
    let flags = ["-maxdepth", "--max-depth", "--maxdepth", "-d"];
    args.iter().enumerate().any(|(i, a)| {
        let value = match a.split_once('=') {
            Some((f, v)) if flags.contains(&f) => Some(v),
            _ if flags.contains(a) => args.get(i + 1).copied(),
            _ => None,
        };
        value.is_some_and(|v| ["0", "1", "2"].contains(&v))
    })
}

/// `find`, or a recursive `grep`, `rg`, `ag`, `ack` or `fd`, over the whole
/// home folder.
fn home_search(
    cmd: &SimpleCommand,
    words: &[&str],
    ctx: &GuardContext,
    has_input: bool,
) -> Option<Kind> {
    let (first, args) = words.split_first()?;
    let name = basename(first);
    let short = |c: char| {
        args.iter()
            .any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(c))
    };
    let pattern_first = match name {
        "find" | "gfind" => false,
        "grep" | "egrep" | "fgrep" | "ggrep" => {
            let long = ["--recursive", "--dereference-recursive"];
            if !(short('r') || short('R') || args.iter().any(|a| long.contains(a))) {
                return None;
            }
            true
        }
        "rg" | "ag" | "ack" | "fd" => true,
        _ => return None,
    };
    if shallow(args) {
        return None;
    }
    let home = ctx.home.as_deref()?;
    let dir = run_dir(cmd, ctx);
    let mut named_pattern = args.iter().any(|a| {
        ["-e", "--regexp", "-f", "--file", "--files"].contains(a) || a.starts_with("--regexp=")
    });
    let mut folders = Vec::new();
    for (i, a) in args.iter().enumerate() {
        if name.ends_with("find") {
            if ["-H", "-L", "-P"].contains(a) {
                continue;
            }
            if a.starts_with(['-', '(', '!', '\\']) {
                break;
            }
        } else if a.starts_with('-') {
            continue;
        } else if pattern_first && !named_pattern {
            named_pattern = true;
            continue;
        }
        folders.push((i + 1, *a));
    }
    let what = format!("{name} over the whole home folder");
    if folders.is_empty() {
        // With no folder named, a search reads its input when it has one.
        let here = !has_input && dir.is_some_and(|d| covers_home(".", Some(&d), home));
        return here.then_some(Kind::HomeSearch { what, at: None });
    }
    folders
        .into_iter()
        .find(|(_, f)| covers_home(f, dir.as_deref(), home))
        .map(|(at, _)| Kind::HomeSearch { what, at: Some(at) })
}

/// A package manager running a script that tests or builds.
fn package_script(name: &str, args: &[&str]) -> Option<Kind> {
    let values = [
        "--filter",
        "-F",
        "-C",
        "--dir",
        "--prefix",
        "--cwd",
        "--workspace",
    ];
    let (s, rest) = operand(args, &values)?;
    let script = match s {
        "run" | "run-script" => operand(rest, &values)?.0,
        "t" => "test",
        s => s,
    };
    heavy_script(script).then(|| Kind::Heavy(format!("{name} {script}")))
}

/// Flutter: its iOS and macOS builds need a Mac.
fn flutter(args: &[&str]) -> Option<Kind> {
    match operand(args, &["-d", "--device-id"])? {
        ("build", rest) => {
            let target = operand(rest, &[]).map_or("", |(t, _)| t);
            let what = format!("flutter build {target}");
            let mac = ["ios", "ipa", "macos", "ios-framework", "macos-framework"];
            Some(if mac.contains(&target) {
                Kind::MacOnly(what)
            } else {
                Kind::Heavy(what)
            })
        }
        ("test", _) => Some(Kind::Heavy("flutter test".to_owned())),
        _ => None,
    }
}

/// Judge one command. `has_input` is true when something may be piped or
/// redirected into it.
pub(super) fn kind(
    cmd: &SimpleCommand,
    words: &[&str],
    ctx: &GuardContext,
    has_input: bool,
    read: ReadScript,
) -> Option<Kind> {
    if let Some(k) = home_search(cmd, words, ctx, has_input) {
        return Some(k);
    }
    let words = without_runner(words);
    if exempt(words) {
        return None;
    }
    let (first, args) = words.split_first()?;
    let name = basename(first);
    let sub = operand(args, &[]).map(|(s, _)| s);
    let has = |list: &[&str]| args.iter().any(|a| list.contains(a));
    let when = |yes: bool| yes.then(|| Kind::Heavy(name.to_owned()));
    let with_sub = |list: &[&str]| {
        sub.filter(|s| list.contains(s))
            .map(|s| Kind::Heavy(format!("{name} {s}")))
    };

    if args.iter().any(|a| a.starts_with("--headless")) || name == "chrome-headless-shell" {
        return Some(Kind::Heavy(format!("{name}, a headless browser run")));
    }
    if name.starts_with("python") || name == "pypy3" {
        return interpreter(cmd, name, args, ctx, read).map(Kind::Heavy);
    }
    if std::path::Path::new(name)
        .extension()
        .is_some_and(|e| e == "py")
    {
        return interpreter(cmd, "python", words, ctx, read).map(Kind::Heavy);
    }
    match name {
        "cargo" => operand(args, CARGO_VALUES)
            .filter(|(s, _)| CARGO_HEAVY.contains(s))
            .map(|(s, _)| Kind::Heavy(format!("cargo {s}"))),
        "node" => interpreter(cmd, name, args, ctx, read).map(Kind::Heavy),
        "npm" | "pnpm" | "yarn" | "bun" => package_script(name, args),

        "pytest" | "py.test" | "tox" | "nox" | "jest" | "vitest" | "mocha" | "ctest" | "ninja"
        | "electron-builder" | "pyinstaller" | "torchrun" => when(true),
        "go" | "zig" | "bazel" | "bazelisk" => with_sub(&["build", "test"]),
        "cypress" => with_sub(&["run"]),
        "playwright" => with_sub(&["test", "screenshot", "pdf"]),

        "webpack" | "webpack-cli" => when(!has(&["serve", "watch", "--watch", "-w"])),
        "rollup" | "esbuild" => when(!args.is_empty() && !has(&["--watch", "-w"])),
        "vite" | "next" | "nuxt" | "astro" | "parcel" | "trunk" | "tauri" | "ng" | "remix" => {
            with_sub(&["build"])
        }
        "turbo" | "nx" => args
            .iter()
            .any(|a| heavy_script(a))
            .then(|| Kind::Heavy(name.to_owned())),
        "cmake" => when(has(&["--build"])),
        "mvn" | "mvnw" => with_sub(&["compile", "test", "package", "verify", "install"]),
        "gradle" | "gradlew" => args
            .iter()
            .map(|a| a.rsplit(':').next().unwrap_or(a))
            .find(|t| {
                ["assemble", "build", "bundle", "test", "check"]
                    .iter()
                    .any(|p| t.starts_with(p))
            })
            .map(|t| Kind::Heavy(format!("{name} {t}"))),
        "flutter" => flutter(args),
        "xcodebuild" => when(!has(&[
            "-list",
            "-showsdks",
            "-showBuildSettings",
            "-showdestinations",
        ]))
        .map(|_| Kind::MacOnly(name.to_owned())),

        "ffmpeg" => when(ffmpeg(args)),
        "blender" | "Blender" => when(has(&["-b", "--background"])),
        "magick" | "convert" => when(!args.is_empty() && !has(&["identify"])),
        "mogrify" | "montage" | "HandBrakeCLI" | "x264" | "x265" | "manim" | "whisper"
        | "demucs" => when(!args.is_empty()),
        "sox" => when(!args.is_empty() && !has(&["-d", "--default-device"])),
        "accelerate" => with_sub(&["launch"]),
        _ => None,
    }
}

/// A word another machine's shell must not see unquoted, or this one's must
/// not expand first: `~` names a different home there.
pub(super) fn is_tilde(w: &Word) -> bool {
    w.raw.starts_with('~')
}
