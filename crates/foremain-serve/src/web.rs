//! The app shell (design 11.2), embedded in the binary: HTML, CSS, one
//! JavaScript glue file, a service worker for the offline shell, the web app
//! manifest and the icons.
//!
//! iOS takes the home-screen icon only as a PNG (`apple-touch-icon`, 180
//! px) and Android's install wants 192 and 512 px PNGs, so `icon.svg` is
//! also rendered, full-bleed because each platform applies its own mask:
//! `sed 's/ rx="96"//' icon.svg | rsvg-convert -w N -h N -b '#1f2933' -o icon-N.png`. The page holds no decision logic; it renders what
//! `/api/state` returns and sends the actions design 11.1 allows.

/// One embedded file.
#[derive(Debug, Clone, Copy)]
pub struct Asset {
    /// URL path.
    pub path: &'static str,
    /// `Content-Type`.
    pub content_type: &'static str,
    /// The bytes.
    pub body: &'static [u8],
}

/// Every file of the shell.
pub const ASSETS: &[Asset] = &[
    Asset {
        path: "/",
        content_type: "text/html; charset=utf-8",
        body: include_bytes!("../web/index.html"),
    },
    Asset {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../web/app.js"),
    },
    Asset {
        path: "/app.css",
        content_type: "text/css; charset=utf-8",
        body: include_bytes!("../web/app.css"),
    },
    Asset {
        path: "/sw.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../web/sw.js"),
    },
    Asset {
        path: "/manifest.webmanifest",
        content_type: "application/manifest+json",
        body: include_bytes!("../web/manifest.webmanifest"),
    },
    Asset {
        path: "/icon.svg",
        content_type: "image/svg+xml",
        body: include_bytes!("../web/icon.svg"),
    },
    Asset {
        path: "/icon-180.png",
        content_type: "image/png",
        body: include_bytes!("../web/icon-180.png"),
    },
    Asset {
        path: "/icon-192.png",
        content_type: "image/png",
        body: include_bytes!("../web/icon-192.png"),
    },
    Asset {
        path: "/icon-512.png",
        content_type: "image/png",
        body: include_bytes!("../web/icon-512.png"),
    },
    Asset {
        path: "/status",
        content_type: "text/html; charset=utf-8",
        body: include_bytes!("../web/status.html"),
    },
    Asset {
        path: "/status.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../web/status.js"),
    },
    Asset {
        path: "/status.css",
        content_type: "text/css; charset=utf-8",
        body: include_bytes!("../web/status.css"),
    },
];

/// The asset at `path`.
pub fn asset(path: &str) -> Option<&'static Asset> {
    ASSETS.iter().find(|a| a.path == path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(path: &str) -> &'static str {
        std::str::from_utf8(asset(path).expect("embedded").body).expect("UTF-8")
    }

    /// Width and height from a PNG's IHDR chunk.
    fn png_size(b: &[u8]) -> (u32, u32) {
        assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&b[12..16], b"IHDR");
        let n = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        (n(16), n(20))
    }

    /// iOS needs a PNG `apple-touch-icon`; the manifest names 192 and 512
    /// px PNGs for Android's install, maskable.
    #[test]
    fn home_screen_icons_are_pngs_of_the_stated_sizes() {
        for n in [180, 192, 512] {
            let a = asset(&format!("/icon-{n}.png")).unwrap();
            assert_eq!(a.content_type, "image/png");
            assert_eq!(png_size(a.body), (n, n));
        }
        let html = text("/");
        assert!(html.contains(r#"<link rel="apple-touch-icon" href="/icon-180.png">"#));
        let m: serde_json::Value = serde_json::from_str(text("/manifest.webmanifest")).unwrap();
        let icons = m["icons"].as_array().unwrap();
        for n in ["192x192", "512x512"] {
            assert!(
                icons
                    .iter()
                    .any(|i| i["sizes"] == n && i["type"] == "image/png"),
                "{n}"
            );
        }
        for i in icons {
            assert!(asset(i["src"].as_str().unwrap()).is_some(), "{i}");
        }
        let sw = text("/sw.js");
        assert!(sw.contains("/icon-180.png") && sw.contains("/icon-192.png"));
    }

    /// Design section 6: the page's JavaScript is glue under 250 lines
    /// (DOM, fetch, the service worker, Web Push registration); logic
    /// belongs in Rust.
    #[test]
    fn javascript_glue_stays_under_250_lines() {
        let lines: usize = ["/app.js", "/sw.js"]
            .iter()
            .map(|p| text(p).lines().count())
            .sum();
        assert!(
            lines < 250,
            "web/app.js and web/sw.js are {lines} lines; the budget is under 250 (design 6)"
        );
    }

    /// Design 50.5: the status page's script only swaps in the board the
    /// server renders and counts ages up, under 100 lines; the page loads
    /// nothing inline and nothing from elsewhere.
    #[test]
    fn the_status_page_is_glue_over_the_rendered_board() {
        let js = text("/status.js");
        assert!(
            js.lines().count() < 100,
            "web/status.js is {} lines; the budget is under 100 (design 50.5)",
            js.lines().count()
        );
        assert!(js.contains("/api/status/stream") && js.contains("X-Foremain-Device"));
        let html = text("/status");
        assert!(html.contains(r#"src="/status.js""#) && html.contains(r#"href="/status.css""#));
        assert!(!html.contains("<style") && !html.contains("<script>"));
        assert!(!html.contains("http://") && !html.contains("https://"));
        assert!(!text("/status.css").contains("url("));
    }

    #[test]
    fn the_service_worker_shows_pushes_and_opens_their_link() {
        let sw = text("/sw.js");
        assert!(sw.contains("\"push\"") && sw.contains("showNotification"));
        assert!(sw.contains("\"notificationclick\"") && sw.contains("openWindow"));
        let app = text("/app.js");
        assert!(app.contains("pushManager.subscribe") && app.contains("/api/push/subscribe"));
    }
}
