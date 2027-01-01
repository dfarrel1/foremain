//! `guard.build-placement` (design 30.9) by kind of heavy work: what is
//! refused, the exact line it gives instead, and what must pass.

use foremain_core::guard::build_placement::{Placement, Target, Verdict, check};
use foremain_core::guard::{GuardContext, GuardId};
use regex::Regex;

const REPO: &str = "/srv/u/src/repo";

fn placement() -> Placement {
    Placement {
        machine: "laptop".into(),
        interactive: true,
        heavy: vec![Regex::new(r"\bmake\b").unwrap()],
        light: vec![Regex::new(r"^pytest tests/unit\b").unwrap()],
        targets: vec![Target {
            machine: "build-1".into(),
            load_per_core: None,
            disk_free: None,
            age_min: None,
        }],
    }
}

/// Scripts the commands below name.
fn script(path: &str) -> Option<String> {
    match path {
        "/srv/u/src/repo/train.py" => Some("import os\nimport numpy, torch\n".into()),
        "/srv/u/src/repo/sub/embed.py" => Some("from transformers import pipeline\n".into()),
        "/srv/u/src/repo/shots.mjs" => Some("import { chromium } from 'playwright'\n".into()),
        "/srv/u/src/repo/tidy.py" => Some("# no torch here\nimport json\n".into()),
        _ => None,
    }
}

fn verdict_in(cwd: &str, cmd: &str) -> Verdict {
    let mut c = GuardContext::new(cwd);
    c.home = Some("/srv/u".into());
    check(cmd, &foremain_shell::parse(cmd), &placement(), &c, &script)
}

fn refusal_in(cwd: &str, cmd: &str) -> Option<String> {
    verdict_in(cwd, cmd).refusal.map(|r| {
        assert_eq!(r.guard, GuardId::BuildPlacement);
        r.text
    })
}

/// The line the refusal gives: the indented one after "Run this instead:".
fn instead(cmd: &str) -> String {
    let t = refusal_in(REPO, cmd).unwrap_or_else(|| panic!("not refused: {cmd}"));
    let (_, rest) = t.split_once("Run this instead:\n  ").unwrap();
    rest.split_once("\n(").unwrap().0.to_owned()
}

#[test]
fn everyday_commands_pass() {
    for c in [
        "git status",
        "git commit -m 'cargo test passes, ffmpeg next'",
        "git grep -n torch",
        "cp -R a b",
        "ls -la ~",
        "node -e 'console.log(1+1)'",
        "node -p \"require('./package.json').version\"",
        "node --check server.js",
        "node server.js",
        "afplay done.wav",
        "open picture.png",
        "ffprobe -v error clip.mp4",
        "ffmpeg -hide_banner -i clip.mp4",
        "ffmpeg -hide_banner -encoders",
        "ffmpeg -f avfoundation -i ':0' -t 5 mic.wav",
        "magick identify a.png",
        "python3 tidy.py",
        "python3 -c 'print(1)'",
        "python3 -m json.tool a.json",
        "npm install",
        "npm run lint",
        "npm run dev",
        "npx vite",
        "webpack serve",
        "go vet ./...",
        "rg -n torch src",
        "grep -rn pattern .",
        "find . -name '*.rs'",
        "find ~ -maxdepth 1 -name '.z*'",
        "echo cargo test",
        "which ffmpeg blender",
        "cargo fmt --all",
        "cargo tree",
        "cat log | grep -r x",
        "open -a 'Google Chrome' https://example.org",
    ] {
        assert_eq!(verdict_in(REPO, c), Verdict::default(), "{c}");
    }
    // Reading stdin in the home folder is no search of it.
    assert_eq!(refusal_in("/srv/u", "ps aux | rg node"), None);
}

#[test]
fn version_help_jobs_ssh_and_light_patterns_pass() {
    for c in [
        "cargo --version",
        "cargo test --help",
        "ffmpeg -version",
        "ffmpeg -h",
        "blender --background --version",
        "pytest -V",
        "npx vitest --version",
        "foremain job run --any -- cargo test",
        "~/bin/foremain job run --any -- sh -c 'make all'",
        "ssh build-1 'cargo test && ffmpeg -i a b'",
        "ssh build-1 make all",
        "pytest tests/unit -q",
        "FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='no network' ffmpeg -i a b",
    ] {
        assert_eq!(refusal_in(REPO, c), None, "{c}");
    }
    // After `--` the flag belongs to the tests, and cargo still compiles.
    assert!(refusal_in(REPO, "cargo test -- --help").is_some());
}

#[test]
fn each_heavy_kind_is_refused() {
    for c in [
        // Test suites.
        "cargo --color always t",
        "cargo --manifest-path a/Cargo.toml build",
        "pytest -q",
        "python3 -m pytest tests",
        "uv run --with x pytest",
        "poetry run pytest",
        "npm test",
        "npm run test:unit",
        "pnpm --filter web test",
        "yarn test",
        "bun test",
        "npx jest",
        "npx --yes vitest run",
        "node --test",
        "go test ./...",
        "./node_modules/.bin/mocha",
        // Bundlers and app builds.
        "npm run build",
        "npx vite build",
        "webpack --mode production",
        "next build",
        "./gradlew assembleRelease",
        "./gradlew :app:bundleRelease",
        "flutter build apk",
        "cmake --build out",
        // Video, pictures, sound.
        "ffmpeg -i a.mp4 b.webm",
        "/opt/homebrew/bin/ffmpeg -y -i a.mp4 b.webm",
        "/Applications/Blender.app/Contents/MacOS/Blender -b s.blend -a",
        "magick a.png -resize 50% b.png",
        "sox a.wav b.wav reverb",
        // Headless browsers.
        "'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' --headless=new --screenshot x",
        "npx playwright test",
        "node shots.mjs",
        // Python with torch.
        "python3 train.py --epochs 3",
        "cd sub && python embed.py",
        "python3 -c 'import torch; print(torch.ones(3))'",
        "torchrun train.py",
        "python3 - <<'X'\nimport torch\nX",
        // Behind wrappers and in strings.
        "caffeinate -i ffmpeg -i a b",
        "bash -c 'cargo test'",
        "git pull && npm test && git push",
    ] {
        assert!(refusal_in(REPO, c).is_some(), "not refused: {c}");
    }
}

#[test]
fn the_line_to_use_keeps_the_command_and_quotes_what_needs_it() {
    for (c, want) in [
        ("cargo test", "foremain job run --any -- cargo test"),
        (
            "pytest -k 'a and b'",
            "foremain job run --any -- pytest -k 'a and b'",
        ),
        // Only the heavy part moves: folders, git, pipes and output stay.
        (
            "cd web && npm test 2>&1 | tail -5 && git push",
            "cd web && foremain job run --any -- npm test 2>&1 | tail -5 && git push",
        ),
        (
            "cargo build && cargo test",
            "foremain job run --any -- cargo build && foremain job run --any -- cargo test",
        ),
        (
            "caffeinate -i ffmpeg -i a b",
            "caffeinate -i foremain job run --any -- ffmpeg -i a b",
        ),
        (
            "env A=1 cargo test",
            "foremain job run --any -- env A=1 cargo test",
        ),
        (
            "bash -c 'cargo test'",
            "foremain job run --any -- bash -c 'cargo test'",
        ),
        // An assignment, an expansion, a loop or input needs a shell there.
        (
            "RUST_LOG=debug cargo test -- 'a b'",
            r"foremain job run --any -- sh -c 'RUST_LOG=debug cargo test -- '\''a b'\'''",
        ),
        (
            "cd web && for f in *.mp4; do ffmpeg -i \"$f\" \"$f.webm\"; done",
            "cd web && foremain job run --any -- sh -c 'for f in *.mp4; do ffmpeg -i \"$f\" \"$f.webm\"; done'",
        ),
        (
            "export A=1; cargo test",
            "foremain job run --any -- sh -c 'export A=1; cargo test'",
        ),
        (
            "cat list | python3 train.py",
            "foremain job run --any -- sh -c 'cat list | python3 train.py'",
        ),
        (
            "ffmpeg -i - out.wav < in.wav",
            "foremain job run --any -- sh -c 'ffmpeg -i - out.wav < in.wav'",
        ),
        (
            "set -o pipefail; cargo test \"$X\" | cat",
            "foremain job run --any -- bash -c 'set -o pipefail; cargo test \"$X\" | cat'",
        ),
    ] {
        assert_eq!(instead(c), want, "{c}");
        assert_eq!(
            refusal_in(REPO, want),
            None,
            "the line itself passes: {want}"
        );
    }
}

#[test]
fn a_search_of_the_whole_home_folder_is_refused_with_a_narrower_one() {
    for (cwd, c) in [
        (REPO, "find ~ -name '*.key'"),
        (REPO, "find \"$HOME\" -type f"),
        (REPO, "find / -name x"),
        (REPO, "grep -rn token /srv/u/"),
        (REPO, "rg token ~"),
        (REPO, "cd ~ && rg token"),
        ("/srv/u", "grep -R token ."),
        ("/srv/u", "fd pdf"),
        ("/srv/u", "find . -name x"),
    ] {
        let t = refusal_in(cwd, c).unwrap_or_else(|| panic!("not refused: {c}"));
        assert!(
            t.contains("cd <folder> && foremain job run --any -- "),
            "{t}"
        );
    }
    let t = refusal_in(REPO, "find ~ -name '*.key'").unwrap();
    assert!(t.contains("\n  find <folder> -name '*.key'\n"), "{t}");
    assert!(t.contains("-- find . -name '*.key'\n"), "{t}");
    for c in [
        "grep -rn / src",
        "find ~/src/repo -name x",
        "rg token ~/src",
    ] {
        assert_eq!(refusal_in(REPO, c), None, "{c}");
    }
}

#[test]
fn a_mac_only_build_passes_with_one_line_and_an_override_is_reported() {
    let v = verdict_in(REPO, "xcodebuild -scheme App build | tail -3");
    assert_eq!(v.refusal, None);
    assert_eq!(v.notes.len(), 1);
    assert!(v.notes[0].contains("only a Mac can do it"), "{:?}", v.notes);
    assert!(!v.notes[0].contains('\n'));
    assert_eq!(verdict_in(REPO, "xcodebuild -version"), Verdict::default());
    assert_eq!(verdict_in(REPO, "flutter build ipa").notes.len(), 1);

    let v = verdict_in(
        REPO,
        "FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='no network' cargo test",
    );
    assert_eq!(v.refusal, None);
    assert_eq!(v.overrides.len(), 1);
    assert_eq!(v.overrides[0].what, "cargo test");
    assert_eq!(v.overrides[0].reason, "no network");
}
