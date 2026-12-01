//! The phone page's routes and request checks, against a recording backend.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use foremain_serve::devices::Store;
use foremain_serve::server::{Backend, Settings, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://host-a.example.com";

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
}

impl Backend for Fake {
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
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("serve");
        let fake = Arc::new(Fake::default());
        let settings = Settings {
            listen: "127.0.0.1:0".parse().unwrap(),
            origin: ORIGIN.into(),
            dir: dir.clone(),
            push: None,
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
