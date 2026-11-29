//! `foremain bus import-legacy`: have `abusd` import a clone's version 1
//! per-clone bus file (written by an older `work bus`) into the clone's
//! declared bus.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::env::Env;
use crate::file::write_atomic;
use crate::location::{self, BUS_FILE, Source};

/// What adding a legacy source would do, or did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The bus the file is imported into.
    pub bus: String,
    /// The version 1 file.
    pub source: PathBuf,
    /// The daemon configuration file.
    pub config: PathBuf,
    /// False when the source is already listed.
    pub change: bool,
    /// The configuration text after the change.
    pub new_text: String,
}

/// Plan adding the version 1 file of the clone containing `dir` to
/// `legacy_sources.<bus>` in `abusd.json`. Every other key is kept; keys are
/// written in sorted order with two-space indent, as today's `abus` writes.
pub fn plan(env: &Env, dir: &Path, explicit: Option<&str>, config: Option<&Path>) -> Result<Plan> {
    let (bus, src) = location::resolve_bus(env, dir, explicit)?;
    if !src.declared() {
        bail!(
            "this clone has not declared a bus (bus {bus:?} comes from {}); add `bus: <name>` to {BUS_FILE} or .foremain.yaml first, or pass --bus <name>",
            match src {
                Source::LegacyMarker => location::LEGACY_MARKER,
                _ => "the hash of the main worktree path",
            }
        );
    }
    let source = location::clone_legacy_file(env, dir)?;
    if location::legacy_file(env, &bus)? == source {
        bail!(
            "{} is bus {bus}'s own file; there is nothing to import",
            source.display()
        );
    }
    let config = match config {
        Some(p) => p.to_path_buf(),
        None => env.config_dir()?.join("abusd.json"),
    };
    let raw = fs::read_to_string(&config).with_context(|| {
        format!(
            "read {} (this computer must run abusd with bus {bus} in buses; see foremain bus service install)",
            config.display()
        )
    })?;
    let mut doc: Map<String, Value> =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", config.display()))?;
    let buses: Vec<String> = match doc.get("buses") {
        Some(b) => serde_json::from_value(b.clone())
            .with_context(|| format!("{}: buses", config.display()))?,
        None => vec![],
    };
    if !buses.contains(&bus) {
        bail!(
            "bus {bus} is not in buses in {}; add it there first, so abusd syncs it",
            config.display()
        );
    }
    let mut sources: Map<String, Value> = match doc.get("legacy_sources") {
        Some(s) => serde_json::from_value(s.clone())
            .with_context(|| format!("{}: legacy_sources", config.display()))?,
        None => Map::new(),
    };
    let src_text = source.to_string_lossy().into_owned();
    let list = sources
        .entry(bus.clone())
        .or_insert_with(|| Value::Array(vec![]));
    let Value::Array(items) = list else {
        bail!("{}: legacy_sources.{bus} is not a list", config.display());
    };
    let change = !items.iter().any(|v| v.as_str() == Some(src_text.as_str()));
    if change {
        items.push(Value::String(src_text));
    }
    doc.insert("legacy_sources".into(), Value::Object(sources));
    let mut new_text = serde_json::to_string_pretty(&doc)?;
    new_text.push('\n');
    Ok(Plan {
        bus,
        source,
        config,
        change,
        new_text,
    })
}

/// Write a planned change, keeping the file's mode.
pub fn apply(plan: &Plan) -> Result<()> {
    if !plan.change {
        return Ok(());
    }
    let before = fs::metadata(&plan.config).ok().map(|m| m.permissions());
    write_atomic(&plan.config, plan.new_text.as_bytes())?;
    if let Some(p) = before {
        fs::set_permissions(&plan.config, p)?;
    }
    Ok(())
}
