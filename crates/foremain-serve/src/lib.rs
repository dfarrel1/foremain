//! `foremain serve` (design 11): the phone page.
//!
//! One computer serves an installable web app (PWA) that shows every session,
//! the needs-you queue with one-tap answers, and the bus, and takes the few
//! non-destructive actions design 11.1 lists. This crate holds the parts that
//! do not depend on where the data comes from:
//!
//! - [`listen`]: which listen addresses are allowed (loopback; never a
//!   wildcard or public address).
//! - [`devices`]: pairing codes and device keys, stored as hashes.
//! - [`gate`]: per-request checks: origin, nonce and time, rate limits.
//! - [`server`]: the HTTP routes, over a [`server::Backend`] that the
//!   `foremain` binary implements from the session registry, asks and bus.
//! - [`web`]: the app shell, embedded in the binary.

pub mod devices;
pub mod gate;
pub mod listen;
pub mod push;
pub mod server;
pub mod web;
pub mod webpush;

/// Seconds since the Unix epoch.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `n` random bytes as lowercase hex.
pub fn random_hex(n: usize) -> Result<String, String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| format!("no system randomness: {e}"))?;
    Ok(hex::encode(buf))
}

/// SHA-256 of `s`, as lowercase hex.
pub fn sha256_hex(s: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(s.as_bytes()))
}

/// `text` as a QR code drawn with Unicode half blocks, for a terminal.
pub fn qr(text: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| format!("QR code: {e}"))?;
    Ok(code
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}
