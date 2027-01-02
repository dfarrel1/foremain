//! Versioned formats (design 12): every format foremAIn writes names its
//! schema and version once, here. The file `schemas/<name>.v<version>.json`
//! and the `schema_version` a writer stamps both come from [`Versioned`], so
//! they cannot disagree; `cargo xtask schemas --check --base <dir>` refuses a
//! change that breaks a published version without moving to a new one.

use crate::{
    ask, bus, closeout, config_scan, continuity, converge, doctor, drive, lens, loops, map, marker,
    peripheral, personal, recover, session,
};
use crate::{fleet, fun, runtime_priors, session_view, team, track, user_config};

/// A format with a published JSON Schema.
pub trait Versioned {
    /// The schema's name (`session`, `marker`).
    const SCHEMA: &'static str;
    /// Its version. A breaking change moves to the next one.
    const VERSION: u32;

    /// `schemas/` file name: `<name>.v<version>.json`.
    fn file_name() -> String {
        format!("{}.v{}.json", Self::SCHEMA, Self::VERSION)
    }
}

macro_rules! versioned {
    ($($t:ty => $name:literal, $v:expr;)*) => {
        $(impl Versioned for $t {
            const SCHEMA: &'static str = $name;
            const VERSION: u32 = $v;
        })*

        /// The name of every [`Versioned`] format.
        pub const SCHEMAS: &[&str] = &[$($name),*];
    };
}

versioned! {
    ask::Ask => "ask", ask::SCHEMA_VERSION;
    bus::Envelope => "bus-envelope", 1;
    bus::Event => "bus-event", 2;
    closeout::CloseoutReport => "closeout-report", closeout::REPORT_SCHEMA_VERSION;
    config_scan::Finding => "scan-finding", 1;
    continuity::Entry => "continuity-entry", continuity::SCHEMA_VERSION;
    converge::ConvergeConfig => "converge-config", 1;
    converge::ConvergeState => "converge-state", 1;
    converge::MachineFile => "desired-state-machine", 1;
    converge::StateFile => "desired-state", 1;
    drive::GrantFile => "drive-grants", drive::SCHEMA_VERSION;
    drive::Request => "drive-request", drive::SCHEMA_VERSION;
    doctor::DoctorReport => "doctor-report", doctor::REPORT_SCHEMA_VERSION;
    fleet::Lease => "fleet-lease", fleet::LEASE_SCHEMA_VERSION;
    fleet::MachineFile => "fleet-machine", fleet::MACHINE_SCHEMA_VERSION;
    fleet::Move => "fleet-move", fleet::MOVE_SCHEMA_VERSION;
    fleet::Rescue => "fleet-rescue", fleet::RESCUE_SCHEMA_VERSION;
    fun::Pack => "pack", fun::PACK_SCHEMA_VERSION;
    lens::LensEvent => "lens-event", lens::EVENT_SCHEMA_VERSION;
    loops::LoopView => "loop", loops::SCHEMA_VERSION;
    map::WorkMap => "map", map::SCHEMA_VERSION;
    marker::MarkerV2 => "marker", 2;
    peripheral::Fingerprint => "peripheral-fingerprint", peripheral::SCHEMA_VERSION;
    personal::Finding => "no-personal-finding", 1;
    recover::Summary => "session-summary", 1;
    runtime_priors::Catalog => "runtime-priors", runtime_priors::SCHEMA_VERSION;
    session::SessionRecord => "session", session::SCHEMA_VERSION;
    session_view::Snapshot => "top-snapshot", session_view::SCHEMA_VERSION;
    team::TeamDirectory => "team-directory", team::DIRECTORY_SCHEMA_VERSION;
    track::Completed => "track-record-completed", 2;
    track::Track => "track-record", 2;
    user_config::UserConfigFile => "user-config", 1;
}

/// A command's `--json` result that has no schema model yet. Its name and
/// version are named once here, as [`Versioned`] formats are, and
/// [`Output::stamp`] writes them into the result as `schema_version`. A
/// breaking change to one moves its version, as for a [`Versioned`] format.
/// Results that are a JSON array are not listed: a field would change their
/// shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// `foremain ask --json`.
    EffortAsk,
    /// `foremain bus status --json`.
    BusStatus,
    /// `foremain code-claims check --json`.
    CodeClaims,
    /// `foremain lens --json`.
    Lens,
    /// `foremain next-id --json`.
    NextId,
    /// `foremain ci no-personal --json`.
    NoPersonal,
    /// `foremain fleet status --json`.
    FleetStatus,
    /// `foremain hunger --json`.
    Hunger,
    /// `foremain hunt --json`.
    Hunt,
    /// `foremain lane list --json`.
    LaneList,
    /// `foremain lane place --json`.
    LanePlace,
    /// `foremain peripheral fleet --json`.
    PeripheralFleet,
    /// `foremain room list --json`.
    RoomList,
    /// `foremain scratch clean --json`.
    ScratchClean,
    /// `foremain scratch report --json`.
    ScratchReport,
    /// `foremain scratch sweep --json`.
    ScratchSweep,
    /// `foremain serve status --json`.
    ServeStatus,
    /// `foremain status --json`.
    Status,
    /// `foremain status efforts --json`.
    StatusEfforts,
    /// `foremain track status --json`.
    TrackStatus,
    /// `foremain usage --json`.
    Usage,
    /// `foremain usage scan --json`.
    UsageScan,
    /// `foremain waits --json`.
    Waits,
}

impl Output {
    /// Every listed output.
    pub const ALL: [Self; 23] = [
        Self::BusStatus,
        Self::CodeClaims,
        Self::EffortAsk,
        Self::Lens,
        Self::NextId,
        Self::NoPersonal,
        Self::FleetStatus,
        Self::Hunger,
        Self::Hunt,
        Self::LaneList,
        Self::LanePlace,
        Self::PeripheralFleet,
        Self::RoomList,
        Self::ScratchClean,
        Self::ScratchReport,
        Self::ScratchSweep,
        Self::ServeStatus,
        Self::Status,
        Self::StatusEfforts,
        Self::TrackStatus,
        Self::Usage,
        Self::UsageScan,
        Self::Waits,
    ];

    /// The format's name, unique among outputs and [`Versioned`] schemas.
    pub const fn name(self) -> &'static str {
        match self {
            Self::BusStatus => "bus-status",
            Self::CodeClaims => "code-claims",
            Self::EffortAsk => "effort-ask",
            Self::Lens => "lens",
            Self::NextId => "next-id",
            Self::NoPersonal => "no-personal-report",
            Self::FleetStatus => "fleet-status",
            Self::Hunger => "hunger",
            Self::Hunt => "hunt",
            Self::LaneList => "lane-list",
            Self::LanePlace => "lane-place",
            Self::PeripheralFleet => "peripheral-fleet",
            Self::RoomList => "room-list",
            Self::ScratchClean => "scratch-clean",
            Self::ScratchReport => "scratch-report",
            Self::ScratchSweep => "scratch-sweep",
            Self::ServeStatus => "serve-status",
            Self::Status => "status",
            Self::StatusEfforts => "status-efforts",
            Self::TrackStatus => "track-status",
            Self::Usage => "usage",
            Self::Waits => "waits",
            Self::UsageScan => "usage-scan",
        }
    }

    /// Its version. A breaking change moves to the next one.
    pub const fn version(self) -> u32 {
        match self {
            Self::BusStatus
            | Self::CodeClaims
            | Self::EffortAsk
            | Self::Lens
            | Self::NextId
            | Self::NoPersonal
            | Self::FleetStatus
            | Self::Hunger
            | Self::Hunt
            | Self::LaneList
            | Self::LanePlace
            | Self::PeripheralFleet
            | Self::RoomList
            | Self::ScratchClean
            | Self::ScratchReport
            | Self::ScratchSweep
            | Self::ServeStatus
            | Self::Status
            | Self::StatusEfforts
            | Self::TrackStatus
            | Self::Usage
            | Self::Waits
            | Self::UsageScan => 1,
        }
    }

    /// `v` with `schema_version` set to [`Output::version`]. A value that is
    /// not an object is returned unchanged.
    pub fn stamp(self, mut v: serde_json::Value) -> serde_json::Value {
        if let Some(o) = v.as_object_mut() {
            o.insert("schema_version".into(), self.version().into());
        }
        v
    }
}

/// Why a schema change breaks readers or writers of the same version.
/// Compares two JSON Schema documents (the published one first); each
/// returned line names the path and the break. Checked: a property removed,
/// a property newly required, a type narrowed, an enum value removed, and
/// unknown properties newly refused.
pub fn breaking_changes(old: &serde_json::Value, new: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    compare(old, new, "#", &mut out);
    if let (Some(od), Some(nd)) = (defs(old), defs(new)) {
        for (name, o) in od {
            match nd.get(name) {
                Some(n) => compare(o, n, &format!("#/$defs/{name}"), &mut out),
                None if referenced(new, name) => {
                    out.push(format!("#/$defs/{name}: definition removed"));
                }
                None => {}
            }
        }
    }
    out
}

fn defs(v: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    v.get("$defs").and_then(serde_json::Value::as_object)
}

fn referenced(v: &serde_json::Value, name: &str) -> bool {
    v.to_string().contains(&format!("\"#/$defs/{name}\""))
}

fn types(v: &serde_json::Value) -> Option<Vec<String>> {
    match v.get("type")? {
        serde_json::Value::String(s) => Some(vec![s.clone()]),
        serde_json::Value::Array(a) => Some(
            a.iter()
                .filter_map(|t| t.as_str().map(str::to_owned))
                .collect(),
        ),
        _ => None,
    }
}

/// The string values a schema allows: `enum`, or `oneOf` of `const`s.
fn values(v: &serde_json::Value) -> Option<Vec<String>> {
    if let Some(e) = v.get("enum").and_then(serde_json::Value::as_array) {
        return Some(e.iter().map(ToString::to_string).collect());
    }
    let alts = v.get("oneOf").and_then(serde_json::Value::as_array)?;
    alts.iter()
        .map(|a| a.get("const").map(ToString::to_string))
        .collect()
}

fn required(v: &serde_json::Value) -> Vec<&str> {
    v.get("required")
        .and_then(serde_json::Value::as_array)
        .map_or_default(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
}

fn compare(old: &serde_json::Value, new: &serde_json::Value, at: &str, out: &mut Vec<String>) {
    if let (Some(o), Some(n)) = (types(old), types(new)) {
        let lost: Vec<&String> = o.iter().filter(|t| !n.contains(t)).collect();
        if !lost.is_empty() {
            out.push(format!("{at}: type no longer allows {lost:?}"));
        }
    }
    if let (Some(o), Some(n)) = (values(old), values(new)) {
        for v in o.iter().filter(|v| !n.contains(v)) {
            out.push(format!("{at}: value {v} removed"));
        }
    }
    let open = |v: &serde_json::Value| v.get("additionalProperties") != Some(&false.into());
    if old.get("properties").is_some() && open(old) && !open(new) {
        out.push(format!("{at}: unknown properties are now refused"));
    }
    let old_req = required(old);
    for r in required(new) {
        if !old_req.contains(&r) {
            out.push(format!("{at}: property {r:?} is now required"));
        }
    }
    let (Some(op), np) = (
        old.get("properties").and_then(serde_json::Value::as_object),
        new.get("properties").and_then(serde_json::Value::as_object),
    ) else {
        return;
    };
    for (k, o) in op {
        match np.and_then(|m| m.get(k)) {
            Some(n) => compare(o, n, &format!("{at}/properties/{k}"), out),
            None => out.push(format!("{at}: property {k:?} removed")),
        }
    }
    if let (Some(o), Some(n)) = (old.get("items"), new.get("items")) {
        compare(o, n, &format!("{at}/items"), out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn output_names_are_unique_and_stamped() {
        let mut names: Vec<&str> = SCHEMAS.to_vec();
        names.extend(Output::ALL.iter().map(|o| o.name()));
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n, "a format name is used twice");
        let v = Output::Status.stamp(json!({"lines": []}));
        assert_eq!(v["schema_version"], 1);
        assert_eq!(Output::Status.stamp(json!([1])), json!([1]));
    }

    #[test]
    fn file_names_come_from_the_model() {
        assert_eq!(session::SessionRecord::file_name(), "session.v1.json");
        assert_eq!(marker::MarkerV2::file_name(), "marker.v2.json");
        assert_eq!(track::Track::file_name(), "track-record.v2.json");
    }

    #[test]
    fn additive_changes_are_compatible_and_breaks_are_named() {
        let old = json!({
            "type": "object",
            "properties": {
                "a": {"type": "string"},
                "b": {"type": ["integer", "null"]},
                "k": {"oneOf": [{"const": "x"}, {"const": "y"}]}
            },
            "required": ["a"]
        });
        let added = json!({
            "type": "object",
            "properties": {
                "a": {"type": "string"},
                "b": {"type": ["integer", "null"]},
                "k": {"oneOf": [{"const": "x"}, {"const": "y"}, {"const": "z"}]},
                "c": {"type": "string"}
            },
            "required": ["a"]
        });
        assert_eq!(breaking_changes(&old, &added), Vec::<String>::new());
        let broken = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "a": {"type": "string"},
                "b": {"type": "integer"},
                "k": {"oneOf": [{"const": "x"}]}
            },
            "required": ["a", "b"]
        });
        let b = breaking_changes(&old, &broken);
        assert_eq!(b.len(), 4, "{b:?}");
        assert!(b.iter().any(|l| l.contains("\"b\" is now required")));
        assert!(b.iter().any(|l| l.contains("no longer allows [\"null\"]")));
        assert!(b.iter().any(|l| l.contains("value \"y\" removed")));
        assert!(b.iter().any(|l| l.contains("unknown properties")));
        let removed = json!({"type": "object", "properties": {"a": {"type": "string"}}});
        assert!(
            breaking_changes(&old, &removed)
                .iter()
                .any(|l| l.contains("property \"b\" removed"))
        );
    }
}
