//! Repository tasks, run as `cargo xtask <task>`.
//!
//! - `schemas [--check [--base <dir>]]`: write `schemas/*.json` from
//!   `foremain-core`, or fail when a written schema differs from the models;
//!   with `--base`, also fail when a schema keeps the version of the one in
//!   `<dir>` (the trunk's `schemas/`) but breaks it.
//! - `languages`: fail when a file's extension is not listed in
//!   `docs/languages.md` (design section 6).
//! - `env-vars [--check]`: write the environment variable table in
//!   `docs/install.md` from `foremain_sys::ctx::VARS`, or fail when it differs.
//! - `wasm-check <file>`: fail when a wasm module has imports, has no memory
//!   maximum or a maximum above 256 pages, or is larger than 2 MiB (design 7.1, 16.1).
//! - `fuzz-seeds <dir>`: write the guard parser's fuzz seed corpus (design 7.1).
//! - `vectors --lens <register.tsx> --fun <fun> --deck <name>`: capture the
//!   phase 7 parity vectors by running today's lens and `fun` (design 17).
//! - `team-e2e containers --bin-dir <dir> --image <image>`: the end-to-end
//!   team scenarios with each person's machine in its own container
//!   (`docs/team-e2e.md`).
//! - `team-e2e live --config <file>`: the same scenarios across real
//!   machines with real harness sessions (`docs/team-e2e.md`).
//! - `team-e2e drills --bin-dir <dir> --image <image> --forge-image <image>`:
//!   the pilot's drills (member removal, credential revocation, retention)
//!   between two people in two containers, with a Forgejo in a third
//!   (`docs/team-e2e.md`, design 39.11).
//! - `isolation-e2e --bin-dir <dir> --image <image>`: two OS users in one
//!   container; the second can read none of the first's foremAIn state
//!   (design 39.8).
//! - `service-e2e --bin-dir <dir> --image <image>`: the four generated systemd
//!   user units installed under a real systemd in a container; each is
//!   active, does its job and stops with `Result=success` (refactor plan T4).
//! - `eval-codex [--tag <t>] [--case <name>] [--judge-max-usd <usd>] [--dry-run]`:
//!   run the `evals/` cases through Codex CLI, with and without the skills,
//!   and grade them (design 15.5).
//! - `eval-published`: fail when a published skill eval delta in the README
//!   is below zero (design 15.5, 18.2); the release workflow runs it.
//! - `eval-coverage`: fail when a skill has fewer than three eval cases or no
//!   over-application case (design 15.5).
//! - `harness-check <harness>`: the real harness, signed in as it already is,
//!   with the adapter wired against `--bin-dir`; guard, `top`, bus, asks,
//!   cold start, skills, lens and audit checked (design 17).

mod eval_codex;
mod eval_coverage;
mod eval_published;
mod harness_check;
mod isolation_e2e;
mod seeds;
mod service_e2e;
mod team_e2e;
mod vectors;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use foremain_core::closeout::CloseoutReport;
use foremain_core::converge::{ConvergeConfig, ConvergeState, MachineFile, StateFile};
use foremain_core::doctor::DoctorReport;
use foremain_core::marker::MarkerV2;
use foremain_core::personal::Finding;
use foremain_core::schema::Versioned;
use foremain_core::session::SessionRecord;
use foremain_core::team::TeamDirectory;
use foremain_core::track::{Completed, Track};

const WASM_MAX_BYTES: usize = 2 * 1024 * 1024;
const WASM_MAX_PAGES: u64 = 256;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("xtask lives at crates/xtask")
        .to_path_buf()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = workspace_root();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["schemas"] => schemas(&root, false),
        ["schemas", "--check"] => schemas(&root, true),
        ["schemas", "--check", "--base", base] => {
            schemas(&root, true).and_then(|ok| compat(Path::new(base)).map(|c| format!("{ok}\n{c}")))
        }
        ["languages"] => languages(&root),
        ["errors"] => errors(&root, false),
        ["errors", "--check"] => errors(&root, true),
        ["env-vars"] => env_vars(&root, false),
        ["env-vars", "--check"] => env_vars(&root, true),
        ["leaf-errors"] => leaf_errors(&root, false),
        ["leaf-errors", "--check"] => leaf_errors(&root, true),
        ["leaf-surface"] => leaf_surface(&root, false),
        ["leaf-surface", "--check"] => leaf_surface(&root, true),
        ["wasm-check", file] => wasm_check(Path::new(file)),
        ["wasm-build"] => wasm_build(&root, false),
        ["wasm-build", "--check"] => wasm_build(&root, true),
        ["fuzz-seeds", dir] => fuzz_seeds(Path::new(dir)),
        ["vectors", "--lens", lens, "--fun", fun, "--deck", deck] => vectors::capture(
            Path::new(lens),
            Path::new(fun),
            deck,
            &root,
        ),
        ["team-e2e", "containers", "--bin-dir", bin, "--image", image] => {
            team_e2e::containers(bin, image)
        }
        ["team-e2e", "live", "--config", config] => team_e2e::live(config),
        [
            "team-e2e",
            "drills",
            "--bin-dir",
            bin,
            "--image",
            image,
            "--forge-image",
            forge,
        ] => team_e2e::drills(bin, image, forge),
        ["isolation-e2e", "--bin-dir", bin, "--image", image] => isolation_e2e::run(bin, image),
        ["service-e2e", "--bin-dir", bin, "--image", image] => service_e2e::run(bin, image),
        ["eval-codex", rest @ ..] => eval_codex::main(&root, rest),
        ["eval-published"] => eval_published::main(&root),
        ["eval-coverage"] => eval_coverage::main(&root),
        ["harness-check", rest @ ..] => harness_check::main(&root, rest),
        _ => Err(
            "usage: cargo xtask schemas [--check [--base <dir>]] | languages | errors [--check] | env-vars [--check] | leaf-errors [--check] | leaf-surface [--check] | wasm-check <file.wasm> | wasm-build [--check] | fuzz-seeds <dir> | vectors --lens <register.tsx> --fun <fun> --deck <name> | team-e2e containers --bin-dir <dir> --image <image> | team-e2e live --config <file> | team-e2e drills --bin-dir <dir> --image <image> --forge-image <image> | isolation-e2e --bin-dir <dir> --image <image> | service-e2e --bin-dir <dir> --image <image> | eval-codex [--tag <t>] [--case <name>] [--judge-max-usd <usd>] [--dry-run] | eval-published | eval-coverage | harness-check <harness> [--bin-dir <dir>] [--model <id>] [--out <dir>]"
                .into(),
        ),
    };
    match result {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

/// Write each fuzz seed as its own file in `dir`.
fn fuzz_seeds(dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (i, seed) in seeds::SEEDS.iter().enumerate() {
        let p = dir.join(format!("seed-{i:03}"));
        std::fs::write(&p, seed).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(format!(
        "fuzz-seeds: {} seeds in {}",
        seeds::SEEDS.len(),
        dir.display()
    ))
}

/// One exported schema: its file name (from [`Versioned`]) and pretty JSON.
fn entry<T: Versioned + schemars::JsonSchema>() -> (String, String) {
    let mut text =
        serde_json::to_string_pretty(&schemars::schema_for!(T)).expect("schema serializes");
    text.push('\n');
    (T::file_name(), text)
}

/// Every exported schema: file name and pretty JSON.
fn schema_files() -> BTreeMap<String, String> {
    [
        entry::<foremain_core::ask::Ask>(),
        entry::<foremain_core::bus::Envelope>(),
        entry::<foremain_core::bus::Event>(),
        entry::<foremain_core::lens::LensEvent>(),
        entry::<foremain_core::loops::LoopView>(),
        entry::<CloseoutReport>(),
        entry::<foremain_core::config_scan::Finding>(),
        entry::<foremain_core::continuity::Entry>(),
        entry::<ConvergeConfig>(),
        entry::<ConvergeState>(),
        entry::<MachineFile>(),
        entry::<StateFile>(),
        entry::<foremain_leaf::model::Manifest>(),
        entry::<foremain_leaf::model::Event>(),
        entry::<foremain_leaf::model::ViewerMessage>(),
        entry::<foremain_workgraph::WorkGraph>(),
        entry::<foremain_workgraph::reconcile::Status>(),
        entry::<foremain_workgraph::surprise::Report>(),
        entry::<foremain_workgraph::predict::Snapshot>(),
        entry::<foremain_workgraph::predict::Report>(),
        entry::<foremain_workgraph::predict::Request>(),
        entry::<foremain_workgraph::predict::Response>(),
        entry::<DoctorReport>(),
        entry::<foremain_core::drive::GrantFile>(),
        entry::<foremain_core::drive::Request>(),
        entry::<foremain_core::fleet::Lease>(),
        entry::<foremain_core::fleet::MachineFile>(),
        entry::<foremain_core::fleet::Move>(),
        entry::<foremain_core::fleet::Rescue>(),
        entry::<foremain_core::fun::Pack>(),
        entry::<foremain_core::hunt_log::LogLine>(),
        entry::<foremain_core::hunt_log::SessionLine>(),
        entry::<foremain_core::map::WorkMap>(),
        entry::<MarkerV2>(),
        entry::<Finding>(),
        entry::<foremain_core::peripheral::Fingerprint>(),
        entry::<foremain_core::recover::Summary>(),
        entry::<foremain_core::runtime_priors::Catalog>(),
        entry::<SessionRecord>(),
        entry::<foremain_core::session_view::Snapshot>(),
        entry::<TeamDirectory>(),
        entry::<Completed>(),
        entry::<Track>(),
        entry::<foremain_core::user_config::UserConfigFile>(),
    ]
    .into_iter()
    .collect()
}

/// docs/leaf-errors.md from foreleaf's catalogue (`errors.yaml`).
fn leaf_errors(root: &Path, check: bool) -> Result<String, String> {
    let path = root.join("docs/leaf-errors.md");
    let want = foremain_leaf::errors::markdown();
    if std::fs::read_to_string(&path).ok().as_deref() == Some(want.as_str()) {
        return Ok("leaf-errors: docs/leaf-errors.md is current".to_owned());
    }
    if check {
        return Err("leaf-errors: docs/leaf-errors.md is out of date\nwhy: it is generated from crates/foremain-leaf/errors.yaml (docs/foreleaf.md 2.2)\nfix: cargo xtask leaf-errors, then commit it".to_owned());
    }
    std::fs::write(&path, want).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok("leaf-errors: wrote docs/leaf-errors.md".to_owned())
}

/// docs/commands.md with its leaf row written from foreleaf's verb list,
/// placed after the phone page row when it is not there yet.
fn leaf_surface_text(md: &str) -> Result<String, String> {
    let row = foremain_leaf::verbs::commands_row();
    let mut out: Vec<String> = Vec::new();
    let mut placed = false;
    for line in md.lines() {
        if line.starts_with("| Pages people answer |") {
            if !placed {
                out.push(row.clone());
                placed = true;
            }
            continue;
        }
        out.push(line.to_owned());
        if !placed && line.starts_with("| Phone page") {
            out.push(row.clone());
            placed = true;
        }
    }
    if !placed {
        return Err(
            "leaf-surface: docs/commands.md has neither a \"| Pages people answer |\" row nor a \"| Phone page\" row to put it after".to_owned(),
        );
    }
    let mut s = out.join("\n");
    s.push('\n');
    Ok(s)
}

/// The leaf row of docs/commands.md, from `foremain_leaf::verbs`
/// (docs/foreleaf.md section 3).
fn leaf_surface(root: &Path, check: bool) -> Result<String, String> {
    let path = root.join("docs/commands.md");
    let have = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let want = leaf_surface_text(&have)?;
    if have == want {
        return Ok("leaf-surface: docs/commands.md matches the verb list".to_owned());
    }
    if check {
        return Err("leaf-surface: the leaf row of docs/commands.md differs from the verb list\nwhy: it is generated from crates/foremain-leaf/src/verbs.rs, which the CLI is built from (docs/foreleaf.md 3)\nfix: cargo xtask leaf-surface, then commit it".to_owned());
    }
    std::fs::write(&path, want).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok("leaf-surface: wrote the leaf row of docs/commands.md".to_owned())
}

/// Fail when a generated schema keeps the version (and so the file name) of
/// the one in `base` but is not compatible with it.
fn compat(base: &Path) -> Result<String, String> {
    let mut broken = Vec::new();
    let mut compared = 0;
    for (name, text) in schema_files() {
        let Ok(old) = std::fs::read_to_string(base.join(&name)) else {
            continue;
        };
        compared += 1;
        let parse = |t: &str, what: &str| {
            serde_json::from_str::<serde_json::Value>(t).map_err(|e| format!("{what} {name}: {e}"))
        };
        let (old, new) = (parse(&old, "base")?, parse(&text, "generated")?);
        for b in foremain_core::schema::breaking_changes(&old, &new) {
            broken.push(format!("  {name} {b}"));
        }
    }
    if broken.is_empty() {
        Ok(format!(
            "schemas: {compared} compatible with {}",
            base.display()
        ))
    } else {
        Err(format!(
            "schemas: breaking change under an unchanged version:\n{}\nwhy: readers and writers of a published version must keep working (design 12)\nfix: make the change additive, or move the model to its next version (Versioned::VERSION) and keep reading the old one",
            broken.join("\n")
        ))
    }
}

/// `docs/errors.md`: every exit code and every refusal code, from
/// `foremain_core::refusal`.
fn errors_page() -> String {
    use foremain_core::refusal::{Code, Exit};
    let mut s = String::from(
        "# Exit codes and refusal codes\n\n\
Generated by `cargo xtask errors` from `crates/foremain-core/src/refusal.rs`; \
`cargo xtask errors --check` fails when this page and the code disagree.\n\n\
Every foremAIn command leaves with one of these exit codes.\n\n\
| Exit code | Meaning |\n|---|---|\n",
    );
    for e in Exit::ALL {
        s.push_str(&format!("| {} | {} |\n", e.code(), e.meaning()));
    }
    s.push_str(
        "\nA refusal prints what was refused, why, and the fix:\n\n\
```text\nforemain <command>: <what>\n  why: <why>\n  fix: <fix>\n```\n\n\
Each refusal has one of these codes. A code is never renamed or removed.\n\n\
| Code | Meaning |\n|---|---|\n",
    );
    for c in Code::ALL {
        s.push_str(&format!("| `{}` | {} |\n", c.id(), c.meaning()));
    }
    s
}

fn errors(root: &Path, check: bool) -> Result<String, String> {
    let path = root.join("docs/errors.md");
    let want = errors_page();
    if std::fs::read_to_string(&path).ok().as_deref() == Some(want.as_str()) {
        return Ok("errors: docs/errors.md up to date".into());
    }
    if check {
        return Err("errors: docs/errors.md differs from crates/foremain-core/src/refusal.rs\nfix: cargo xtask errors".into());
    }
    std::fs::write(&path, want).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok("errors: wrote docs/errors.md".into())
}

const ENV_BEGIN: &str = "<!-- BEGIN generated by cargo xtask env-vars -->\n";
const ENV_END: &str = "<!-- END generated by cargo xtask env-vars -->";

/// The generated part of `docs/install.md`: every variable a user sets,
/// from `foremain_sys::ctx::VARS`.
fn env_vars_table() -> String {
    use foremain_sys::ctx::{Use, VARS};
    let mut s = String::from(
        "Generated by `cargo xtask env-vars` from `crates/foremain-sys/src/ctx.rs`; \
`cargo xtask env-vars --check` fails when this table and the code disagree. \
Variables foremAIn only sets for the programs it starts, and the prefixes an agent writes in a command, are left out.\n\n\
| Variable | What for |\n|---|---|\n",
    );
    for (name, how, help) in VARS {
        if matches!(how, Use::Read | Use::ReadSet | Use::Default) {
            s.push_str(&format!("| `{name}` | {} |\n", help.replace('|', "\\|")));
        }
    }
    s
}

/// `docs/install.md` with the text between its env-vars markers replaced
/// by [`env_vars_table`].
fn install_page(have: &str) -> Result<String, String> {
    let missing = || {
        format!(
            "env-vars: docs/install.md has no {} line followed by an {ENV_END} line\nfix: put the two marker lines where the table goes, then cargo xtask env-vars",
            ENV_BEGIN.trim_end()
        )
    };
    let (head, rest) = have.split_once(ENV_BEGIN).ok_or_else(missing)?;
    let (_, tail) = rest.split_once(ENV_END).ok_or_else(missing)?;
    Ok(format!(
        "{head}{ENV_BEGIN}\n{}\n{ENV_END}{tail}",
        env_vars_table()
    ))
}

fn env_vars(root: &Path, check: bool) -> Result<String, String> {
    let path = root.join("docs/install.md");
    let have = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let want = install_page(&have)?;
    if have == want {
        return Ok("env-vars: docs/install.md up to date".into());
    }
    if check {
        return Err("env-vars: docs/install.md differs from crates/foremain-sys/src/ctx.rs\nfix: cargo xtask env-vars".into());
    }
    std::fs::write(&path, want).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok("env-vars: wrote docs/install.md".into())
}

fn schemas(root: &Path, check: bool) -> Result<String, String> {
    let dir = root.join("schemas");
    let files = schema_files();
    let mut stale = Vec::new();
    for (name, text) in &files {
        let path = dir.join(name);
        let current = std::fs::read_to_string(&path).ok();
        if current.as_deref() == Some(text.as_str()) {
            continue;
        }
        if check {
            stale.push(name.clone());
        } else {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if Path::new(&name).extension().is_some_and(|x| x == "json")
                && !files.contains_key(name.as_str())
            {
                stale.push(format!("{name} (no model exports it)"));
            }
        }
    }
    if stale.is_empty() {
        Ok(format!("schemas: {} up to date in schemas/", files.len()))
    } else if check {
        Err(format!(
            "schemas: out of date: {}\nwhy: schemas/ must match the foremain-core models (design 11)\nfix: cargo xtask schemas, then commit schemas/",
            stale.join(", ")
        ))
    } else {
        Err(format!("schemas: remove by hand: {}", stale.join(", ")))
    }
}

/// The backticked entries of the `Extensions` column in `docs/languages.md`.
fn listed(languages_md: &str) -> Vec<String> {
    let mut col = None;
    let mut out = Vec::new();
    for line in languages_md.lines().map(str::trim) {
        if !line.starts_with('|') {
            col = None;
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if let Some(i) = cells.iter().position(|c| *c == "Extensions") {
            col = Some(i);
            continue;
        }
        let Some(i) = col else { continue };
        let Some(cell) = cells.get(i) else { continue };
        out.extend(
            cell.split('`')
                .skip(1)
                .step_by(2)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        );
    }
    out
}

/// The key a file is checked under: its `.extension`, or its whole name when
/// it has none (including dotfiles such as `.gitignore`).
fn language_key(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) if i > 0 => name[i..].to_owned(),
        _ => name.to_owned(),
    }
}

fn unlisted<'a>(files: &'a [String], listed: &[String]) -> Vec<&'a str> {
    files
        .iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            !listed.iter().any(|l| l == name || *l == language_key(f))
        })
        .map(String::as_str)
        .collect()
}

fn git_files(root: &Path) -> Result<Vec<String>, String> {
    let out = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--deduplicate",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-files: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|s| !s.is_empty() && root.join(s).is_file())
        .map(str::to_owned)
        .collect())
}

/// lens's TypeScript: entry and renderers, held to a line budget.
const LENS_HOOKS: &str = "adapters/claude-code/lens/hooks/";
const LENS_MAX_LINES: usize = 400;

/// Lines in the `.ts` and `.tsx` files under [`LENS_HOOKS`].
fn lens_lines(files: &[String], read: &dyn Fn(&str) -> String) -> usize {
    files
        .iter()
        .filter(|f| {
            f.starts_with(LENS_HOOKS)
                && Path::new(f.as_str())
                    .extension()
                    .is_some_and(|x| x == "ts" || x == "tsx")
        })
        .map(|f| read(f).lines().count())
        .sum()
}

fn languages(root: &Path) -> Result<String, String> {
    let md = std::fs::read_to_string(root.join("docs/languages.md"))
        .map_err(|e| format!("docs/languages.md: {e}"))?;
    let listed = listed(&md);
    let files = git_files(root)?;
    let bad = unlisted(&files, &listed);
    let lens = lens_lines(&files, &|f| {
        std::fs::read_to_string(root.join(f)).unwrap_or_default()
    });
    if lens > LENS_MAX_LINES {
        return Err(format!(
            "languages: {lens} TypeScript lines under {LENS_HOOKS}, over the budget of {LENS_MAX_LINES}\nwhy: lens only wires events and draws; its rules live in foremain.wasm (docs/languages.md)\nfix: move the logic into foremain-core and call it through foremain.wasm"
        ));
    }
    if bad.is_empty() {
        Ok(format!(
            "languages: {} files, every extension listed in docs/languages.md",
            files.len()
        ))
    } else {
        Err(format!(
            "languages: not listed in docs/languages.md:\n  {}\nwhy: Rust is the default; another language needs a stated reason (design section 6)\nfix: write it in Rust, or add the extension to docs/languages.md and design section 6 with the reason",
            bad.join("\n  ")
        ))
    }
}

fn leb128(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0;
    loop {
        let b = *bytes.get(*pos)?;
        *pos += 1;
        result |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// Check a wasm module's bytes; returns problems found.
fn wasm_problems(bytes: &[u8]) -> Vec<String> {
    let mut problems = Vec::new();
    if bytes.len() > WASM_MAX_BYTES {
        problems.push(format!(
            "{} bytes exceeds the {WASM_MAX_BYTES}-byte budget",
            bytes.len()
        ));
    }
    if bytes.get(..8) != Some(b"\0asm\x01\0\0\0".as_slice()) {
        problems.push("not a version 1 wasm module".into());
        return problems;
    }
    let mut pos = 8;
    let mut memory_max = None;
    while pos < bytes.len() {
        let id = bytes[pos];
        pos += 1;
        let Some(size) = leb128(bytes, &mut pos).and_then(|s| usize::try_from(s).ok()) else {
            problems.push("malformed section header".into());
            return problems;
        };
        let end = pos.saturating_add(size);
        if end > bytes.len() {
            problems.push("section runs past the end".into());
            return problems;
        }
        match id {
            2 => {
                let mut p = pos;
                let n = leb128(bytes, &mut p).unwrap_or(0);
                if n > 0 {
                    problems.push(format!("{n} imports; the host supplies none"));
                }
            }
            5 => {
                let mut p = pos;
                if leb128(bytes, &mut p) == Some(1) {
                    let flags = bytes.get(p).copied().unwrap_or(0);
                    p += 1;
                    let _min = leb128(bytes, &mut p);
                    memory_max = Some(if flags & 1 == 1 {
                        leb128(bytes, &mut p)
                    } else {
                        None
                    });
                }
            }
            _ => {}
        }
        pos = end;
    }
    match memory_max {
        Some(Some(max)) if max <= WASM_MAX_PAGES => {}
        Some(Some(max)) => problems.push(format!(
            "memory maximum {max} pages exceeds {WASM_MAX_PAGES}"
        )),
        Some(None) => problems.push("memory has no maximum".into()),
        None => problems.push("no single memory section".into()),
    }
    problems
}

fn wasm_check(file: &Path) -> Result<String, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let problems = wasm_problems(&bytes);
    if problems.is_empty() {
        Ok(format!(
            "wasm-check: {} ok ({} bytes, no imports, memory capped)",
            file.display(),
            bytes.len()
        ))
    } else {
        Err(format!(
            "wasm-check: {}:\n  {}\nwhy: the lens mod runtime supplies no imports and caps memory (design 7.1)\nfix: remove the dependency that adds imports or size; keep the link-arg in .cargo/config.toml",
            file.display(),
            problems.join("\n  ")
        ))
    }
}

/// Where the lens plugin carries `foremain.wasm`, and its SHA-256 beside it.
const LENS_WASM: &str = "adapters/claude-code/lens/foremain.wasm";
const LENS_WASM_SHA: &str = "adapters/claude-code/lens/foremain.wasm.sha256";

/// The `.sha256` file for `foremain.wasm`: `sha256sum` output.
fn sha_line(bytes: &[u8]) -> String {
    format!("{}  foremain.wasm\n", vectors::sha256_hex(bytes))
}

/// Why the committed module and its `.sha256` do not match a fresh build.
fn wasm_mismatch(built: &[u8], committed: Option<&[u8]>, sha: Option<&str>) -> Vec<String> {
    let want = sha_line(built);
    let mut out = Vec::new();
    match committed {
        None => out.push(format!("{LENS_WASM} is missing")),
        Some(c) if c != built => out.push(format!(
            "{LENS_WASM} has SHA-256 {}, a build from this tree {}",
            vectors::sha256_hex(c),
            vectors::sha256_hex(built)
        )),
        Some(_) => {}
    }
    if sha != Some(want.as_str()) {
        out.push(format!(
            "{LENS_WASM_SHA} says {:?}, a build from this tree {:?}",
            sha.unwrap_or("nothing").trim_end(),
            want.trim_end()
        ));
    }
    out
}

/// Build `foremain.wasm` reproducibly (source paths remapped, so the bytes do
/// not depend on where the tree or the cargo home is) and write it with its
/// SHA-256 into the lens plugin; with `check`, compare instead of writing.
fn wasm_build(root: &Path, check: bool) -> Result<String, String> {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cargo")))
        .ok_or("neither CARGO_HOME nor HOME is set")?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("target"), PathBuf::from)
        .join("wasm-build");
    let flags = format!(
        "target.wasm32-unknown-unknown.rustflags=[\"--remap-path-prefix={}=/foremain\", \"--remap-path-prefix={}=/cargo\"]",
        root.display(),
        cargo_home.display()
    );
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args([
            "build",
            "-p",
            "foremain-wasm",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .args(["--release", "--locked", "--config", &flags])
        .env("CARGO_TARGET_DIR", &target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .current_dir(root)
        .status()
        .map_err(|e| format!("cargo build: {e}"))?;
    if !status.success() {
        return Err(format!("wasm-build: cargo build failed ({status})"));
    }
    let built_path = target.join("wasm32-unknown-unknown/release/foremain_wasm.wasm");
    let built = std::fs::read(&built_path).map_err(|e| format!("{}: {e}", built_path.display()))?;
    let problems = wasm_problems(&built);
    if !problems.is_empty() {
        return Err(format!("wasm-build: {}", problems.join("; ")));
    }
    if check {
        let committed = std::fs::read(root.join(LENS_WASM)).ok();
        let sha = std::fs::read_to_string(root.join(LENS_WASM_SHA)).ok();
        let bad = wasm_mismatch(&built, committed.as_deref(), sha.as_deref());
        return if bad.is_empty() {
            Ok(format!(
                "wasm-build: {LENS_WASM} matches a build from this tree ({})",
                vectors::sha256_hex(&built)
            ))
        } else {
            Err(format!(
                "wasm-build:\n  {}\nwhy: the lens plugin ships the committed module, so it must be the one this source builds (design 7.1)\nfix: run `cargo xtask wasm-build` and commit both files",
                bad.join("\n  ")
            ))
        };
    }
    std::fs::write(root.join(LENS_WASM), &built).map_err(|e| format!("{LENS_WASM}: {e}"))?;
    std::fs::write(root.join(LENS_WASM_SHA), sha_line(&built))
        .map_err(|e| format!("{LENS_WASM_SHA}: {e}"))?;
    Ok(format!(
        "wasm-build: wrote {LENS_WASM} ({} bytes) and {LENS_WASM_SHA}",
        built.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str = "# Languages\n\n| Language | Extensions | Reason |\n|---|---|---|\n| Rust | `.rs` | default |\n| Data | `.toml`, `.json`, `Cargo.lock`, `.gitignore` | data |\n\nText `.py` outside the table.\n";

    #[test]
    fn listed_reads_only_the_extensions_column() {
        assert_eq!(
            listed(MD),
            vec![".rs", ".toml", ".json", "Cargo.lock", ".gitignore"]
        );
    }

    #[test]
    fn wasm_mismatch_names_each_stale_file() {
        let built = b"\0asm-new".as_slice();
        let sha = sha_line(built);
        assert_eq!(
            wasm_mismatch(built, Some(built), Some(&sha)),
            Vec::<String>::new()
        );
        let bad = wasm_mismatch(built, Some(b"\0asm-old"), Some(&sha));
        assert_eq!(bad.len(), 1);
        assert!(bad[0].contains("foremain.wasm has SHA-256"), "{bad:?}");
        let bad = wasm_mismatch(built, None, None);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(sha.ends_with("  foremain.wasm\n") && sha.len() == 64 + 16);
    }

    #[test]
    fn lens_lines_count_only_lens_typescript() {
        let files: Vec<String> = [
            "adapters/claude-code/lens/hooks/register.tsx",
            "adapters/claude-code/lens/hooks/draw.ts",
            "adapters/claude-code/lens/hooks/hooks.json",
            "adapters/claude-code/lens/tests/lens.test.tsx",
            "adapters/pi/foremain.ts",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(lens_lines(&files, &|_| "a\nb\n".to_owned()), 4);
    }

    #[test]
    fn unlisted_flags_unknown_extensions_and_names() {
        let files: Vec<String> = [
            "src/a.rs",
            "Cargo.lock",
            ".gitignore",
            "x/Cargo.toml",
            "tool.py",
            "Makefile",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(unlisted(&files, &listed(MD)), vec!["tool.py", "Makefile"]);
    }

    #[test]
    fn language_key_handles_dotfiles_and_paths() {
        assert_eq!(language_key("a/b/c.rs"), ".rs");
        assert_eq!(language_key(".gitignore"), ".gitignore");
        assert_eq!(language_key("LICENSE-MIT"), "LICENSE-MIT");
        assert_eq!(language_key("a.b/README"), "README");
    }

    fn module(sections: &[(u8, &[u8])]) -> Vec<u8> {
        let mut m = b"\0asm\x01\0\0\0".to_vec();
        for (id, body) in sections {
            m.push(*id);
            m.push(u8::try_from(body.len()).unwrap());
            m.extend_from_slice(body);
        }
        m
    }

    #[test]
    fn wasm_check_accepts_capped_memory_without_imports() {
        // memory section: 1 memory, flags 1 (has max), min 17, max 256 (0x80 0x02)
        let m = module(&[(5, &[1, 1, 17, 0x80, 0x02])]);
        assert!(wasm_problems(&m).is_empty(), "{:?}", wasm_problems(&m));
    }

    #[test]
    fn wasm_check_refuses_imports_and_uncapped_memory() {
        let m = module(&[(2, &[1, 0, 0, 0]), (5, &[1, 0, 17])]);
        let p = wasm_problems(&m);
        assert!(p.iter().any(|s| s.contains("imports")));
        assert!(p.iter().any(|s| s.contains("no maximum")));
        assert_ne!(wasm_problems(b"nope"), Vec::<String>::new());
    }

    #[test]
    fn schemas_round_trip_in_a_temp_tree() {
        let t = tempfile::tempdir().unwrap();
        assert!(
            schemas(t.path(), true).is_err(),
            "missing schemas are stale"
        );
        schemas(t.path(), false).unwrap();
        schemas(t.path(), true).unwrap();
        std::fs::write(t.path().join("schemas/old.v1.json"), "{}").unwrap();
        assert!(schemas(t.path(), true).unwrap_err().contains("old.v1.json"));
    }

    #[test]
    fn committed_schemas_are_current() {
        schemas(&workspace_root(), true).unwrap();
    }
}
