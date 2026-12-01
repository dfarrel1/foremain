//! The HTTP transport the REST implementations use, behind a trait so the
//! request shapes can be tested without a network.

use std::time::Duration;

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

impl Method {
    /// The method's name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// A request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Method.
    pub method: Method,
    /// Full URL.
    pub url: String,
    /// `Authorization` header value, if any. Never logged.
    pub auth: Option<String>,
    /// JSON body, if any.
    pub body: Option<String>,
}

/// A response: status and body. Any status is a response; only a transport
/// failure is an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// HTTP status.
    pub status: u16,
    /// Body text.
    pub body: String,
}

/// Something that sends requests.
pub trait Http: std::fmt::Debug {
    /// Send one request. `Err` carries a transport failure (DNS, refused,
    /// TLS, timeout), described for a person.
    fn send(&self, req: &Request) -> Result<Response, String>;
}

/// The real transport: `ureq` with rustls, the platform's certificate
/// store (so a private CA the person trusts is trusted), and a timeout.
#[derive(Debug)]
pub struct Ureq {
    agent: ureq::Agent,
}

impl Default for Ureq {
    fn default() -> Self {
        Self::new()
    }
}

impl Ureq {
    /// A transport with a 30-second overall timeout per request.
    pub fn new() -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(tls)
            .user_agent(concat!("foremain/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Self { agent }
    }
}

impl Http for Ureq {
    fn send(&self, req: &Request) -> Result<Response, String> {
        let ua = |e: ureq::Error| e.to_string();
        let mut resp = match (req.method, &req.body) {
            (Method::Get | Method::Delete, _) => {
                let mut r = if req.method == Method::Get {
                    self.agent.get(&req.url)
                } else {
                    self.agent.delete(&req.url)
                };
                r = r.header("Accept", "application/json");
                if let Some(a) = &req.auth {
                    r = r.header("Authorization", a);
                }
                r.call().map_err(ua)?
            }
            (m, body) => {
                let mut r = match m {
                    Method::Post => self.agent.post(&req.url),
                    Method::Put => self.agent.put(&req.url),
                    _ => self.agent.patch(&req.url),
                };
                r = r
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json");
                if let Some(a) = &req.auth {
                    r = r.header("Authorization", a);
                }
                r.send(body.as_deref().unwrap_or("{}")).map_err(ua)?
            }
        };
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(ua)?;
        Ok(Response { status, body })
    }
}
