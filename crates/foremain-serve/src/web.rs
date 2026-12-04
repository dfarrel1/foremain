//! The app shell (design 11.2), embedded in the binary: HTML, CSS, one
//! JavaScript glue file, a service worker for the offline shell, the web app
//! manifest and the icon. The page holds no decision logic; it renders what
//! `/api/state` returns and sends the actions design 11.1 allows.

/// One embedded file.
#[derive(Debug, Clone, Copy)]
pub struct Asset {
    /// URL path.
    pub path: &'static str,
    /// `Content-Type`.
    pub content_type: &'static str,
    /// The bytes.
    pub body: &'static str,
}

/// Every file of the shell.
pub const ASSETS: &[Asset] = &[
    Asset {
        path: "/",
        content_type: "text/html; charset=utf-8",
        body: include_str!("../web/index.html"),
    },
    Asset {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_str!("../web/app.js"),
    },
    Asset {
        path: "/app.css",
        content_type: "text/css; charset=utf-8",
        body: include_str!("../web/app.css"),
    },
    Asset {
        path: "/sw.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_str!("../web/sw.js"),
    },
    Asset {
        path: "/manifest.webmanifest",
        content_type: "application/manifest+json",
        body: include_str!("../web/manifest.webmanifest"),
    },
    Asset {
        path: "/icon.svg",
        content_type: "image/svg+xml",
        body: include_str!("../web/icon.svg"),
    },
];

/// The asset at `path`.
pub fn asset(path: &str) -> Option<&'static Asset> {
    ASSETS.iter().find(|a| a.path == path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Design section 6: the page's JavaScript is glue under 250 lines
    /// (DOM, fetch, the service worker, Web Push registration); logic
    /// belongs in Rust.
    #[test]
    fn javascript_glue_stays_under_250_lines() {
        let lines: usize = ["/app.js", "/sw.js"]
            .iter()
            .map(|p| asset(p).expect("embedded").body.lines().count())
            .sum();
        assert!(
            lines < 250,
            "web/app.js and web/sw.js are {lines} lines; the budget is under 250 (design 6)"
        );
    }

    #[test]
    fn the_service_worker_shows_pushes_and_opens_their_link() {
        let sw = asset("/sw.js").unwrap().body;
        assert!(sw.contains("\"push\"") && sw.contains("showNotification"));
        assert!(sw.contains("\"notificationclick\"") && sw.contains("openWindow"));
        let app = asset("/app.js").unwrap().body;
        assert!(app.contains("pushManager.subscribe") && app.contains("/api/push/subscribe"));
    }
}
