//! Where `serve` may listen (design 11.3).
//!
//! A phone needs HTTPS with a certificate it trusts, so `serve` never offers
//! plain HTTP beyond the computer itself. It listens on loopback, behind a
//! front end that terminates trusted HTTPS (the tailnet's own HTTPS, or a
//! reverse proxy the person runs). A wildcard or public address is always
//! refused. A private-interface address needs certificate files; that route
//! (design 11.3, "private CA on the phone") is designed, not built.

use std::net::{IpAddr, SocketAddr};

/// The default listener.
pub const DEFAULT: &str = "127.0.0.1:8737";

/// What kind of address a listener is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `127.0.0.0/8` or `::1`.
    Loopback,
    /// A private or tailnet range.
    Private,
    /// `0.0.0.0` or `::`.
    Wildcard,
    /// Anything else.
    Public,
}

/// Classify an address.
pub fn kind(ip: IpAddr) -> Kind {
    if ip.is_unspecified() {
        return Kind::Wildcard;
    }
    if ip.is_loopback() {
        return Kind::Loopback;
    }
    let private = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments()[0];
            (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    };
    if private { Kind::Private } else { Kind::Public }
}

/// Parse and check a listen address; `tls` says whether certificate files
/// are configured.
pub fn check(addr: &str, tls: bool) -> Result<SocketAddr, String> {
    let sa: SocketAddr = addr.parse().map_err(|_| {
        format!("serve: listen address {addr:?} is not <ip>:<port>\nfix: serve.listen: {DEFAULT}")
    })?;
    match kind(sa.ip()) {
        Kind::Loopback => Ok(sa),
        Kind::Wildcard => Err(format!(
            "serve: refusing the wildcard listen address {sa}\nwhy: it would answer on every interface, including public ones (design 11.3)\nfix: listen on {DEFAULT} and publish it with the tailnet's HTTPS front end (for example `tailscale serve`)"
        )),
        Kind::Public => Err(format!(
            "serve: refusing the public listen address {sa}\nwhy: the phone page is for the person's private network only (design 11.3)\nfix: listen on {DEFAULT} behind a private HTTPS front end"
        )),
        Kind::Private if !tls => Err(format!(
            "serve: refusing {sa} without TLS\nwhy: a phone app needs HTTPS, and plain HTTP is never offered beyond loopback (design 11.3)\nfix: listen on {DEFAULT} behind the tailnet's HTTPS front end"
        )),
        Kind::Private => Err(format!(
            "serve: a private-interface listener with serve.tls is designed, not built\nfix: listen on {DEFAULT} behind the tailnet's HTTPS front end (sa: {sa})"
        )),
    }
}

/// Check a declared origin: `https://<host>[:port]`, or `http://` only for a
/// loopback host (a browser on the same computer).
pub fn check_origin(origin: &str) -> Result<String, String> {
    let o = origin.trim().trim_end_matches('/');
    let fix =
        "fix: serve.origin: https://<this computer's tailnet name>, the address the phone opens";
    let (scheme, host) = o
        .split_once("://")
        .ok_or_else(|| format!("serve: origin {origin:?} has no scheme\n{fix}"))?;
    if host.is_empty() || host.contains('/') || host.contains('@') {
        return Err(format!(
            "serve: origin {origin:?} must be scheme://host[:port] only\n{fix}"
        ));
    }
    let name = host.rsplit_once(':').map_or(host, |(h, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    let loopback = matches!(name, "localhost" | "127.0.0.1" | "[::1]");
    match scheme {
        "https" => Ok(o.to_owned()),
        "http" if loopback => Ok(o.to_owned()),
        _ => Err(format!(
            "serve: origin {origin:?} is not HTTPS\nwhy: a phone installs and trusts the app only over HTTPS (design 11.3)\n{fix}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_listens_today() {
        assert!(check("127.0.0.1:8737", false).is_ok());
        assert!(check("[::1]:9000", false).is_ok());
        for (a, word) in [
            ("0.0.0.0:8737", "wildcard"),
            ("[::]:8737", "wildcard"),
            ("8.8.8.8:80", "public"),
            ("192.168.1.5:8737", "without TLS"),
            ("100.101.102.103:8737", "without TLS"),
            ("[fd00::1]:8737", "without TLS"),
            ("10.0.0.2:8737", "designed, not built"),
            ("localhost:8737", "is not <ip>:<port>"),
        ] {
            let tls = word == "designed, not built";
            let e = check(a, tls).unwrap_err();
            assert!(e.contains(word), "{a}: {e}");
        }
        assert_eq!(kind("100.128.0.1".parse().unwrap()), Kind::Public);
    }

    #[test]
    fn origins_are_https_or_loopback_http() {
        assert_eq!(
            check_origin("https://host-a.example.com/").unwrap(),
            "https://host-a.example.com"
        );
        assert!(check_origin("http://127.0.0.1:8737").is_ok());
        assert!(check_origin("http://localhost:8737").is_ok());
        assert!(check_origin("http://host-a.example.com").is_err());
        assert!(check_origin("host-a.example.com").is_err());
        assert!(check_origin("https://host-a.example.com/path").is_err());
        assert!(check_origin("https://u@host-a.example.com").is_err());
    }
}
