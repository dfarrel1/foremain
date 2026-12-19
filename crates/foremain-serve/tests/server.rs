//! The phone page's routes and request checks, against a recording backend.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use foremain_serve::devices::Store;
use foremain_serve::push::{Push, Web};
use foremain_serve::server::{Backend, Settings, router};
use foremain_serve::webpush::PushRequest;
use foremain_serve::webpush::Vapid;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://host-a.example.com";

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
    pushes: Mutex<Vec<PushRequest>>,
}

impl Backend for Fake {
    fn efforts(&self) -> Value {
        self.calls.lock().unwrap().push("efforts".into());
        json!({"digest": "d1", "html": "<nav class=\"rail\"></nav>", "at": now()})
    }
    fn ask(&self, question: &str) -> Value {
        self.calls.lock().unwrap().push(format!("ask {question}"));
        json!({"html": "<section class=\"topic\"></section>"})
    }
    fn state(&self) -> Value {
        json!({"sessions": [], "asks": [{"id": "a1", "title": "Ship it?"}], "bus": {"lines": []}, "status": {}})
    }
    fn answer(&self, id: &str, text: &str, by: &str) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("answer {id} {text} {by}"));
        if id == "gone" {
            Err("ask gone is already answered".into())
        } else {
            Ok("answered".into())
        }
    }
    fn dismiss(&self, id: &str, reason: &str, by: &str) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("dismiss {id} {reason} {by}"));
        Ok("dismissed".into())
    }
    fn post(&self, level: &str, msg: &str, to: Option<&str>, by: &str) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("post {level} {msg} {to:?} {by}"));
        Ok("ev1".into())
    }
    fn announce(&self, text: &str, by: &str) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("announce {text} {by}"));
    }
    fn notify(&self, url: &str, _title: &str, body: &str, _click: &str) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("notify {url} {body}"));
        Ok(())
    }
    fn drive_start(
        &self,
        device: &str,
        start: &foremain_serve::server::DriveStart,
    ) -> Result<String, String> {
        self.calls.lock().unwrap().push(format!(
            "drive {device} {} {} {} {}",
            start.brief, start.repo, start.harness, start.account
        ));
        if start.repo == "not-granted" {
            Err("drive: refused (RepoNotGranted)".into())
        } else {
            Ok("started d-1".into())
        }
    }
    fn drive_steer(
        &self,
        device: &str,
        session: &str,
        text: Option<&str>,
    ) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("steer {device} {session} {text:?}"));
        if session == "d-ended" {
            Err("drive: refused (SessionEnded)".into())
        } else {
            Ok(format!("sent to {session}"))
        }
    }
    fn send_push(&self, req: &PushRequest) -> Result<u16, String> {
        self.pushes.lock().unwrap().push(req.clone());
        Ok(if req.endpoint.contains("/gone") {
            410
        } else {
            201
        })
    }
}

fn now() -> i64 {
    1_000_000
}

struct T {
    _tmp: tempfile::TempDir,
    dir: std::path::PathBuf,
    fake: Arc<Fake>,
    app: axum::Router,
    n: Mutex<u32>,
}

impl T {
    fn new() -> T {
        Self::with_push(false)
    }

    fn with_push(web: bool) -> T {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("serve");
        let fake = Arc::new(Fake::default());
        let push = web.then(|| Push {
            ntfy: None,
            web: Some(Web {
                vapid: Vapid::load_or_create(&dir).unwrap(),
                hosts: Vec::new(),
            }),
            include_text: false,
        });
        let settings = Settings {
            listen: "127.0.0.1:0".parse().unwrap(),
            origin: ORIGIN.into(),
            dir: dir.clone(),
            push,
        };
        let app = router(settings, fake.clone(), now);
        T {
            _tmp: tmp,
            dir,
            fake,
            app,
            n: Mutex::new(0),
        }
    }

    fn nonce(&self) -> String {
        let mut n = self.n.lock().unwrap();
        *n += 1;
        format!("nonce-0000000000-{n}")
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, Value, axum::http::HeaderMap) {
        let r = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (r.status(), r.headers().clone());
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            headers,
        )
    }

    fn post(&self, path: &str, key: &str, body: &Value) -> Request<Body> {
        Request::post(path)
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("x-foremain-device", key)
            .header("x-foremain-nonce", self.nonce())
            .header("x-foremain-time", now().to_string())
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    async fn paired(&self) -> String {
        let code = Store::new(&self.dir).new_pairing("phone a", now()).unwrap();
        let (s, v, _) = self
            .send(self.post("/api/pair", "", &json!({"code": code})))
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["key"].as_str().unwrap().to_owned()
    }

    fn calls(&self) -> Vec<String> {
        self.fake.calls.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn shell_is_served_with_strict_headers() {
    let t = T::new();
    let (s, _, h) = t.send(Request::get("/").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("default-src 'self'")
    );
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
    let (s, _, _) = t
        .send(Request::get("/app.js").body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = t
        .send(Request::get("/nope").body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pairing_gives_a_key_once_and_the_key_reads_state() {
    let t = T::new();
    let (s, _, _) = t
        .send(Request::get("/api/state").body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let key = t.paired().await;
    let req = Request::get("/api/state")
        .header("x-foremain-device", &key)
        .body(Body::empty())
        .unwrap();
    let (s, v, _) = t.send(req).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["asks"][0]["id"], "a1");
    assert_eq!(v["device"]["name"], "phone a");
    assert!(
        t.calls()
            .iter()
            .any(|c| c.starts_with("announce paired from phone"))
    );
    let bad = Request::get("/api/state")
        .header("x-foremain-device", "x")
        .body(Body::empty())
        .unwrap();
    assert_eq!(t.send(bad).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn writes_need_origin_fresh_nonce_and_time() {
    let t = T::new();
    let key = t.paired().await;
    let body = json!({"text": "1"});

    let mut r = t.post("/api/asks/a1/answer", &key, &body);
    r.headers_mut()
        .insert("origin", "https://evil.example.com".parse().unwrap());
    assert_eq!(t.send(r).await.0, StatusCode::FORBIDDEN);

    let mut r = t.post("/api/asks/a1/answer", &key, &body);
    r.headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert_eq!(t.send(r).await.0, StatusCode::FORBIDDEN);

    let mut r = t.post("/api/asks/a1/answer", &key, &body);
    r.headers_mut()
        .insert("x-foremain-time", (now() - 61).to_string().parse().unwrap());
    assert_eq!(t.send(r).await.0, StatusCode::FORBIDDEN);

    let r = t.post("/api/asks/a1/answer", &key, &body);
    let replay = Request::post("/api/asks/a1/answer")
        .header("origin", ORIGIN)
        .header("content-type", "application/json")
        .header("x-foremain-device", &key)
        .header("x-foremain-nonce", r.headers()["x-foremain-nonce"].clone())
        .header("x-foremain-time", now().to_string())
        .body(Body::from(body.to_string()))
        .unwrap();
    let (s, v, _) = t.send(r).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        t.send(replay).await.0,
        StatusCode::FORBIDDEN,
        "a nonce works once"
    );

    let calls = t.calls();
    let answers: Vec<_> = calls.iter().filter(|c| c.starts_with("answer")).collect();
    assert_eq!(answers.len(), 1, "{calls:?}");
    assert!(answers[0].starts_with("answer a1 1 phone:"));
    let log = std::fs::read_to_string(t.dir.join("actions.log")).unwrap();
    assert!(log.contains("\"action\":\"answered\""), "{log}");
}

#[tokio::test]
async fn bodies_over_4_kb_and_bad_levels_are_refused() {
    let t = T::new();
    let key = t.paired().await;
    let big = json!({"level": "info", "msg": "x".repeat(5000)});
    assert_eq!(
        t.send(t.post("/api/bus", &key, &big)).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let bad = json!({"level": "error", "msg": "x"});
    assert_eq!(
        t.send(t.post("/api/bus", &key, &bad)).await.0,
        StatusCode::BAD_REQUEST
    );
    let ok = json!({"level": "warn", "msg": "holding main", "to": "session:s1"});
    let (s, v, _) = t.send(t.post("/api/bus", &key, &ok)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(
        t.calls()
            .iter()
            .any(|c| c.starts_with("post warn holding main Some(\"session:s1\") phone:"))
    );
    // A bare session id, as the phone is shown after a drive start, is a
    // session recipient.
    let bare = json!({"level": "info", "msg": "hello", "to": "d-0add4545c888"});
    let (s, v, _) = t.send(t.post("/api/bus", &key, &bare)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(
        t.calls()
            .iter()
            .any(|c| c.starts_with("post info hello Some(\"session:d-0add4545c888\") phone:"))
    );
    // A recipient the bus would refuse is refused here, with the reason.
    let wrong = json!({"level": "info", "msg": "hello", "to": "machine:x"});
    let (s, v, _) = t.send(t.post("/api/bus", &key, &wrong)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("session, track, agent or party"),
        "{v}"
    );
}

#[tokio::test]
async fn revoked_devices_stop_at_once_and_conflicts_are_reported() {
    let t = T::new();
    let key = t.paired().await;
    let (s, v, _) = t
        .send(t.post("/api/asks/gone/answer", &key, &json!({"text": "y"})))
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(v["error"].as_str().unwrap().contains("already answered"));
    let (s, _, _) = t
        .send(t.post("/api/asks/a1/dismiss", &key, &json!({})))
        .await;
    assert_eq!(s, StatusCode::OK);
    Store::new(&t.dir).revoke("phone a", now()).unwrap();
    let (s, _, _) = t
        .send(t.post("/api/asks/a1/dismiss", &key, &json!({})))
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn writes_are_rate_limited_per_device() {
    let t = T::new();
    let key = t.paired().await;
    let mut limited = false;
    for _ in 0..30 {
        let (s, _, _) = t
            .send(t.post("/api/bus", &key, &json!({"level": "info", "msg": "m"})))
            .await;
        if s == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
    }
    assert!(limited);
}

/// A browser's side of RFC 8291: its key pair and auth secret, and the
/// decryption of what the push service would hand it.
struct Browser {
    secret: p256::SecretKey,
    auth: [u8; 16],
}

fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    use hkdf::hmac::{Hmac, KeyInit, Mac};
    let mut m = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(key).unwrap();
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

impl Browser {
    fn new() -> Browser {
        Browser {
            secret: p256::SecretKey::from_slice(&[0x42; 32]).unwrap(),
            auth: [9; 16],
        }
    }

    fn public(&self) -> Vec<u8> {
        use p256::elliptic_curve::sec1::ToSec1Point;
        self.secret
            .public_key()
            .as_affine()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec()
    }

    fn subscription(&self, endpoint: &str) -> Value {
        json!({"endpoint": endpoint, "keys": {"p256dh": b64(&self.public()), "auth": b64(&self.auth)}})
    }

    fn decrypt(&self, body: &[u8]) -> Vec<u8> {
        use aes_gcm::aead::{Aead, KeyInit};
        let (salt, rest) = body.split_at(16);
        assert_eq!(&rest[..4], &4096u32.to_be_bytes());
        let idlen = rest[4] as usize;
        let as_public = &rest[5..5 + idlen];
        let sealed = &rest[5 + idlen..];
        let sender = p256::PublicKey::from_sec1_bytes(as_public).unwrap();
        let ecdh = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), sender.as_affine());
        let prk_key = hmac(&self.auth, &[ecdh.raw_secret_bytes().as_slice()]);
        let ikm = hmac(
            &prk_key,
            &[b"WebPush: info\0", &self.public(), as_public, &[1]],
        );
        let prk = hmac(salt, &[&ikm]);
        let cek = hmac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]]);
        let nonce = hmac(&prk, &[b"Content-Encoding: nonce\0", &[1]]);
        let mut plain = aes_gcm::Aes128Gcm::new_from_slice(&cek[..16])
            .unwrap()
            .decrypt(&aes_gcm::Nonce::try_from(&nonce[..12]).unwrap(), sealed)
            .unwrap();
        assert_eq!(plain.pop(), Some(2), "last-record delimiter");
        plain
    }
}

fn get(path: &str, key: &str) -> Request<Body> {
    Request::get(path)
        .header("x-foremain-device", key)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn web_push_off_says_how_to_turn_it_on() {
    let t = T::new();
    let key = t.paired().await;
    let (s, v, _) = t.send(get("/api/push", &key)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["enabled"], false);
    assert!(v["why"].as_str().unwrap().contains("serve.push.web: true"));
    let sub = Browser::new().subscription("https://fcm.googleapis.com/fcm/send/x");
    let (s, v, _) = t.send(t.post("/api/push/subscribe", &key, &sub)).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
}

#[tokio::test]
#[allow(clippy::many_single_char_names)] // status, value, request, header: the file's test names
async fn a_new_ask_is_pushed_encrypted_to_each_paired_phone() {
    let t = T::with_push(true);
    assert_eq!(
        t.send(Request::get("/api/push").body(Body::empty()).unwrap())
            .await
            .0,
        StatusCode::UNAUTHORIZED,
        "the key is for paired devices"
    );
    let key = t.paired().await;
    let (s, v, _) = t.send(get("/api/push", &key)).await;
    assert_eq!(s, StatusCode::OK);
    let vapid = v["key"].as_str().unwrap().to_owned();

    let phone = Browser::new();
    let endpoint = "https://fcm.googleapis.com/fcm/send/phone-a";
    let (s, v, _) = t
        .send(t.post("/api/push/subscribe", &key, &phone.subscription(endpoint)))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(
        t.calls()
            .iter()
            .any(|c| c.starts_with("announce turned on notifications"))
    );

    // An endpoint inside the private network is refused.
    let (s, v, _) = t
        .send(t.post(
            "/api/push/subscribe",
            &key,
            &phone.subscription("https://10.0.0.5/x"),
        ))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    let push = Push {
        ntfy: None,
        web: Some(Web {
            vapid: Vapid::load_or_create(&t.dir).unwrap(),
            hosts: Vec::new(),
        }),
        include_text: false,
    };
    let state = json!({"asks": [{"id": "a7", "session": "api", "title": "Ship it?"}]});
    let mut sent = std::collections::BTreeSet::new();
    let errors = foremain_serve::push::round(
        &push,
        ORIGIN,
        &t.dir,
        t.fake.as_ref(),
        &state,
        &mut sent,
        now(),
    );
    assert!(errors.is_empty(), "{errors:?}");
    let pushes = t.fake.pushes.lock().unwrap().clone();
    assert_eq!(pushes.len(), 1);
    let r = &pushes[0];
    assert_eq!(r.endpoint, endpoint);
    let h = |k: &str| {
        r.headers
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .unwrap()
    };
    assert_eq!(h("Content-Encoding"), "aes128gcm");
    assert!(h("Authorization").ends_with(&format!(", k={vapid}")));
    let payload: Value = serde_json::from_slice(&phone.decrypt(&r.body)).unwrap();
    assert_eq!(
        payload["body"], "new ask from api",
        "no ask text without include_text"
    );
    assert_eq!(payload["url"], format!("{ORIGIN}/#ask=a7"));

    // Sent once.
    let again = foremain_serve::push::round(
        &push,
        ORIGIN,
        &t.dir,
        t.fake.as_ref(),
        &state,
        &mut sent,
        now(),
    );
    assert_eq!(again, Vec::<String>::new());
    assert_eq!(t.fake.pushes.lock().unwrap().len(), 1);

    // A revoked phone gets nothing more.
    Store::new(&t.dir).revoke("phone a", now()).unwrap();
    let state = json!({"asks": [{"id": "a8", "session": "api"}]});
    foremain_serve::push::round(
        &push,
        ORIGIN,
        &t.dir,
        t.fake.as_ref(),
        &state,
        &mut sent,
        now(),
    );
    assert_eq!(t.fake.pushes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_subscription_the_push_service_calls_gone_is_dropped() {
    let t = T::with_push(true);
    let key = t.paired().await;
    let phone = Browser::new();
    let (s, _, _) = t
        .send(t.post(
            "/api/push/subscribe",
            &key,
            &phone.subscription("https://web.push.apple.com/gone"),
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    let p = Push {
        ntfy: None,
        web: Some(Web {
            vapid: Vapid::load_or_create(&t.dir).unwrap(),
            hosts: Vec::new(),
        }),
        include_text: true,
    };
    let state = json!({"asks": [{"id": "a1", "session": "api", "title": "Ship it?"}]});
    let mut sent = std::collections::BTreeSet::new();
    let errors = foremain_serve::push::round(
        &p,
        ORIGIN,
        &t.dir,
        t.fake.as_ref(),
        &state,
        &mut sent,
        now(),
    );
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("gone (410)"), "{errors:?}");
    let file = foremain_serve::webpush::Subs::new(&t.dir).load().unwrap();
    assert_eq!(file.subscriptions.len(), 0);
    let r = t.fake.pushes.lock().unwrap()[0].clone();
    let payload: Value = serde_json::from_slice(&phone.decrypt(&r.body)).unwrap();
    assert_eq!(payload["body"], "new ask from api: Ship it?");
}

/// Design 42.5: a phone starts a session by naming a saved brief and what
/// its grant allows; the route takes names only, behind the same device
/// key, origin, nonce and time checks as every write.
#[tokio::test]
async fn a_phone_starts_a_session_with_names_only_behind_the_write_checks() {
    let t = T::new();
    let ok = json!({"brief": "fix-tests", "repo": "widgets", "harness": "claude-code", "account": "work"});
    let (s, _, _) = t.send(t.post("/api/drive/start", "not-a-key", &ok)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "an unpaired phone");
    let key = t.paired().await;
    let mut r = t.post("/api/drive/start", &key, &ok);
    r.headers_mut()
        .insert("origin", "https://evil.example.com".parse().unwrap());
    assert_eq!(t.send(r).await.0, StatusCode::FORBIDDEN, "another origin");
    for bad in [
        json!({"brief": "../../.ssh/id", "repo": "widgets", "harness": "claude-code", "account": "work"}),
        json!({"brief": "fix-tests", "repo": "/srv/widgets", "harness": "claude-code", "account": "work"}),
        json!({"brief": "fix-tests", "repo": "widgets", "harness": "claude-code", "account": "-rf"}),
    ] {
        let (s, v, _) = t.send(t.post("/api/drive/start", &key, &bad)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} {v}");
    }
    let text = json!({"brief": "fix-tests", "repo": "widgets", "harness": "claude-code", "account": "work", "text": "do something else"});
    let (s, _, _) = t.send(t.post("/api/drive/start", &key, &text)).await;
    assert!(s.is_client_error(), "a phone cannot send brief text: {s}");
    let (s, v, _) = t.send(t.post("/api/drive/start", &key, &ok)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut refused = ok.clone();
    refused["repo"] = json!("not-granted");
    let (s, _, _) = t.send(t.post("/api/drive/start", &key, &refused)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let calls: Vec<String> = t
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("drive"))
        .collect();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls[0].starts_with("drive ") && calls[0].ends_with(" fix-tests widgets claude-code work"),
        "{calls:?}"
    );
    let log = std::fs::read_to_string(t.dir.join("actions.log")).unwrap();
    assert!(
        log.contains("\"action\":\"drive start\"") && log.contains("drive start refused"),
        "{log}"
    );
}

/// Design 42.5: a phone sends text to, or stops, a session it started.
/// Both routes sit behind the write checks; a send needs text, a stop
/// takes none, the session is an id, and a refusal is a 403 with its
/// reason.
#[tokio::test]
async fn a_phone_sends_to_and_stops_its_session_behind_the_write_checks() {
    let t = T::new();
    let send = json!({"session": "d-1", "text": "also run the linter"});
    let (s, _, _) = t.send(t.post("/api/drive/send", "not-a-key", &send)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "an unpaired phone");
    let key = t.paired().await;
    let mut r = t.post("/api/drive/stop", &key, &json!({"session": "d-1"}));
    r.headers_mut()
        .insert("origin", "https://evil.example.com".parse().unwrap());
    assert_eq!(t.send(r).await.0, StatusCode::FORBIDDEN, "another origin");
    for (path, bad) in [
        ("/api/drive/send", json!({"session": "d-1", "text": "  "})),
        ("/api/drive/send", json!({"session": "d-1"})),
        (
            "/api/drive/send",
            json!({"session": "../d-1", "text": "hi"}),
        ),
        ("/api/drive/stop", json!({"session": "d-1", "text": "hi"})),
    ] {
        let (s, v, _) = t.send(t.post(path, &key, &bad)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{path} {bad} {v}");
    }
    let (s, v, _) = t.send(t.post("/api/drive/send", &key, &send)).await;
    assert_eq!((s, v["ok"].as_str()), (StatusCode::OK, Some("sent to d-1")));
    let (s, _, _) = t
        .send(t.post("/api/drive/stop", &key, &json!({"session": "d-1"})))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _) = t
        .send(t.post("/api/drive/stop", &key, &json!({"session": "d-ended"})))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert!(v["error"].as_str().unwrap().contains("SessionEnded"), "{v}");
    let calls: Vec<String> = t
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("steer"))
        .collect();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(
        calls[0].ends_with(" d-1 Some(\"also run the linter\")") && calls[1].ends_with(" d-1 None"),
        "{calls:?}"
    );
    let log = std::fs::read_to_string(t.dir.join("actions.log")).unwrap();
    assert!(
        log.contains("\"action\":\"drive send\"")
            && log.contains("\"action\":\"drive stop\"")
            && log.contains("drive stop refused"),
        "{log}"
    );
}

#[tokio::test]
async fn the_status_page_is_served_and_the_board_needs_a_device_key() {
    let t = T::new();
    for p in ["/status", "/status.js", "/status.css"] {
        let (s, _, _) = t.send(Request::get(p).body(Body::empty()).unwrap()).await;
        assert_eq!(s, StatusCode::OK, "{p}");
    }
    let (s, _, _) = t.send(get("/api/status", "")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = t.send(get("/api/status/stream", "x")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let key = t.paired().await;
    let (s, v, _) = t.send(get("/api/status", &key)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["digest"], "d1");
    // A second read within the refresh period is served from the last read.
    let _ = t.send(get("/api/status", &key)).await;
    assert_eq!(t.calls().iter().filter(|c| *c == "efforts").count(), 1);
}

#[tokio::test]
async fn the_ask_box_needs_a_device_key_and_a_question() {
    let t = T::new();
    let (s, _, _) = t.send(get("/api/status/ask?q=RMF-CA", "")).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let key = t.paired().await;
    for q in ["", "?q=", "?q=%20%20", &format!("?q={}", "x".repeat(201))] {
        let (s, _, _) = t.send(get(&format!("/api/status/ask{q}"), &key)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let (s, v, _) = t
        .send(get("/api/status/ask?q=what+about%20%2312%3F", &key))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["html"].as_str().unwrap().contains("topic"));
    assert!(t.calls().contains(&"ask what about #12?".to_owned()));
}

#[tokio::test]
async fn the_status_stream_sends_the_board_as_its_first_event() {
    let t = T::new();
    let key = t.paired().await;
    let r = t
        .app
        .clone()
        .oneshot(get("/api/status/stream", &key))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(
        r.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut body = r.into_body();
    let frame = body.frame().await.unwrap().unwrap();
    let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
    assert!(text.contains("event: board"), "{text}");
    assert!(text.contains(r#""digest":"d1""#), "{text}");
}

#[tokio::test(start_paused = true)]
async fn the_status_stream_ends_when_its_device_is_revoked() {
    let t = T::new();
    let key = t.paired().await;
    let r = t
        .app
        .clone()
        .oneshot(get("/api/status/stream", &key))
        .await
        .unwrap();
    let mut body = r.into_body();
    let first = body.frame().await.unwrap().unwrap();
    assert!(
        String::from_utf8_lossy(&first.into_data().unwrap()).contains("event: board"),
        "the first event is the board"
    );
    Store::new(&t.dir).revoke("phone a", now()).unwrap();
    // The next check, one refresh period on, ends the stream instead of
    // keeping it open for the rest of its half hour.
    let at = tokio::time::Instant::now();
    assert!(
        body.frame().await.is_none(),
        "a revoked device's stream ends"
    );
    assert!(
        at.elapsed() <= std::time::Duration::from_secs(20),
        "ended after {:?}",
        at.elapsed()
    );
}
