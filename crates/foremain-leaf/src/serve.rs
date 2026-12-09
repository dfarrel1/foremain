//! `open`'s listener (docs/foreleaf.md 2.4): loopback only, under a path
//! holding 128 random bits. It serves the viewer, which frames the page in
//! a sandbox with no same origin, and takes the viewer's events into the
//! page's inbox. The tailnet's HTTPS front end forwards `/leaf/` to it for
//! a phone.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

use crate::inbox::{Inbox, Incoming};

/// The viewer's script.
pub const VIEWER_JS: &str = include_str!("../web/viewer.js");

/// The largest request body taken.
const MAX_BODY: usize = 16 * 1024;

/// What the listener serves.
#[derive(Debug)]
pub struct Site {
    /// The random path part.
    pub token: String,
    /// The page's bytes.
    pub page: Vec<u8>,
    /// Its inbox.
    pub inbox: Inbox,
    /// Origins a POST may come from besides loopback.
    pub origins: Vec<String>,
}

/// The viewer page for `token`.
pub fn viewer(token: &str, title: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>html,body{{margin:0;height:100%;background:#fff}}iframe{{border:0;width:100%;height:100%;display:block}}</style>\n</head>\n<body>\n<iframe sandbox=\"allow-scripts\" src=\"/leaf/{token}/page\" title=\"{}\"></iframe>\n<script>{VIEWER_JS}</script>\n</body>\n</html>\n",
        crate::html::escape_text(title),
        crate::html::escape_attr(title)
    )
}

/// The page's policy as a header, so it holds wherever the page's own meta
/// sits: a frame without same origin, and the standard policy for the
/// released runtime the page carries.
fn page_csp(page: &[u8]) -> String {
    let text = String::from_utf8_lossy(page);
    let runtime = crate::RUNTIMES
        .iter()
        .rev()
        .find(|(_, r)| text.contains(r))
        .map_or_else(crate::runtime, |(_, r)| r);
    format!("sandbox allow-scripts; {}", crate::csp(runtime))
}

/// The viewer's policy: its own script, its own frame and its own posts.
pub fn viewer_csp() -> String {
    let hash =
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(VIEWER_JS.as_bytes()));
    format!(
        "default-src 'none'; script-src 'sha256-{hash}'; style-src 'unsafe-inline'; frame-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

/// Serve `site` on `listener` until the process ends. Each stored event is
/// sent on `stored` after its response is written.
pub fn run(listener: &TcpListener, site: Site, stored: &Sender<crate::model::Event>) {
    let site = Arc::new(site);
    for conn in listener.incoming().flatten() {
        let site = Arc::clone(&site);
        let stored = stored.clone();
        std::thread::spawn(move || {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
            if let Some(e) = handle(conn, &site) {
                let _ = stored.send(e);
            }
        });
    }
}

struct Response {
    status: &'static str,
    kind: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

fn json(status: &'static str, v: &serde_json::Value) -> Response {
    Response {
        status,
        kind: "application/json",
        headers: vec![],
        body: v.to_string().into_bytes(),
    }
}

fn handle(mut conn: TcpStream, site: &Site) -> Option<crate::model::Event> {
    let mut r = BufReader::new(conn.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    let mut length = 0usize;
    let mut origin = None;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 || h.trim().is_empty() {
            break;
        }
        let (k, v) = h.split_once(':')?;
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = v.trim().parse().ok()?,
            "origin" => origin = Some(v.trim().to_owned()),
            _ => {}
        }
    }
    let path = target.split('?').next().unwrap_or("");
    let base = format!("/leaf/{}", site.token);
    let mut stored = None;
    let res = if path == base || path == format!("{base}/") {
        Response {
            status: "200 OK",
            kind: "text/html; charset=utf-8",
            headers: vec![("Content-Security-Policy", viewer_csp())],
            body: viewer(&site.token, &site.inbox.manifest.title).into_bytes(),
        }
    } else if path == format!("{base}/page") && method == "GET" {
        Response {
            status: "200 OK",
            kind: "text/html; charset=utf-8",
            headers: vec![("Content-Security-Policy", page_csp(&site.page))],
            body: site.page.clone(),
        }
    } else if path == format!("{base}/events") && method == "POST" {
        if length > MAX_BODY {
            json(
                "413 Content Too Large",
                &serde_json::json!({"code": "LEAF-050", "message": format!("the post is over {} KiB", MAX_BODY / 1024)}),
            )
        } else if origin
            .as_deref()
            .is_some_and(|o| !allowed(o, &site.origins))
        {
            json(
                "403 Forbidden",
                &serde_json::json!({"code": "LEAF-050", "message": "posts come only from the page's viewer"}),
            )
        } else {
            let mut body = vec![0; length];
            r.read_exact(&mut body).ok()?;
            match serde_json::from_slice::<Incoming>(&body)
                .map_err(|e| crate::errors::Refusal::new("LEAF-050", None, e.to_string()))
                .and_then(|ev| site.inbox.append(&ev))
            {
                Ok(e) => {
                    let out = json("200 OK", &serde_json::json!({"stored": true, "seq": e.seq}));
                    stored = Some(e);
                    out
                }
                Err(e) => json(
                    "400 Bad Request",
                    &serde_json::json!({"code": e.code, "message": e.message}),
                ),
            }
        }
    } else {
        json(
            "404 Not Found",
            &serde_json::json!({"message": "not found"}),
        )
    };
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        res.status,
        res.kind,
        res.body.len()
    );
    for (k, v) in &res.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    conn.write_all(head.as_bytes()).ok()?;
    conn.write_all(&res.body).ok()?;
    conn.flush().ok()?;
    stored
}

fn allowed(origin: &str, origins: &[String]) -> bool {
    let o = origin.trim_end_matches('/');
    origins.iter().any(|x| x.trim_end_matches('/') == o)
        || ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
            .iter()
            .any(|p| o.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::page_csp;

    #[test]
    fn the_page_is_served_with_its_policy_as_a_header() {
        let page = include_bytes!("../tests/leaf-conformance/pass/approve.html");
        assert_eq!(
            page_csp(page),
            format!("sandbox allow-scripts; {}", crate::csp(crate::runtime()))
        );
    }
}
