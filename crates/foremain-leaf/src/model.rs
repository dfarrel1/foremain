//! The two stable contracts (docs/foreleaf.md 2.6), the page manifest,
//! `leaf.manifest.v1`, and the event, `leaf.event.v1`; and the viewer
//! protocol, `leaf.viewer.v1` (2.4). Readers ignore fields they do not know.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The manifest's `schema` value.
pub const MANIFEST_SCHEMA: &str = "leaf.manifest.v1";
/// The event's `schema` value.
pub const EVENT_SCHEMA: &str = "leaf.event.v1";
/// The longest `text` answer, and the default `max_length`.
pub const MAX_TEXT: usize = 4000;

/// A page's manifest: `script#leaf-manifest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(title = "leaf.manifest.v1")]
pub struct Manifest {
    /// Always `leaf.manifest.v1`.
    pub schema: String,
    /// The page's title, the same as its `<title>`.
    pub title: String,
    /// A JSON Schema the data block is checked against; no remote `$ref`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_schema: Option<Value>,
    /// The declared interaction points; none on a read-only page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
    /// The digest of the page this one revises.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// When stores delete the page (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// Origins the page may link to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Labels: the tool, a purpose, a trace id. Never an account, a name or
    /// a host.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub made_by: BTreeMap<String, String>,
}

/// What a control is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Pressed: `true`.
    Button,
    /// On or off.
    Toggle,
    /// One of `options`.
    Choice,
    /// Several of `options`.
    Multi,
    /// Every option, in order.
    Rank,
    /// A string up to `max_length`.
    Text,
    /// A number.
    Number,
    /// An ISO 8601 date.
    Date,
    /// A number between `min` and `max`.
    Range,
    /// Shows only matching rows; sends no event.
    Filter,
    /// The listed controls' values as one object.
    Submit,
}

impl Kind {
    /// The name in a manifest.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Button => "button",
            Kind::Toggle => "toggle",
            Kind::Choice => "choice",
            Kind::Multi => "multi",
            Kind::Rank => "rank",
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Date => "date",
            Kind::Range => "range",
            Kind::Filter => "filter",
            Kind::Submit => "submit",
        }
    }
}

/// One declared control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Control {
    /// Unique on the page: letters, digits, `-` and `_`.
    pub id: String,
    /// What it is.
    pub kind: Kind,
    /// What the person reads beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// For `choice`, `multi` and `rank`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// In a template only: a JSON pointer to an array in the data whose
    /// items (strings, or objects with an `id`) become `options` at build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_from: Option<String>,
    /// Shown only while every named control has the given value (or one of
    /// a list of values).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_if: Option<BTreeMap<String, Value>>,
    /// For `submit`: the controls whose values it sends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<String>,
    /// For `text`: the longest answer, at most 4,000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    /// For `number` and `range`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// For `number` and `range`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// One answer: a line of a page's `events.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(title = "leaf.event.v1")]
pub struct Event {
    /// Always `leaf.event.v1`.
    pub schema: String,
    /// `sha256:<64 hex>` of the page's bytes, stamped by the receiver.
    pub page: String,
    /// The control's id.
    pub control: String,
    /// The control's kind.
    pub kind: Kind,
    /// The new value (docs/foreleaf.md 2.3).
    pub value: Value,
    /// A random id per browser per page, `v:<id>`.
    pub viewer: String,
    /// A random UUID per event; a retried post is stored once.
    pub id: String,
    /// The viewer's clock, RFC 3339.
    pub at: String,
    /// The receiver's per-page counter, from 1.
    pub seq: u64,
}

impl foremain_core::schema::Versioned for Manifest {
    const SCHEMA: &'static str = "leaf-manifest";
    const VERSION: u32 = 1;
}

impl foremain_core::schema::Versioned for Event {
    const SCHEMA: &'static str = "leaf-event";
    const VERSION: u32 = 1;
}

/// A `leaf.viewer.v1` message between a page and the viewer that frames it,
/// sent by `postMessage` (docs/foreleaf.md 2.4). Any program that sends and
/// answers these can show a page and collect its answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "leaf", rename_all = "lowercase")]
#[schemars(title = "leaf.viewer.v1")]
pub enum ViewerMessage {
    /// Viewer to page, once the page has loaded.
    Ready {
        /// The viewer id the page's events carry, `v:<id>`.
        viewer: String,
    },
    /// Page to viewer: one answer for the viewer to deliver.
    Event {
        /// The answer, before the receiver stamps it.
        event: crate::inbox::Incoming,
    },
    /// Viewer to page: what became of the event `id`.
    Result {
        /// The event's id.
        id: String,
        /// True once the receiver stored it.
        stored: bool,
        /// Its seq, when stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
        /// Why it was refused, when it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// True while the viewer retries a delivery that failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retrying: Option<bool>,
    },
}

impl foremain_core::schema::Versioned for ViewerMessage {
    const SCHEMA: &'static str = "leaf-viewer";
    const VERSION: u32 = 1;
}
