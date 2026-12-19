//! The HTTP routes of `foremain serve` (design 11.1, 11.3).
//!
//! | Route | Who | Does |
//! |---|---|---|
//! | `GET /`, `/app.js`, `/app.css`, `/sw.js`, `/manifest.webmanifest`, `/icon.svg` | anyone | the app shell |
//! | `POST /api/pair` | a phone holding a pairing code | returns its device key |
//! | `GET /api/state` | a paired device | sessions, asks, bus, status |
//! | `POST /api/asks/{id}/answer`, `/dismiss` | a paired device | answer or dismiss an ask |
//! | `POST /api/bus` | a paired device | post `info` or `warn`; `to` is a bus recipient, a bare session id meaning `session:<id>` |
//! | `POST /api/drive/start` | a paired device with a drive grant | start a session from a saved brief (design 42.5) |
//! | `POST /api/drive/send`, `/stop` | a paired device with a drive grant | send text to, or stop, a session it started; a stop leaves the grant |
//! | `GET /status`, `/status.js`, `/status.css` | anyone | the status page shell (design 50.5); it shows nothing until a paired device's key reads the board |
//! | `GET /api/status` | a paired device | the effort board as `{digest, html, at}` (design 50) |
//! | `GET /api/status/stream` | a paired device | the same, pushed as server-sent events each time the board changes |
//! | `GET /api/status/ask?q=` | a paired device | the answer to a question about the board as `{html}` (design 50.5) |
//! | `GET /api/push` | a paired device | whether Web Push is on, and the VAPID public key |
//! | `POST /api/push/subscribe`, `/unsubscribe` | a paired device | store or drop this browser's push subscription |
//!
//! Every `/api` request names its device key in `X-Foremain-Device`. Every
//! write (a POST) carries the declared origin in `Origin`, a nonce in
//! `X-Foremain-Nonce` and Unix seconds in `X-Foremain-Time`. Bodies are
//! capped at 4 KB. Nothing destructive has a route. Each write is appended
//! to `actions.log` and announced on the bus as `phone:<device-id>`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::devices::{Device, Store};
use crate::gate::{self, Gate};

/// Largest request body.
pub const MAX_BODY: usize = 4096;

/// How often the effort board is read again for open status pages
/// (seconds).
pub const STATUS_EVERY_SECS: i64 = 10;

/// How long one status stream stays open before the page reconnects
/// (seconds).
pub const STATUS_STREAM_SECS: u64 = 1800;

/// Cap of `actions.log`.
pub const ACTIONS_LOG_CAP: u64 = 256 * 1024;

/// Where the data comes from and where actions go: the `foremain` binary
/// implements this from the session registry, the asks and the bus.
pub trait Backend: Send + Sync + 'static {
    /// Everything the page shows.
    fn state(&self) -> Value;
    /// Answer an ask (`text` is an offered answer's number or name, or a
    /// typed answer); returns a one-line result.
    fn answer(&self, id: &str, text: &str, by: &str) -> Result<String, String>;
    /// Dismiss an ask.
    fn dismiss(&self, id: &str, reason: &str, by: &str) -> Result<String, String>;
    /// Post `level` (`info` or `warn`) to the bus, to everyone or to one
    /// session.
    fn post(&self, level: &str, msg: &str, to: Option<&str>, by: &str) -> Result<String, String>;
    /// Announce a phone action on the bus (design 11.1); failures are the
    /// backend's to log.
    fn announce(&self, text: &str, by: &str);
    /// POST one ntfy notification to `url` (design 11.4).
    fn notify(&self, url: &str, title: &str, body: &str, click: &str) -> Result<(), String>;
    /// POST one encrypted Web Push message (design 11.4); returns the push
    /// service's HTTP status.
    fn send_push(&self, req: &crate::webpush::PushRequest) -> Result<u16, String>;
    /// The effort board (design 50) as `{digest, html, at}`, or
    /// `{error}` naming what is missing. Called at most once per
    /// [`STATUS_EVERY_SECS`] however many pages are open.
    fn efforts(&self) -> Value {
        json!({ "error": "the effort board is not available on this server" })
    }
    /// The answer to a question about the effort board (design 50.5) as
    /// `{html}`, or `{error}` naming what is missing.
    fn ask(&self, question: &str) -> Value {
        let _ = question;
        json!({ "error": "asking is not available on this server" })
    }
    /// Start a session from a brief saved on this computer, under the
    /// device's drive grant (design 42.5); returns a one-line result.
    fn drive_start(&self, device: &str, start: &DriveStart) -> Result<String, String> {
        let _ = (device, start);
        Err("starting sessions is not available on this server".into())
    }
    /// Send text to a session the device started (`Some`), or stop it
    /// (`None`), under the device's drive grant (design 42.5); returns a
    /// one-line result.
    fn drive_steer(
        &self,
        device: &str,
        session: &str,
        text: Option<&str>,
    ) -> Result<String, String> {
        let _ = (device, session, text);
        Err("sending to and stopping sessions is not available on this server".into())
    }
}

/// What a phone sends to start a session: names only. The brief is one a
/// person saved on the computer; the repository, harness and account must
/// be in the device's grant there.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveStart {
    /// The saved brief's name.
    pub brief: String,
    /// Repository name.
    pub repo: String,
    /// Harness.
    pub harness: String,
    /// Account name.
    pub account: String,
}

/// A name a phone may send: 1 to 64 of `A-Z a-z 0-9 . _ -`, starting with
/// a letter or digit, never `..`.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// How the server runs.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The checked listen address.
    pub listen: SocketAddr,
    /// The declared origin, `https://host[:port]`.
    pub origin: String,
    /// `${XDG_STATE_HOME}/foremain/serve`.
    pub dir: PathBuf,
    /// New-ask notifications, when configured.
    pub push: Option<crate::push::Push>,
}

struct App {
    subs: crate::webpush::Subs,
    settings: Settings,
    backend: Arc<dyn Backend>,
    gate: Gate,
    devices: Store,
    now: fn() -> i64,
    /// The last board read and when, shared by every open status page.
    efforts: std::sync::Mutex<Option<(i64, Value)>>,
    /// Held while the board is read, so one read runs at a time.
    reading: std::sync::Mutex<()>,
}

type Shared = Arc<App>;

fn fail(status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(json!({ "error": msg }))).into_response()
}

/// A refused request, turned into a response by the handler.
#[derive(Debug)]
struct Fail(StatusCode, String);

impl Fail {
    fn new(status: StatusCode, msg: &str) -> Self {
        Fail(status, msg.to_owned())
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        fail(self.0, &self.1)
    }
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn now_f() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

impl App {
    /// The device a request names, within its read limit.
    fn device(&self, h: &HeaderMap) -> Result<Device, Fail> {
        let key = header_str(h, "x-foremain-device");
        if key.is_empty() {
            return Err(Fail::new(
                StatusCode::UNAUTHORIZED,
                "no device key; pair this phone first",
            ));
        }
        let d = self
            .devices
            .authenticate(key, (self.now)())
            .ok_or_else(|| Fail::new(StatusCode::UNAUTHORIZED, "unknown or revoked device"))?;
        if !self
            .gate
            .allow(&format!("r:{}", d.id), gate::READS_PER_MIN, now_f())
        {
            return Err(Fail::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too many requests",
            ));
        }
        Ok(d)
    }

    /// The checks every write passes: origin, browser fetch site, nonce and
    /// time.
    fn write_checks(&self, h: &HeaderMap) -> Result<(), Fail> {
        if header_str(h, "origin") != self.settings.origin {
            return Err(Fail::new(StatusCode::FORBIDDEN, "origin not allowed"));
        }
        let site = header_str(h, "sec-fetch-site");
        if !site.is_empty() && site != "same-origin" {
            return Err(Fail::new(
                StatusCode::FORBIDDEN,
                "cross-site request refused",
            ));
        }
        self.gate
            .fresh(
                header_str(h, "x-foremain-nonce"),
                header_str(h, "x-foremain-time"),
                (self.now)(),
            )
            .map_err(|e| Fail::new(StatusCode::FORBIDDEN, e))
    }

    /// A paired device's write.
    fn writer(&self, h: &HeaderMap) -> Result<Device, Fail> {
        self.write_checks(h)?;
        let d = self.device(h)?;
        if !self
            .gate
            .allow(&format!("w:{}", d.id), gate::WRITES_PER_MIN, now_f())
        {
            return Err(Fail::new(StatusCode::TOO_MANY_REQUESTS, "too many writes"));
        }
        Ok(d)
    }

    /// Record a phone action in `actions.log`.
    fn log_action(&self, d: &Device, action: &str, target: &str, text: &str) {
        let line = json!({
            "at": (self.now)(),
            "device": d.id,
            "name": d.name,
            "action": action,
            "target": target,
            "text": text,
        });
        let _ = foremain_sys::fsx::append_line(
            &self.settings.dir.join("actions.log"),
            &line.to_string(),
            ACTIONS_LOG_CAP,
        );
    }

    /// Record a phone action in `actions.log` and announce it on the bus.
    fn record(&self, d: &Device, action: &str, target: &str, text: &str) {
        self.log_action(d, action, target, text);
        let by = format!("phone:{}", d.id);
        let summary = if target.is_empty() {
            format!("{action} from phone {:?}", d.name)
        } else {
            format!("{action} {target} from phone {:?}", d.name)
        };
        self.backend.announce(&summary, &by);
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Fail> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Fail::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))
}

async fn shell(uri: axum::http::Uri) -> Response {
    match crate::web::asset(uri.path()) {
        Some(a) => {
            let mut r = a.body.into_response();
            r.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(a.content_type),
            );
            r
        }
        None => fail(StatusCode::NOT_FOUND, "not found"),
    }
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
}

async fn pair(State(app): State<Shared>, h: HeaderMap, body: axum::Json<PairBody>) -> Response {
    if let Err(f) = app.write_checks(&h) {
        return f.into_response();
    }
    if !app.gate.allow("pair", gate::PAIRS_PER_MIN, now_f()) {
        return fail(StatusCode::TOO_MANY_REQUESTS, "too many pairing attempts");
    }
    let a = app.clone();
    let code = body.0.code;
    match blocking(move || a.devices.redeem(&code, (a.now)())).await {
        Ok(Ok((d, key))) => {
            app.record(&d, "paired", "", "");
            axum::Json(json!({ "device": d.id, "name": d.name, "key": key })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::FORBIDDEN, &e),
        Err(f) => f.into_response(),
    }
}

async fn state(State(app): State<Shared>, h: HeaderMap) -> Response {
    let d = match app.device(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let a = app.clone();
    match blocking(move || a.backend.state()).await {
        Ok(mut v) => {
            let cards = crate::cards::build(&v, &d.id, (app.now)());
            // The driven sessions reach a device only as its own cards.
            if let Some(drive) = v.get_mut("drive").and_then(Value::as_object_mut) {
                drive.remove("sessions");
            }
            if let Some(o) = v.as_object_mut() {
                o.insert("cards".into(), cards);
                o.insert("device".into(), json!({ "id": d.id, "name": d.name }));
                o.insert("now".into(), json!((app.now)()));
            }
            axum::Json(v).into_response()
        }
        Err(f) => f.into_response(),
    }
}

impl App {
    /// The board, read again when the last read is [`STATUS_EVERY_SECS`]
    /// old.
    /// The board, read at most once every [`STATUS_EVERY_SECS`]: one read
    /// runs at a time, and its answer is kept from the time it finished, so
    /// pages waiting on a slow read take its answer and start no read of
    /// their own.
    fn efforts_now(&self) -> Value {
        let fresh = || {
            let g = self.efforts.lock().ok()?;
            let (at, v) = g.as_ref()?;
            ((self.now)() - at < STATUS_EVERY_SECS).then(|| v.clone())
        };
        if let Some(v) = fresh() {
            return v;
        }
        let _one = self.reading.lock();
        if let Some(v) = fresh() {
            return v;
        }
        let v = self.backend.efforts();
        if let Ok(mut g) = self.efforts.lock() {
            *g = Some(((self.now)(), v.clone()));
        }
        v
    }

    /// Whether the device key in `h` still names a paired device. No rate
    /// gate: an open stream asks before each event.
    fn paired(&self, h: &HeaderMap) -> bool {
        let key = header_str(h, "x-foremain-device");
        !key.is_empty() && self.devices.authenticate(key, (self.now)()).is_some()
    }
}

async fn status(State(app): State<Shared>, h: HeaderMap) -> Response {
    if let Err(f) = app.device(&h) {
        return f.into_response();
    }
    let a = app.clone();
    match blocking(move || a.efforts_now()).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(f) => f.into_response(),
    }
}

/// The longest question the status page's ask box takes (characters).
pub const ASK_MAX_CHARS: usize = 200;

/// A question about the board, in `q`.
async fn status_ask(State(app): State<Shared>, h: HeaderMap, uri: axum::http::Uri) -> Response {
    if let Err(f) = app.device(&h) {
        return f.into_response();
    }
    let q = form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "q")
        .map_or_else(String::new, |(_, v)| v.trim().to_owned());
    if q.is_empty() || q.chars().count() > ASK_MAX_CHARS {
        return Fail(
            StatusCode::BAD_REQUEST,
            format!("q: a question of 1 to {ASK_MAX_CHARS} characters"),
        )
        .into_response();
    }
    let a = app.clone();
    match blocking(move || a.backend.ask(&q)).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(f) => f.into_response(),
    }
}

/// The board pushed as server-sent events: one `board` event now and one
/// each time its digest changes, read every [`STATUS_EVERY_SECS`]; the
/// stream ends after [`STATUS_STREAM_SECS`] and the page reconnects. The
/// device is checked before each event, so a revoked one gets nothing more.
async fn status_stream(State(app): State<Shared>, h: HeaderMap) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    if let Err(f) = app.device(&h) {
        return f.into_response();
    }
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(STATUS_STREAM_SECS);
    let every = std::time::Duration::from_secs(STATUS_EVERY_SECS.unsigned_abs());
    let stream =
        futures_util::stream::unfold((app, String::new(), true), move |(app, last, first)| {
            let h = h.clone();
            async move {
                loop {
                    if !first || !last.is_empty() {
                        tokio::time::sleep(every).await;
                    }
                    if tokio::time::Instant::now() >= until {
                        return None;
                    }
                    let (a, hh) = (app.clone(), h.clone());
                    if !blocking(move || a.paired(&hh)).await.unwrap_or(false) {
                        return None;
                    }
                    let a = app.clone();
                    let v = blocking(move || a.efforts_now()).await.ok()?;
                    let digest = v
                        .get("digest")
                        .and_then(Value::as_str)
                        .map_or_else(|| v.to_string(), str::to_owned);
                    if digest != last || first {
                        let ev = Event::default().event("board").data(v.to_string());
                        return Some((Ok::<_, std::convert::Infallible>(ev), (app, digest, false)));
                    }
                }
            }
        });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[derive(Deserialize)]
struct AnswerBody {
    #[serde(default)]
    text: String,
}

async fn answer(
    State(app): State<Shared>,
    Path(id): Path<String>,
    h: HeaderMap,
    body: axum::Json<AnswerBody>,
) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let text = body.0.text;
    if text.trim().is_empty() {
        return fail(StatusCode::BAD_REQUEST, "an answer needs text or an option");
    }
    let (a, by, id2, t2) = (
        app.clone(),
        format!("phone:{}", d.id),
        id.clone(),
        text.clone(),
    );
    match blocking(move || a.backend.answer(&id2, &t2, &by)).await {
        Ok(Ok(msg)) => {
            app.record(&d, "answered", &id, &text);
            axum::Json(json!({ "ok": msg })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::CONFLICT, &e),
        Err(f) => f.into_response(),
    }
}

#[derive(Deserialize)]
struct DismissBody {
    #[serde(default)]
    reason: String,
}

async fn dismiss(
    State(app): State<Shared>,
    Path(id): Path<String>,
    h: HeaderMap,
    body: axum::Json<DismissBody>,
) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let reason = body.0.reason;
    let (a, by, id2, r2) = (
        app.clone(),
        format!("phone:{}", d.id),
        id.clone(),
        reason.clone(),
    );
    match blocking(move || a.backend.dismiss(&id2, &r2, &by)).await {
        Ok(Ok(msg)) => {
            app.record(&d, "dismissed", &id, &reason);
            axum::Json(json!({ "ok": msg })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::CONFLICT, &e),
        Err(f) => f.into_response(),
    }
}

async fn drive_start(
    State(app): State<Shared>,
    h: HeaderMap,
    body: axum::Json<DriveStart>,
) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let start = body.0;
    if ![&start.brief, &start.repo, &start.harness, &start.account]
        .iter()
        .all(|n| plain_name(n))
    {
        return fail(
            StatusCode::BAD_REQUEST,
            "brief, repo, harness and account are names",
        );
    }
    let (a, id, s2) = (app.clone(), d.id.clone(), start.clone());
    match blocking(move || a.backend.drive_start(&id, &s2)).await {
        Ok(Ok(msg)) => {
            app.record(&d, "drive start", &start.brief, &msg);
            axum::Json(json!({ "ok": msg })).into_response()
        }
        Ok(Err(e)) => {
            app.log_action(&d, "drive start refused", &start.brief, &e);
            fail(StatusCode::FORBIDDEN, &e)
        }
        Err(f) => f.into_response(),
    }
}

/// What a phone sends to a session it started: its id and, for a send,
/// the text.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DriveSteer {
    session: String,
    #[serde(default)]
    text: Option<String>,
}

async fn drive_send(
    State(app): State<Shared>,
    h: HeaderMap,
    body: axum::Json<DriveSteer>,
) -> Response {
    drive_steer(app, &h, body.0, true).await
}

async fn drive_stop(
    State(app): State<Shared>,
    h: HeaderMap,
    body: axum::Json<DriveSteer>,
) -> Response {
    drive_steer(app, &h, body.0, false).await
}

async fn drive_steer(app: Shared, headers: &HeaderMap, req: DriveSteer, send: bool) -> Response {
    let device = match app.writer(headers) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    if !plain_name(&req.session) {
        return fail(StatusCode::BAD_REQUEST, "session is a session id");
    }
    let (session, text) = match (send, req.text) {
        (true, Some(t)) if !t.trim().is_empty() => (req.session, Some(t)),
        (true, _) => return fail(StatusCode::BAD_REQUEST, "type a message first"),
        (false, None) => (req.session, None),
        (false, Some(_)) => return fail(StatusCode::BAD_REQUEST, "stop takes no text"),
    };
    let what = if send { "drive send" } else { "drive stop" };
    let (app2, id, s2, t2) = (
        app.clone(),
        device.id.clone(),
        session.clone(),
        text.clone(),
    );
    match blocking(move || app2.backend.drive_steer(&id, &s2, t2.as_deref())).await {
        Ok(Ok(msg)) => {
            app.record(&device, what, &session, &msg);
            axum::Json(json!({ "ok": msg })).into_response()
        }
        Ok(Err(e)) => {
            app.log_action(&device, &format!("{what} refused"), &session, &e);
            fail(StatusCode::FORBIDDEN, &e)
        }
        Err(f) => f.into_response(),
    }
}

#[derive(Deserialize)]
struct PostBody {
    level: String,
    msg: String,
    #[serde(default)]
    to: Option<String>,
}

async fn bus_post(State(app): State<Shared>, h: HeaderMap, body: axum::Json<PostBody>) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let PostBody { level, msg, to } = body.0;
    if !matches!(level.as_str(), "info" | "warn") {
        return fail(StatusCode::BAD_REQUEST, "level must be info or warn");
    }
    if msg.trim().is_empty() {
        return fail(StatusCode::BAD_REQUEST, "empty message");
    }
    let to = match to.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        None => None,
        Some(t) => match recipient(t) {
            Ok(r) => Some(r),
            Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
        },
    };
    let (a, by, l2, m2, t2) = (
        app.clone(),
        format!("phone:{}", d.id),
        level.clone(),
        msg.clone(),
        to.clone(),
    );
    match blocking(move || a.backend.post(&l2, &m2, t2.as_deref(), &by)).await {
        Ok(Ok(id)) => {
            // The post itself is on the bus, from `phone:<id>`.
            app.log_action(
                &d,
                &format!("posted {level}"),
                to.as_deref().unwrap_or(""),
                &msg,
            );
            axum::Json(json!({ "ok": id })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::BAD_GATEWAY, &e),
        Err(f) => f.into_response(),
    }
}

/// The page's "to session" field: a bare session id, such as the `d-…` id a
/// phone is shown after starting a driven session, is `session:<id>`; any
/// other entry is a bus recipient, `<kind>:<value>`.
fn recipient(t: &str) -> Result<String, String> {
    let r = if t.contains(':') {
        t.to_owned()
    } else {
        format!("session:{t}")
    };
    foremain_core::bus::validate_recipient(&r)?;
    Ok(r)
}

fn web_push(app: &App) -> Option<&crate::push::Web> {
    app.settings.push.as_ref().and_then(|p| p.web.as_ref())
}

async fn push_info(State(app): State<Shared>, h: HeaderMap) -> Response {
    if let Err(f) = app.device(&h) {
        return f.into_response();
    }
    match web_push(&app) {
        Some(w) => axum::Json(json!({ "enabled": true, "key": w.vapid.public_b64() })).into_response(),
        None => axum::Json(json!({
            "enabled": false,
            "why": "Web Push is off on this computer; fix: set serve.push.web: true in config.yaml and restart foremain serve",
        }))
        .into_response(),
    }
}

#[derive(Deserialize)]
struct SubKeys {
    p256dh: String,
    auth: String,
}

/// `PushSubscription.toJSON()`.
#[derive(Deserialize)]
struct SubBody {
    endpoint: String,
    keys: SubKeys,
}

async fn push_subscribe(
    State(app): State<Shared>,
    h: HeaderMap,
    body: axum::Json<SubBody>,
) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let Some(web) = web_push(&app) else {
        return fail(
            StatusCode::CONFLICT,
            "Web Push is off on this computer; fix: set serve.push.web: true in config.yaml and restart foremain serve",
        );
    };
    let SubBody { endpoint, keys } = body.0;
    if let Err(e) = crate::webpush::check(&endpoint, &keys.p256dh, &keys.auth, &web.hosts) {
        return fail(StatusCode::BAD_REQUEST, &e);
    }
    let sub = crate::webpush::Subscription {
        device: d.id.clone(),
        endpoint,
        p256dh: keys.p256dh,
        auth: keys.auth,
        created: (app.now)(),
    };
    let shared = app.clone();
    match blocking(move || shared.subs.add(sub)).await {
        Ok(Ok(())) => {
            app.record(&d, "turned on notifications", "", "");
            axum::Json(json!({ "ok": "notifications on" })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(f) => f.into_response(),
    }
}

#[derive(Deserialize)]
struct UnsubBody {
    endpoint: String,
}

async fn push_unsubscribe(
    State(app): State<Shared>,
    h: HeaderMap,
    body: axum::Json<UnsubBody>,
) -> Response {
    let d = match app.writer(&h) {
        Ok(d) => d,
        Err(f) => return f.into_response(),
    };
    let (a, endpoint, id) = (app.clone(), body.0.endpoint, d.id.clone());
    match blocking(move || a.subs.remove(&endpoint, Some(&id))).await {
        Ok(Ok(())) => {
            app.record(&d, "turned off notifications", "", "");
            axum::Json(json!({ "ok": "notifications off" })).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(f) => f.into_response(),
    }
}

async fn secure_headers(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The routes, for `run` and for tests. `now` is the clock (Unix seconds).
pub fn router(settings: Settings, backend: Arc<dyn Backend>, now: fn() -> i64) -> Router {
    let app = Arc::new(App {
        devices: Store::new(settings.dir.clone()),
        subs: crate::webpush::Subs::new(settings.dir.clone()),
        settings,
        backend,
        gate: Gate::default(),
        now,
        efforts: std::sync::Mutex::new(None),
        reading: std::sync::Mutex::new(()),
    });
    Router::new()
        .route("/api/pair", post(pair))
        .route("/api/state", get(state))
        .route("/api/asks/{id}/answer", post(answer))
        .route("/api/asks/{id}/dismiss", post(dismiss))
        .route("/api/bus", post(bus_post))
        .route("/api/drive/start", post(drive_start))
        .route("/api/drive/send", post(drive_send))
        .route("/api/drive/stop", post(drive_stop))
        .route("/api/status", get(status))
        .route("/api/status/stream", get(status_stream))
        .route("/api/status/ask", get(status_ask))
        .route("/api/push", get(push_info))
        .route("/api/push/subscribe", post(push_subscribe))
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .fallback(get(shell))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::map_response(secure_headers))
        .with_state(app)
}

/// Serve until Ctrl-C.
pub fn run(settings: Settings, backend: Arc<dyn Backend>) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| format!("serve: could not start: {e}"))?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(settings.listen)
            .await
            .map_err(|e| format!("serve: could not listen on {}: {e}", settings.listen))?;
        if let Some(p) = settings.push.clone() {
            crate::push::spawn(
                p,
                settings.origin.clone(),
                settings.dir.clone(),
                backend.clone(),
            );
        }
        let app = router(settings, backend, crate::unix_now);
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|e| format!("serve: {e}"))
    })
}
