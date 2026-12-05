//! The transport interface and its Zenoh implementation. The daemon core
//! depends only on `Transport`; replacing Zenoh means writing another impl.

use anyhow::{Result, anyhow};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use zenoh::Wait;

/// A sample that arrived on a subscription.
pub struct Incoming {
    pub key: String,
    pub payload: Vec<u8>,
}

/// A log query from a peer; the core sends the reply payloads on `reply`.
pub struct LogRequest {
    pub params: String,
    pub reply: oneshot::Sender<Vec<Vec<u8>>>,
}

pub trait Transport: Clone + Send + Sync + 'static {
    /// Publishes one payload on a key.
    fn publish(&self, key: String, payload: Vec<u8>) -> impl Future<Output = Result<()>> + Send;
    /// Subscribes to a key expression.
    fn subscribe(
        &self,
        keyexpr: String,
    ) -> impl Future<Output = Result<mpsc::UnboundedReceiver<Incoming>>> + Send;
    /// Serves log queries on a key.
    fn serve_log(
        &self,
        key: String,
    ) -> impl Future<Output = Result<mpsc::UnboundedReceiver<LogRequest>>> + Send;
    /// Queries every peer's log on a key; returns all reply payloads, and
    /// whether every peer finished answering before the query timed out.
    fn query_log(
        &self,
        key: String,
        params: String,
    ) -> impl Future<Output = Result<Answers>> + Send;
    /// Announces this computer on a key for as long as the transport lives.
    fn announce(&self, key: String) -> impl Future<Output = Result<()>> + Send;
    /// Reports the keys of peers under a key expression as they appear
    /// (`true`) and go (`false`).
    fn peers(
        &self,
        keyexpr: String,
    ) -> impl Future<Output = Result<mpsc::UnboundedReceiver<(String, bool)>>> + Send;
}

/// The replies to one log query. `complete` is false when the query's
/// timeout ended it before every peer had finished answering: a page cut
/// short, not the end of the log.
pub struct Answers {
    pub replies: Vec<Vec<u8>>,
    pub complete: bool,
}

/// Zenoh in peer mode, one instance per session (own party, or one other party).
#[derive(Clone)]
pub struct ZenohTransport {
    session: zenoh::Session,
    tokens: Arc<Mutex<Vec<zenoh::liveliness::LivelinessToken>>>,
    /// Subscribers and queryables with callbacks: undeclared when dropped,
    /// so held for the session's life.
    held: Arc<Mutex<Vec<Box<dyn std::any::Any + Send>>>>,
    query_timeout: Duration,
}

impl ZenohTransport {
    /// Opens a Zenoh session. Multicast and gossip scouting are off, so the
    /// session reaches only the endpoints listed, and never joins another
    /// Zenoh system on the same network.
    pub async fn open(
        listen: &[String],
        connect: &[String],
        extra: &BTreeMap<String, serde_json::Value>,
    ) -> Result<ZenohTransport> {
        let mut c = zenoh::Config::default();
        let set = |c: &mut zenoh::Config, k: &str, v: String| -> Result<()> {
            c.insert_json5(k, &v)
                .map_err(|e| anyhow!("zenoh config {k}: {e}"))
        };
        set(&mut c, "mode", "\"peer\"".into())?;
        set(&mut c, "scouting/multicast/enabled", "false".into())?;
        set(&mut c, "scouting/gossip/enabled", "false".into())?;
        set(&mut c, "listen/endpoints", serde_json::to_string(listen)?)?;
        set(&mut c, "connect/endpoints", serde_json::to_string(connect)?)?;
        // Keep retrying peers that are down; the daemon must start without them.
        set(&mut c, "connect/timeout_ms", "-1".into())?;
        set(&mut c, "connect/exit_on_failure", "false".into())?;
        for (k, v) in extra {
            set(&mut c, k, serde_json::to_string(v)?)?;
        }
        let session = zenoh::open(c)
            .await
            .map_err(|e| anyhow!("open zenoh session: {e}"))?;
        Ok(ZenohTransport {
            session,
            tokens: Arc::new(Mutex::new(vec![])),
            held: Arc::new(Mutex::new(vec![])),
            query_timeout: Duration::from_secs(5),
        })
    }
}

impl ZenohTransport {
    fn keep(&self, h: Box<dyn std::any::Any + Send>) {
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(h);
    }

    /// Closes the session, dropping every connection it holds. Every clone
    /// shares the session, so this closes them all.
    pub async fn close(&self) {
        if let Err(e) = self.session.close().await {
            eprintln!("abusd: close zenoh session: {e}");
        }
    }
}

impl Transport for ZenohTransport {
    async fn publish(&self, key: String, payload: Vec<u8>) -> Result<()> {
        self.session
            .put(key, payload)
            .await
            .map_err(|e| anyhow!("put: {e}"))
    }

    // Every receive below uses a callback that only hands the sample to an
    // unbounded channel. Zenoh runs callbacks on its receive thread; a
    // bounded handler blocks that thread when the consumer falls behind,
    // and a blocked receive thread leaves the peer's bytes unread in the
    // socket while the process looks alive (4 Dec 2026).
    async fn subscribe(&self, keyexpr: String) -> Result<mpsc::UnboundedReceiver<Incoming>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let sub = self
            .session
            .declare_subscriber(keyexpr)
            .callback(move |s| {
                crate::stall::received();
                let _ = tx.send(Incoming {
                    key: s.key_expr().as_str().to_string(),
                    payload: s.payload().to_bytes().to_vec(),
                });
            })
            .await
            .map_err(|e| anyhow!("subscribe: {e}"))?;
        self.keep(Box::new(sub));
        Ok(rx)
    }

    async fn serve_log(&self, key: String) -> Result<mpsc::UnboundedReceiver<LogRequest>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let reply_key = key.clone();
        let rt = tokio::runtime::Handle::current();
        let q = self
            .session
            .declare_queryable(key)
            .callback(move |query| {
                crate::stall::received();
                let (rtx, rrx) = oneshot::channel();
                let req = LogRequest {
                    params: query.parameters().as_str().to_string(),
                    reply: rtx,
                };
                if tx.send(req).is_err() {
                    return;
                }
                let key = reply_key.clone();
                // Replies are non-droppable and may wait on congestion for
                // seconds: sent from a blocking thread, never from the
                // runtime's workers or Zenoh's receive thread.
                rt.spawn_blocking(move || {
                    if let Ok(payloads) = rrx.blocking_recv() {
                        for p in payloads {
                            if let Err(e) = query.reply(key.clone(), p).wait() {
                                eprintln!("abusd: reply: {e}");
                                break;
                            }
                        }
                    }
                });
            })
            .await
            .map_err(|e| anyhow!("queryable: {e}"))?;
        self.keep(Box::new(q));
        Ok(rx)
    }

    async fn query_log(&self, key: String, params: String) -> Result<Answers> {
        let start = std::time::Instant::now();
        let selector = if params.is_empty() {
            key
        } else {
            format!("{key}?{params}")
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        // The callback is dropped when the query ends (all replies or the
        // timeout), which closes the channel.
        self.session
            .get(selector)
            .target(zenoh::query::QueryTarget::All)
            .consolidation(zenoh::query::ConsolidationMode::None)
            // Only other computers answer. This daemon's own queryable would
            // otherwise answer too, and the asker pages from the largest
            // (ts, id) of all replies: when its own page ends past the
            // peer's, the peer's envelopes between the two were never asked
            // for again. Own replies also counted as received from the link.
            .allowed_destination(zenoh::sample::Locality::Remote)
            .timeout(self.query_timeout)
            .callback(move |r| {
                crate::stall::received();
                if let Ok(s) = r.result() {
                    let _ = tx.send(s.payload().to_bytes().to_vec());
                }
            })
            .await
            .map_err(|e| anyhow!("get: {e}"))?;
        let mut out = vec![];
        while let Some(p) = rx.recv().await {
            out.push(p);
        }
        Ok(Answers {
            replies: out,
            // Zenoh ends the reply stream at the timeout without saying so.
            complete: start.elapsed() < self.query_timeout,
        })
    }

    async fn announce(&self, key: String) -> Result<()> {
        let t = self
            .session
            .liveliness()
            .declare_token(key)
            .await
            .map_err(|e| anyhow!("liveliness: {e}"))?;
        self.tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(t);
        Ok(())
    }

    async fn peers(&self, keyexpr: String) -> Result<mpsc::UnboundedReceiver<(String, bool)>> {
        let (tx, rx) = mpsc::unbounded_channel();
        let sub = self
            .session
            .liveliness()
            .declare_subscriber(keyexpr)
            .history(true)
            .callback(move |s| {
                crate::stall::received();
                let up = s.kind() == zenoh::sample::SampleKind::Put;
                let _ = tx.send((s.key_expr().as_str().to_string(), up));
            })
            .await
            .map_err(|e| anyhow!("liveliness subscriber: {e}"))?;
        self.keep(Box::new(sub));
        Ok(rx)
    }
}
