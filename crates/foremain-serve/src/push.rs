//! Notifications of new asks (design 11.4), off by default.
//!
//! Two channels, either or both:
//!
//! - Web Push ([`crate::webpush`]) to every subscription of every paired,
//!   unrevoked phone: the primary channel, which iOS 16.4+ delivers to a
//!   home-screen app and Android to the browser or the app.
//! - ntfy, a self-hosted server or a public topic whose name is 128 random
//!   bits: the fallback where Web Push is unavailable.
//!
//! The message says "new ask from <session>" and links straight to the
//! ask; the ask's own text is included only with `include_text`.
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

/// Which channels new asks go to.
#[derive(Debug, Clone)]
pub struct Push {
    /// An ntfy topic, `https://<server>/<topic>`.
    pub ntfy: Option<String>,
    /// Web Push, with this server's VAPID key.
    pub web: Option<Web>,
    /// Put the ask's title in the message (`notify.include_text`).
    pub include_text: bool,
}

/// Web Push settings.
#[derive(Debug, Clone)]
pub struct Web {
    /// This server's VAPID key (`serve/vapid.json`).
    pub vapid: crate::webpush::Vapid,
    /// Push service hosts accepted beyond [`crate::webpush::PUSH_HOSTS`]
    /// (`serve.push.web.hosts`).
    pub hosts: Vec<String>,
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

/// The Web Push payload the service worker shows: title, body and the
/// link it opens.
pub fn web_payload(title: &str, body: &str, link: &str) -> Vec<u8> {
    serde_json::json!({ "title": title, "body": body, "url": link })
        .to_string()
        .into_bytes()
}

/// Send one round: a notification per ask in `state` not yet in `sent`,
/// on every configured channel. Returns one line per failure.
pub fn round(
    p: &Push,
    origin: &str,
    dir: &Path,
    backend: &dyn Backend,
    state: &Value,
    sent: &mut BTreeSet<String>,
    now: i64,
) -> Vec<String> {
    let mut errors = Vec::new();
    let fresh = new_asks(state, sent);
    if fresh.is_empty() {
        return errors;
    }
    let subs = match &p.web {
        Some(_) => active_subscriptions(dir).unwrap_or_else(|e| {
            errors.push(e);
            Vec::new()
        }),
        None => Vec::new(),
    };
    for a in &fresh {
        let Some((t, b, link)) = message(a, origin, p.include_text) else {
            continue;
        };
        if let Some(url) = &p.ntfy
            && let Err(e) = backend.notify(url, &t, &b, &link)
        {
            errors.push(e);
        }
        if let Some(w) = &p.web {
            let payload = web_payload(&t, &b, &link);
            for s in &subs {
                if let Err(e) = send_web(w, s, &payload, origin, dir, backend, now) {
                    errors.push(e);
                }
            }
        }
    }
    errors
}

/// The subscriptions of paired, unrevoked devices.
fn active_subscriptions(dir: &Path) -> Result<Vec<crate::webpush::Subscription>, String> {
    let devices = crate::devices::Store::new(dir).load()?;
    let active: Vec<String> = devices
        .devices
        .iter()
        .filter(|d| d.revoked.is_none())
        .map(|d| d.id.clone())
        .collect();
    crate::webpush::Subs::new(dir).active(&active)
}

/// Push one payload to one subscription. A push service answering 404 or
/// 410 says the subscription is gone (RFC 8030 section 7.3), so it is
/// dropped.
fn send_web(
    w: &Web,
    s: &crate::webpush::Subscription,
    payload: &[u8],
    origin: &str,
    dir: &Path,
    backend: &dyn Backend,
    now: i64,
) -> Result<(), String> {
    let req = crate::webpush::request(&w.vapid, s, payload, origin, now)?;
    let status = backend.send_push(&req)?;
    match status {
        200..=299 => Ok(()),
        404 | 410 => {
            crate::webpush::Subs::new(dir).remove(&s.endpoint, Some(&s.device))?;
            Err(format!(
                "push: the push service says device {}'s subscription is gone ({status}); dropped it. Turn on notifications again on that phone",
                s.device
            ))
        }
        _ => Err(format!(
            "push: the push service answered {status} for device {}",
            s.device
        )),
    }
}

/// Watch for new asks on a thread, sending one notification each.
pub fn spawn(p: Push, origin: String, dir: PathBuf, backend: Arc<dyn Backend>) {
    std::thread::spawn(move || {
        let mut sent = load_notified(&dir);
        loop {
            let state = backend.state();
            let before = sent.clone();
            for e in round(
                &p,
                &origin,
                &dir,
                backend.as_ref(),
                &state,
                &mut sent,
                crate::unix_now(),
            ) {
                eprintln!("foremain serve: {e}");
            }
            if sent != before {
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
