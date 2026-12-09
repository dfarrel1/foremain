//! A page's inbox (docs/foreleaf.md 2.3, 2.4): `${XDG_STATE_HOME}/foremain/
//! leaf/<hex digest>/events.jsonl`, append-only, beside a copy of the page. The
//! receiver validates every event against the control's declaration and
//! stamps the page digest and `seq`.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::errors::Refusal;
use crate::model::{Control, EVENT_SCHEMA, Event, Kind, MAX_TEXT, Manifest};

/// The largest event, in bytes.
pub const MAX_EVENT: usize = 8 * 1024;
/// The most events a page takes.
pub const MAX_EVENTS: u64 = 10_000;

/// An answer as a viewer or the terminal sends it, before the receiver
/// stamps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Incoming {
    /// The control's id.
    pub control: String,
    /// The control's kind, when the sender names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The value.
    pub value: Value,
    /// `v:<id>`.
    pub viewer: String,
    /// A UUID.
    pub id: String,
    /// The sender's clock.
    pub at: String,
}

/// One page's inbox.
#[derive(Debug, Clone)]
pub struct Inbox {
    /// Its folder.
    pub dir: PathBuf,
    /// `sha256:<hex>`.
    pub digest: String,
    /// The page's manifest.
    pub manifest: Manifest,
}

/// `<state>/leaf`, where `state` is foremAIn's state folder.
pub fn root(state: &Path) -> PathBuf {
    state.join("leaf")
}

impl Inbox {
    /// The inbox of `page` (its bytes), keeping a copy of the page beside it.
    pub fn for_page(state: &Path, bytes: &[u8]) -> Result<Inbox, Refusal> {
        let src = std::str::from_utf8(bytes)
            .map_err(|_| Refusal::new("LEAF-001", None, "the page is not UTF-8"))?;
        let read = crate::page::read(src)?;
        let digest = crate::digest(bytes);
        let dir = root(state).join(&digest["sha256:".len()..]);
        let copy = dir.join("page.html");
        if !copy.exists() {
            fs::create_dir_all(&dir)
                .and_then(|()| fs::write(&copy, bytes))
                .map_err(|e| Refusal::new("LEAF-060", None, format!("{}: {e}", dir.display())))?;
        }
        Ok(Inbox {
            dir,
            digest,
            manifest: read.manifest,
        })
    }

    /// The inbox of the page a digest (or a prefix of 12 or more hex
    /// digits) names, among pages this computer has opened or answered.
    pub fn for_digest(state: &Path, d: &str) -> Result<Inbox, Refusal> {
        let hex = d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase();
        let none = || Refusal::new("LEAF-060", None, format!("no page here has digest {d}"));
        if hex.len() < 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(none());
        }
        let found: Vec<PathBuf> = fs::read_dir(root(state))
            .map_err(|_| none())?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&hex))
            .map(|e| e.path())
            .collect();
        match found.as_slice() {
            [one] => {
                let bytes = fs::read(one.join("page.html")).map_err(|_| none())?;
                Inbox::for_page(state, &bytes)
            }
            [] => Err(none()),
            _ => Err(Refusal::new(
                "LEAF-060",
                None,
                format!("{d} matches {} pages", found.len()),
            )),
        }
    }

    /// The events file.
    pub fn file(&self) -> PathBuf {
        self.dir.join("events.jsonl")
    }

    /// Every stored event, in `seq` order. A torn last line is skipped.
    pub fn events(&self) -> Vec<Event> {
        let text = fs::read_to_string(self.file()).unwrap_or_default();
        text.lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// Validate, stamp and append `ev`; a retried event (same `id`) is
    /// stored once and the stored copy returned.
    pub fn append(&self, ev: &Incoming) -> Result<Event, Refusal> {
        let control = self
            .manifest
            .controls
            .iter()
            .find(|c| c.id == ev.control)
            .ok_or_else(|| {
                Refusal::new(
                    "LEAF-050",
                    None,
                    format!("the page declares no control {:?}", ev.control),
                )
            })?;
        if let Some(k) = ev.kind
            && k != control.kind
        {
            return Err(Refusal::new(
                "LEAF-050",
                None,
                format!(
                    "{:?} is a {}, not a {}",
                    control.id,
                    control.kind.name(),
                    k.name()
                ),
            ));
        }
        check_value(&self.manifest, control, &ev.value)?;
        check_ids(ev)?;
        let mut f = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(self.file())
            .map_err(|e| {
                Refusal::new("LEAF-060", None, format!("{}: {e}", self.file().display()))
            })?;
        f.lock().map_err(|e| {
            Refusal::new(
                "LEAF-060",
                None,
                format!("lock {}: {e}", self.file().display()),
            )
        })?;
        let mut text = String::new();
        let _ = f.read_to_string(&mut text);
        let stored: Vec<Event> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if let Some(e) = stored.iter().find(|e| e.id == ev.id) {
            return Ok(e.clone());
        }
        let seq = stored.last().map_or(0, |e| e.seq) + 1;
        if seq > MAX_EVENTS {
            return Err(Refusal::new(
                "LEAF-051",
                None,
                format!("the page holds {MAX_EVENTS} events"),
            ));
        }
        let e = Event {
            schema: EVENT_SCHEMA.to_owned(),
            page: self.digest.clone(),
            control: control.id.clone(),
            kind: control.kind,
            value: ev.value.clone(),
            viewer: ev.viewer.clone(),
            id: ev.id.clone(),
            at: ev.at.clone(),
            seq,
        };
        let line = serde_json::to_string(&e).expect("event serializes");
        if line.len() > MAX_EVENT {
            return Err(Refusal::new(
                "LEAF-050",
                None,
                format!(
                    "the event is {} bytes; the limit is {MAX_EVENT}",
                    line.len()
                ),
            ));
        }
        if !text.is_empty() && !text.ends_with('\n') {
            let _ = f.write_all(b"\n");
        }
        f.write_all(format!("{line}\n").as_bytes())
            .and_then(|()| f.sync_data())
            .map_err(|e| {
                Refusal::new("LEAF-060", None, format!("{}: {e}", self.file().display()))
            })?;
        Ok(e)
    }

    /// The latest submit with `seq` above `since`, waiting up to `limit`.
    pub fn wait(&self, since: u64, any: bool, limit: Duration) -> Option<Event> {
        let start = Instant::now();
        loop {
            let hit = self
                .events()
                .into_iter()
                .rfind(|e| e.seq > since && (any || e.kind == Kind::Submit));
            if hit.is_some() {
                return hit;
            }
            if start.elapsed() >= limit {
                return None;
            }
            std::thread::sleep(
                Duration::from_millis(50).min(limit.saturating_sub(start.elapsed())),
            );
        }
    }

    /// The highest stored `seq`.
    pub fn last_seq(&self) -> u64 {
        self.events().last().map_or(0, |e| e.seq)
    }
}

fn bad(c: &Control, why: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "LEAF-050",
        None,
        format!("{} {:?}: {why}", c.kind.name(), c.id),
    )
}

/// Check a value against its control's declaration.
#[allow(clippy::many_single_char_names)] // manifest, control, value, array, string
pub fn check_value(m: &Manifest, c: &Control, v: &Value) -> Result<(), Refusal> {
    let option = |x: &Value| x.as_str().is_some_and(|s| c.options.iter().any(|o| o == s));
    let in_range = |n: f64| c.min.is_none_or(|lo| n >= lo) && c.max.is_none_or(|hi| n <= hi);
    match c.kind {
        Kind::Button if *v == Value::Bool(true) => Ok(()),
        Kind::Button => Err(bad(c, "the value is true")),
        Kind::Toggle if v.is_boolean() => Ok(()),
        Kind::Toggle => Err(bad(c, "the value is true or false")),
        Kind::Choice if option(v) => Ok(()),
        Kind::Choice => Err(bad(c, format!("{v} is not one of {:?}", c.options))),
        Kind::Multi | Kind::Rank => {
            let Some(a) = v.as_array() else {
                return Err(bad(c, "the value is a list of options"));
            };
            let mut seen: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            let n = seen.len();
            seen.sort_unstable();
            seen.dedup();
            if !a.iter().all(option) || seen.len() != n {
                return Err(bad(
                    c,
                    format!("every item is a distinct one of {:?}", c.options),
                ));
            }
            if c.kind == Kind::Rank && n != c.options.len() {
                return Err(bad(c, "a rank lists every option once"));
            }
            Ok(())
        }
        Kind::Text => {
            let max = c.max_length.unwrap_or(MAX_TEXT).min(MAX_TEXT);
            match v.as_str() {
                Some(s) if s.chars().count() <= max => Ok(()),
                Some(_) => Err(bad(c, format!("at most {max} characters"))),
                None => Err(bad(c, "the value is a string")),
            }
        }
        Kind::Number | Kind::Range => match v.as_f64() {
            Some(n) if in_range(n) => Ok(()),
            Some(n) => Err(bad(c, format!("{n} is outside {:?} to {:?}", c.min, c.max))),
            None => Err(bad(c, "the value is a number")),
        },
        Kind::Date => match v.as_str() {
            Some(s) if is_date(s) => Ok(()),
            _ => Err(bad(c, "the value is a date, YYYY-MM-DD")),
        },
        Kind::Filter => Err(bad(c, "a filter sends no event")),
        Kind::Submit => {
            let Some(o) = v.as_object() else {
                return Err(bad(
                    c,
                    "the value is an object of the listed controls' values",
                ));
            };
            for (k, x) in o {
                if !c.controls.contains(k) {
                    return Err(bad(c, format!("{k:?} is not one of the controls it sends")));
                }
                let sub = m
                    .controls
                    .iter()
                    .find(|s| &s.id == k)
                    .ok_or_else(|| bad(c, format!("{k:?} is not declared")))?;
                check_value(m, sub, x)?;
            }
            Ok(())
        }
    }
}

pub(crate) fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn check_ids(ev: &Incoming) -> Result<(), Refusal> {
    let v = ev.viewer.strip_prefix("v:").unwrap_or("");
    if v.is_empty()
        || v.len() > 64
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Refusal::new(
            "LEAF-050",
            None,
            "viewer is v: and up to 64 letters, digits, - or _",
        ));
    }
    let id = ev.id.as_bytes();
    let uuid = id.len() == 36
        && id.iter().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    if !uuid {
        return Err(Refusal::new("LEAF-050", None, "id is a UUID"));
    }
    if ev.at.is_empty()
        || ev.at.len() > 40
        || !ev
            .at
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-+.".contains(&b))
    {
        return Err(Refusal::new("LEAF-050", None, "at is an RFC 3339 time"));
    }
    Ok(())
}

/// `events --state`: for each control and viewer, the latest value.
pub fn state(events: &[Event]) -> Vec<Value> {
    let mut latest: BTreeMap<(String, String), &Event> = BTreeMap::new();
    for e in events {
        latest.insert((e.control.clone(), e.viewer.clone()), e);
    }
    latest
        .values()
        .map(|e| {
            let mut m = Map::new();
            m.insert("schema".into(), "leaf.state.v1".into());
            m.insert("control".into(), e.control.clone().into());
            m.insert("viewer".into(), e.viewer.clone().into());
            m.insert("value".into(), e.value.clone());
            m.insert("seq".into(), e.seq.into());
            Value::Object(m)
        })
        .collect()
}

/// Does an event address (`<page digest>/<control>`) match an expression:
/// parts split on `/`, `*` one part, `**` any number of parts.
pub fn matches(expr: &str, address: &str) -> bool {
    fn go(p: &[&str], a: &[&str]) -> bool {
        match (p.first(), a.first()) {
            (None, None) => true,
            (Some(&"**"), _) => go(&p[1..], a) || (!a.is_empty() && go(p, &a[1..])),
            (Some(x), Some(y)) if *x == "*" || x == y => go(&p[1..], &a[1..]),
            _ => false,
        }
    }
    let p: Vec<&str> = expr.split('/').collect();
    let a: Vec<&str> = address.split('/').collect();
    go(&p, &a)
}

/// A UUID v4 from the system's random source.
pub fn uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system's random source");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// The current UTC time, RFC 3339 to the second.
pub fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86400).unwrap_or(0);
    let rem = secs % 86400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Read a file, or stdin for `-`.
pub fn read_arg(path: &str) -> std::io::Result<Vec<u8>> {
    if path == "-" {
        let mut b = Vec::new();
        std::io::stdin().read_to_end(&mut b)?;
        Ok(b)
    } else {
        let mut b = Vec::new();
        File::open(path)?.read_to_end(&mut b)?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_match_expressions() {
        assert!(matches("*/send", "sha256:ab/send"));
        assert!(!matches("*/send", "sha256:ab/notes"));
        assert!(matches("**", "sha256:ab/send"));
        assert!(matches("sha256:ab/**", "sha256:ab/send"));
    }

    #[test]
    fn uuids_and_times_have_their_shapes() {
        assert_eq!(uuid().len(), 36);
        let t = now();
        assert_eq!(t.len(), 20, "{t}");
        assert!(t.ends_with('Z'));
    }
}
