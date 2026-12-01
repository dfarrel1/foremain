//! Notifications of new asks (design 11.4), off by default.
//!
//! Built: ntfy, a self-hosted server or a public topic whose name is 128
//! random bits. The message says "new ask from <session>" and links straight
//! to the ask; the ask's own text is included only with `include_text`.
//! Web Push (VAPID) is designed, not built.
//!
//! A watcher reads the backend's open asks every 15 seconds and sends one
//! notification per ask it has not sent before; the ids sent are kept in
//! `serve/notified.json`, so a restart does not send them again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::server::Backend;

/// How often open asks are read.
pub const EVERY: Duration = Duration::from_secs(15);

/// An ntfy topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ntfy {
    /// `https://<server>/<topic>`.
    pub url: String,
    /// Put the ask's title in the message.
    pub include_text: bool,
}

/// Check an ntfy topic URL: HTTPS (or loopback HTTP), with a topic.
pub fn check_url(url: &str) -> Result<String, String> {
    let u = url.trim();
    let fix = "fix: serve.push.ntfy.url: https://<ntfy server>/<topic>";
    let rest = u
        .strip_prefix("https://")
        .or_else(|| {
            u.strip_prefix("http://")
                .filter(|r| r.starts_with("127.0.0.1") || r.starts_with("localhost"))
        })
        .ok_or_else(|| format!("push: {u:?} is not an HTTPS URL\n{fix}"))?;
    match rest.split_once('/') {
        Some((host, topic)) if !host.is_empty() && !topic.is_empty() && !topic.contains('/') => {
            Ok(u.to_owned())
        }
        _ => Err(format!("push: {u:?} has no topic\n{fix}")),
    }
}

/// One notification: (title, message, link).
pub fn message(ask: &Value, origin: &str, include_text: bool) -> Option<(String, String, String)> {
    let id = ask.get("id")?.as_str()?;
    let s = |k: &str| ask.get(k).and_then(Value::as_str).unwrap_or("");
    let who = [s("session"), s("session_id")]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or("a session");
    let mut body = format!("new ask from {who}");
    if include_text && !s("title").is_empty() {
        body.push_str(": ");
        body.push_str(s("title"));
    }
    Some(("foremAIn".to_owned(), body, format!("{origin}/#ask={id}")))
}

fn notified_path(dir: &Path) -> PathBuf {
    dir.join("notified.json")
}

fn load_notified(dir: &Path) -> BTreeSet<String> {
    std::fs::read(notified_path(dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_notified(dir: &Path, ids: &BTreeSet<String>) {
    if let Ok(text) = serde_json::to_vec(ids) {
        let _ = foremain_sys::fsx::write_atomic(
            &notified_path(dir),
            &text,
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        );
    }
}

/// The asks among `state` that have no notification yet; updates `sent`
/// and forgets ids that are no longer open.
pub fn new_asks(state: &Value, sent: &mut BTreeSet<String>) -> Vec<Value> {
    let asks: Vec<Value> = state
        .get("asks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let open: BTreeSet<String> = asks
        .iter()
        .filter_map(|a| a.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    sent.retain(|id| open.contains(id));
    asks.into_iter()
        .filter(|a| {
            a.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| sent.insert(id.to_owned()))
        })
        .collect()
}

/// Watch for new asks on a thread, sending one notification each.
pub fn spawn(n: Ntfy, origin: String, dir: PathBuf, backend: Arc<dyn Backend>) {
    std::thread::spawn(move || {
        let mut sent = load_notified(&dir);
        loop {
            let state = backend.state();
            let fresh = new_asks(&state, &mut sent);
            for a in &fresh {
                if let Some((t, b, link)) = message(a, &origin, n.include_text)
                    && let Err(e) = backend.notify(&n.url, &t, &b, &link)
                {
                    eprintln!("foremain serve: {e}");
                }
            }
            if !fresh.is_empty() || state.get("asks").is_some() {
                save_notified(&dir, &sent);
            }
            std::thread::sleep(EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn urls_must_be_https_with_a_topic() {
        assert!(check_url("https://ntfy.example.com/abc123").is_ok());
        assert!(check_url("http://127.0.0.1:8080/t").is_ok());
        assert!(check_url("http://ntfy.example.com/t").is_err());
        assert!(check_url("https://ntfy.example.com/").is_err());
        assert!(check_url("https://ntfy.example.com/a/b").is_err());
    }

    #[test]
    fn each_ask_is_sent_once_and_text_only_on_request() {
        let mut sent = BTreeSet::new();
        let st = json!({"asks": [{"id": "a1", "session": "api", "title": "Ship it?"}]});
        let first = new_asks(&st, &mut sent);
        assert_eq!(first.len(), 1);
        assert_eq!(new_asks(&st, &mut sent).len(), 0, "sent once");
        let (_, body, link) = message(&first[0], "https://host-a.example.com", false).unwrap();
        assert_eq!(body, "new ask from api");
        assert_eq!(link, "https://host-a.example.com/#ask=a1");
        let (_, body, _) = message(&first[0], "https://host-a.example.com", true).unwrap();
        assert_eq!(body, "new ask from api: Ship it?");
        // An answered ask is forgotten, so the set stays small.
        assert_eq!(new_asks(&json!({"asks": []}), &mut sent).len(), 0);
        assert_eq!(sent.len(), 0);
    }
}
