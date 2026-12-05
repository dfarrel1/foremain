//! Web Push (design 11.4): the application server's side, with no push
//! library.
//!
//! - VAPID (RFC 8292): a P-256 key pair generated on this computer and kept
//!   in `serve/vapid.json` (mode 0600). Each push carries an ES256 JWT for
//!   the push service's origin, signed with it, and the public key.
//! - Message encryption (RFC 8291, `aes128gcm` of RFC 8188): a fresh
//!   ephemeral key and salt per message, one record, so only the phone that
//!   subscribed can read the payload; the push service sees ciphertext.
//! - Subscriptions: one or more per paired device, in
//!   `serve/push-subscriptions.json` (`serve-push.v1`). A subscription is
//!   sent to only while its device is paired and not revoked.
//!
//! A subscription's endpoint is a URL the phone chose, and `serve` will POST
//! to it, so only the known push services' hosts (and any the person adds
//! in `serve.push.web.hosts`) are accepted: a paired phone cannot point the
//! server at an address inside the private network.

use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use foremain_sys::fsx::{self, Durability, Mode};
use p256::ecdsa::signature::Signer;
use p256::elliptic_curve::sec1::ToSec1Point;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The push services' hosts accepted by default: a subscription endpoint's
/// host must be one of these or end in `.` and one of these.
pub const PUSH_HOSTS: &[&str] = &[
    // Chrome and Android.
    "fcm.googleapis.com",
    // Safari and iOS 16.4+ home-screen apps (`web.push.apple.com`).
    "push.apple.com",
    // Firefox.
    "push.services.mozilla.com",
    // Edge.
    "notify.windows.com",
];

/// Seconds a push service keeps an undelivered message: an ask may wait
/// for the person all day.
pub const TTL_SECS: u32 = 12 * 3600;

/// Seconds a VAPID JWT is valid (RFC 8292 allows at most 24 hours).
pub const JWT_SECS: i64 = 12 * 3600;

/// The record size written into the `aes128gcm` header.
const RECORD_SIZE: u32 = 4096;

fn b64d(what: &str, s: &str) -> Result<Vec<u8>, String> {
    B64.decode(s.trim().trim_end_matches('='))
        .map_err(|e| format!("{what} is not base64url: {e}"))
}

fn public_bytes(secret: &p256::SecretKey) -> Vec<u8> {
    secret
        .public_key()
        .as_affine()
        .to_sec1_point(false)
        .as_bytes()
        .to_vec()
}

/// This server's VAPID key.
#[derive(Clone)]
pub struct Vapid {
    secret: p256::SecretKey,
}

impl std::fmt::Debug for Vapid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vapid")
            .field("public", &self.public_b64())
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct VapidFile {
    schema: String,
    private_key: String,
    public_key: String,
}

const VAPID_SCHEMA: &str = "serve-vapid.v1";

/// A new random P-256 secret key.
fn random_secret() -> Result<p256::SecretKey, String> {
    // A random 32-byte string is a valid scalar except with probability
    // about 2^-32; draw again in that case.
    for _ in 0..8 {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| format!("no system randomness: {e}"))?;
        if let Ok(s) = p256::SecretKey::from_slice(&b) {
            return Ok(s);
        }
    }
    Err("could not draw a P-256 key".to_owned())
}

impl Vapid {
    /// A new random key.
    pub fn generate() -> Result<Self, String> {
        Ok(Vapid {
            secret: random_secret()?,
        })
    }

    /// The key from its base64url private scalar.
    pub fn from_private(b64: &str) -> Result<Self, String> {
        let b = b64d("VAPID private key", b64)?;
        let secret = p256::SecretKey::from_slice(&b)
            .map_err(|_| "VAPID private key is not a P-256 scalar".to_owned())?;
        Ok(Vapid { secret })
    }

    /// The public key, uncompressed (65 bytes), base64url: the page passes
    /// it to `PushManager.subscribe` as `applicationServerKey`.
    pub fn public_b64(&self) -> String {
        B64.encode(public_bytes(&self.secret))
    }

    /// The key in `dir/vapid.json`, made on first use.
    pub fn load_or_create(dir: &Path) -> Result<Self, String> {
        let p = dir.join("vapid.json");
        match fsx::read_limited(&p, 64 * 1024) {
            Ok(b) => {
                let f: VapidFile =
                    serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
                if f.schema != VAPID_SCHEMA {
                    return Err(format!(
                        "{}: schema {:?}, expected {VAPID_SCHEMA}",
                        p.display(),
                        f.schema
                    ));
                }
                Self::from_private(&f.private_key).map_err(|e| format!("{}: {e}", p.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let v = Self::generate()?;
                let f = VapidFile {
                    schema: VAPID_SCHEMA.to_owned(),
                    private_key: B64.encode(v.secret.to_bytes()),
                    public_key: v.public_b64(),
                };
                fsx::ensure_private_dir(dir)
                    .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
                let mut text = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
                text.push(b'\n');
                fsx::write_atomic(&p, &text, Mode::Private, Durability::Durable)
                    .map_err(|e| format!("could not write {}: {e}", p.display()))?;
                Ok(v)
            }
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// The ES256 JWT of RFC 8292 for `aud` (the push service's origin),
    /// expiring at `exp`, naming `sub` as the contact (the page's origin).
    pub fn jwt(&self, aud: &str, exp: i64, sub: &str) -> String {
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(
            serde_json::json!({ "aud": aud, "exp": exp, "sub": sub })
                .to_string()
                .as_bytes(),
        );
        let input = format!("{header}.{claims}");
        let key = p256::ecdsa::SigningKey::from(&self.secret);
        let sig: p256::ecdsa::Signature = key.sign(input.as_bytes());
        format!("{input}.{}", B64.encode(sig.to_bytes()))
    }

    /// The `Authorization` header for a push to `endpoint` (RFC 8292
    /// section 3).
    pub fn authorization(&self, endpoint: &str, sub: &str, now: i64) -> Result<String, String> {
        let aud = audience(endpoint)?;
        Ok(format!(
            "vapid t={}, k={}",
            self.jwt(&aud, now + JWT_SECS, sub),
            self.public_b64()
        ))
    }
}

/// The origin (`https://host[:port]`) of a push endpoint: the JWT's `aud`.
pub fn audience(endpoint: &str) -> Result<String, String> {
    let (scheme, rest) = endpoint
        .split_once("://")
        .ok_or_else(|| format!("push endpoint {endpoint:?} is not a URL"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err(format!("push endpoint {endpoint:?} has no host"));
    }
    Ok(format!("{scheme}://{host}"))
}

fn hmac(key: &[u8], data: &[&[u8]]) -> [u8; 32] {
    use hkdf::hmac::{Hmac, Mac};
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    for d in data {
        m.update(d);
    }
    m.finalize().into_bytes().into()
}

/// Encrypt `plaintext` for a subscription (RFC 8291 section 3.4) with the
/// given sender key and salt; [`encrypt`] draws both at random. Returns the
/// `aes128gcm` body: salt, record size, the sender's public key, then one
/// record.
pub fn encrypt_with(
    ua_public: &[u8],
    auth_secret: &[u8],
    plaintext: &[u8],
    as_secret: &p256::SecretKey,
    salt: &[u8; 16],
) -> Result<Vec<u8>, String> {
    if auth_secret.len() != 16 {
        return Err(format!(
            "push subscription auth secret is {} bytes, expected 16",
            auth_secret.len()
        ));
    }
    let ua = p256::PublicKey::from_sec1_bytes(ua_public)
        .map_err(|_| "push subscription key is not a P-256 point".to_owned())?;
    let ua_bytes = ua.as_affine().to_sec1_point(false).as_bytes().to_vec();
    let as_public = public_bytes(as_secret);
    if plaintext.len() + 1 + 16 + 86 > RECORD_SIZE as usize {
        return Err(format!(
            "push payload is {} bytes; one record holds at most {}",
            plaintext.len(),
            RECORD_SIZE as usize - 1 - 16 - 86
        ));
    }
    let ecdh = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua.as_affine());
    // IKM = HKDF(auth_secret, ecdh_secret, "WebPush: info" 0 ua as, 32).
    let prk_key = hmac(auth_secret, &[ecdh.raw_secret_bytes().as_slice()]);
    let ikm = hmac(
        &prk_key,
        &[b"WebPush: info\0", &ua_bytes, &as_public, &[1u8]],
    );
    let prk = hmac(salt, &[&ikm]);
    let cek = hmac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1u8]]);
    let nonce = hmac(&prk, &[b"Content-Encoding: nonce\0", &[1u8]]);
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(&cek[..16]).map_err(|e| e.to_string())?;
    let mut padded = plaintext.to_vec();
    // The last (and only) record's delimiter.
    padded.push(2);
    let sealed = cipher
        .encrypt(
            &aes_gcm::Nonce::try_from(&nonce[..12]).map_err(|_| "nonce length".to_owned())?,
            padded.as_slice(),
        )
        .map_err(|_| "push payload encryption failed".to_owned())?;
    let mut out = Vec::with_capacity(86 + sealed.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(u8::try_from(as_public.len()).unwrap_or(65));
    out.extend_from_slice(&as_public);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Encrypt `plaintext` for the subscription `(p256dh, auth)` with a fresh
/// sender key and salt.
pub fn encrypt(ua_public: &[u8], auth_secret: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| format!("no system randomness: {e}"))?;
    encrypt_with(ua_public, auth_secret, plaintext, &random_secret()?, &salt)
}

/// One push request for the backend to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRequest {
    /// The subscription's endpoint.
    pub endpoint: String,
    /// Headers: `TTL`, `Urgency`, `Content-Encoding`, `Content-Type`,
    /// `Authorization`.
    pub headers: Vec<(String, String)>,
    /// The encrypted body.
    pub body: Vec<u8>,
}

/// The encrypted request carrying `payload` to `sub`.
pub fn request(
    vapid: &Vapid,
    sub: &Subscription,
    payload: &[u8],
    contact: &str,
    now: i64,
) -> Result<PushRequest, String> {
    let body = encrypt(
        &b64d("push subscription key", &sub.p256dh)?,
        &b64d("push subscription auth", &sub.auth)?,
        payload,
    )?;
    let h = |k: &str, v: String| (k.to_owned(), v);
    Ok(PushRequest {
        endpoint: sub.endpoint.clone(),
        headers: vec![
            h("TTL", TTL_SECS.to_string()),
            h("Urgency", "high".into()),
            h("Content-Encoding", "aes128gcm".into()),
            h("Content-Type", "application/octet-stream".into()),
            h(
                "Authorization",
                vapid.authorization(&sub.endpoint, contact, now)?,
            ),
        ],
        body,
    })
}

/// One browser's push subscription, bound to a paired device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    /// The device id (`phone:<id>` on the bus).
    pub device: String,
    /// The push service URL the browser gave.
    pub endpoint: String,
    /// The browser's P-256 public key, base64url.
    pub p256dh: String,
    /// The browser's 16-byte auth secret, base64url.
    pub auth: String,
    /// Unix seconds.
    pub created: i64,
}

/// `push-subscriptions.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsFile {
    /// Always `serve-push.v1`.
    pub schema: String,
    /// Every stored subscription.
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
}

/// The schema name of `push-subscriptions.json`.
pub const SUBS_SCHEMA: &str = "serve-push.v1";

/// Subscriptions a device may hold (one per browser profile; a phone has
/// one or two).
pub const MAX_PER_DEVICE: usize = 4;

/// Check a subscription the page sent: an HTTPS endpoint on an accepted
/// host (`http` only on loopback, for a local test push service), a P-256
/// key and a 16-byte auth secret.
pub fn check(endpoint: &str, p256dh: &str, auth: &str, hosts: &[String]) -> Result<(), String> {
    let fix = "fix: subscribe from the phone's browser; a self-hosted push service's host goes in serve.push.web.hosts";
    let (scheme, rest) = endpoint
        .split_once("://")
        .ok_or_else(|| format!("push endpoint is not a URL\n{fix}"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit_once(':')
        .filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit()))
        .map_or(authority, |(h, _)| h)
        .to_ascii_lowercase();
    // A loopback endpoint reaches this computer's own services, so it is
    // refused unless the person listed that exact host (a local test push
    // service); only then is plain http allowed.
    let loopback = host == "localhost"
        || host == "[::1]"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback());
    let listed = hosts.iter().any(|h| h.eq_ignore_ascii_case(&host));
    if loopback && !listed {
        return Err(format!(
            "push endpoint {host:?} is on this computer\nwhy: serve POSTs to the endpoint, and a loopback address would reach local services\nfix: list {host:?} in serve.push.web.hosts only for a local test push service"
        ));
    }
    match scheme {
        "https" => {}
        "http" if loopback => {}
        _ => return Err(format!("push endpoint must be https, got {scheme}\n{fix}")),
    }
    if endpoint.len() > 1024 || authority.contains('@') {
        return Err(format!("push endpoint refused\n{fix}"));
    }
    let known = PUSH_HOSTS
        .iter()
        .map(|s| (*s).to_owned())
        .chain(hosts.iter().map(|h| h.to_ascii_lowercase()));
    let ok = known
        .clone()
        .any(|k| host == k || host.ends_with(&format!(".{k}")));
    if !ok {
        return Err(format!(
            "push endpoint host {host:?} is not a known push service\nwhy: serve POSTs to the endpoint, so it accepts only push services' hosts\n{fix}"
        ));
    }
    let key = b64d("push subscription key", p256dh)?;
    p256::PublicKey::from_sec1_bytes(&key)
        .map_err(|_| "push subscription key is not a P-256 point".to_owned())?;
    if b64d("push subscription auth", auth)?.len() != 16 {
        return Err("push subscription auth secret must be 16 bytes".to_owned());
    }
    Ok(())
}

/// The subscription store under one directory (`.../foremain/serve`).
#[derive(Debug, Clone)]
pub struct Subs {
    dir: PathBuf,
}

impl Subs {
    /// The store in `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Subs { dir: dir.into() }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("push-subscriptions.json")
    }

    /// The file as stored; empty when there is none.
    pub fn load(&self) -> Result<SubsFile, String> {
        match fsx::read_limited(&self.file(), 1024 * 1024) {
            Ok(b) => {
                let f: SubsFile = serde_json::from_slice(&b)
                    .map_err(|e| format!("{}: {e}", self.file().display()))?;
                if f.schema != SUBS_SCHEMA {
                    return Err(format!(
                        "{}: schema {:?}, expected {SUBS_SCHEMA}",
                        self.file().display(),
                        f.schema
                    ));
                }
                Ok(f)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SubsFile {
                schema: SUBS_SCHEMA.to_owned(),
                subscriptions: Vec::new(),
            }),
            Err(e) => Err(format!("{}: {e}", self.file().display())),
        }
    }

    fn update(&self, f: impl FnOnce(&mut Vec<Subscription>)) -> Result<(), String> {
        fsx::ensure_private_dir(&self.dir)
            .map_err(|e| format!("could not create {}: {e}", self.dir.display()))?;
        let lock_path = self.dir.join("push-subscriptions.lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("could not open {}: {e}", lock_path.display()))?;
        lock.lock()
            .map_err(|e| format!("could not lock {}: {e}", lock_path.display()))?;
        let mut file = self.load()?;
        f(&mut file.subscriptions);
        let mut text = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        text.push(b'\n');
        fsx::write_atomic(&self.file(), &text, Mode::Private, Durability::Durable)
            .map_err(|e| format!("could not write {}: {e}", self.file().display()))
    }

    /// Store `sub`, replacing any with the same endpoint; a device keeps
    /// its newest [`MAX_PER_DEVICE`].
    pub fn add(&self, sub: Subscription) -> Result<(), String> {
        self.update(|v| {
            v.retain(|s| s.endpoint != sub.endpoint);
            let mut mine: Vec<usize> = (0..v.len())
                .filter(|&i| v[i].device == sub.device)
                .collect();
            while mine.len() >= MAX_PER_DEVICE {
                let i = mine.remove(0);
                v.remove(i);
                for j in &mut mine {
                    *j -= 1;
                }
            }
            v.push(sub);
        })
    }

    /// Drop the subscription at `endpoint` (of `device`, when given).
    pub fn remove(&self, endpoint: &str, device: Option<&str>) -> Result<(), String> {
        self.update(|v| {
            v.retain(|s| s.endpoint != endpoint || device.is_some_and(|d| d != s.device));
        })
    }

    /// Keep only the subscriptions of `active` devices; returns those.
    pub fn active(&self, active: &[String]) -> Result<Vec<Subscription>, String> {
        let f = self.load()?;
        if f.subscriptions.iter().any(|s| !active.contains(&s.device)) {
            self.update(|v| v.retain(|s| active.contains(&s.device)))?;
        }
        Ok(f.subscriptions
            .into_iter()
            .filter(|s| active.contains(&s.device))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Vec<u8> {
        B64.decode(s.replace([' ', '\n'], "")).unwrap()
    }

    /// RFC 8291 section 5 and appendix A.
    #[test]
    fn rfc8291_example_encrypts_byte_for_byte() {
        let plaintext = d("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24");
        let as_private = d("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw");
        let ua_public = d(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let salt: [u8; 16] = d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let auth = d("BTBZMqHH6r4Tts7J_aSIgg");
        let secret = p256::SecretKey::from_slice(&as_private).unwrap();
        assert_eq!(
            public_bytes(&secret),
            d(
                "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
            )
        );
        let out = encrypt_with(&ua_public, &auth, &plaintext, &secret, &salt).unwrap();
        let header = d(
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        );
        let ciphertext =
            d("8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ");
        assert_eq!(out.len(), 86 + ciphertext.len());
        assert_eq!(&out[..86], header.as_slice());
        assert_eq!(&out[86..], ciphertext.as_slice());
    }

    #[test]
    fn vapid_jwt_verifies_with_its_public_key() {
        use p256::ecdsa::signature::Verifier;
        let v = Vapid::generate().unwrap();
        let auth = v
            .authorization(
                "https://fcm.googleapis.com/fcm/send/abc",
                "https://host-a.example.com",
                1000,
            )
            .unwrap();
        let (t, k) = auth
            .strip_prefix("vapid t=")
            .unwrap()
            .split_once(", k=")
            .unwrap();
        assert_eq!(k, v.public_b64());
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value = serde_json::from_slice(&d(parts[0])).unwrap();
        assert_eq!(header["alg"], "ES256");
        let claims: serde_json::Value = serde_json::from_slice(&d(parts[1])).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["exp"], 1000 + JWT_SECS);
        assert_eq!(claims["sub"], "https://host-a.example.com");
        let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(&d(k)).unwrap();
        let sig = p256::ecdsa::Signature::from_slice(&d(parts[2])).unwrap();
        key.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
            .unwrap();
    }

    #[test]
    fn vapid_key_is_made_once_and_kept_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("serve");
        let a = Vapid::load_or_create(&dir).unwrap();
        let b = Vapid::load_or_create(&dir).unwrap();
        assert_eq!(a.public_b64(), b.public_b64());
        assert_eq!(d(&a.public_b64()).len(), 65);
        let mode = std::fs::metadata(dir.join("vapid.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn endpoints_must_be_known_push_services() {
        let key = Vapid::generate().unwrap().public_b64();
        let auth = B64.encode([7u8; 16]);
        let ok = |e: &str| check(e, &key, &auth, &[]);
        assert!(ok("https://fcm.googleapis.com/fcm/send/x").is_ok());
        assert!(ok("https://web.push.apple.com/QX").is_ok());
        assert!(ok("https://updates.push.services.mozilla.com/wpush/v2/x").is_ok());
        assert!(ok("https://wns2-by3p.notify.windows.com/w/?token=x").is_ok());
        for bad in [
            "https://evil.example.com/x",
            "https://push.apple.com.evil.example.com/x",
            "https://user@fcm.googleapis.com/x", // no-personal: allow (a URL with credentials)
            "http://fcm.googleapis.com/x",
            "http://10.0.0.5/x",
            "file:///etc/passwd",
            "fcm.googleapis.com",
        ] {
            assert!(ok(bad).is_err(), "{bad} accepted");
        }
        // Loopback is refused by default, on either scheme.
        for local in [
            "http://127.0.0.1:9000/p/1",
            "https://127.0.0.1/p/1",
            "http://127.9.9.9/p/1",
            "http://localhost:8737/api/state",
            "http://[::1]:8737/p",
        ] {
            let e = ok(local).unwrap_err();
            assert!(
                e.contains("is on this computer") || e.contains("not a known"),
                "{local}: {e}"
            );
        }
        let local = vec!["127.0.0.1".to_owned()];
        assert!(check("http://127.0.0.1:9000/p/1", &key, &auth, &local).is_ok());
        assert!(check("http://127.0.0.1:9000/p/1", &key, &auth, &[]).is_err());
        assert!(check("https://fcm.googleapis.com/x", "AAAA", &auth, &[]).is_err());
        let short = B64.encode([1u8; 8]);
        assert!(check("https://fcm.googleapis.com/x", &key, &short, &[]).is_err());
    }

    #[test]
    fn subscriptions_are_per_device_and_follow_revocation() {
        let t = tempfile::tempdir().unwrap();
        let s = Subs::new(t.path().join("serve"));
        let sub = |dev: &str, n: u32| Subscription {
            device: dev.into(),
            endpoint: format!("https://fcm.googleapis.com/{dev}/{n}"),
            p256dh: "k".into(),
            auth: "a".into(),
            created: i64::from(n),
        };
        for n in 0..6 {
            s.add(sub("d1", n)).unwrap();
        }
        s.add(sub("d2", 0)).unwrap();
        s.add(sub("d2", 0)).unwrap();
        let all = s.load().unwrap().subscriptions;
        assert_eq!(
            all.iter().filter(|x| x.device == "d1").count(),
            MAX_PER_DEVICE
        );
        assert_eq!(all.iter().filter(|x| x.device == "d2").count(), 1);
        assert!(
            all.iter()
                .all(|x| x.endpoint != "https://fcm.googleapis.com/d1/0")
        );
        // d1 is revoked: only d2's remain, and d1's are dropped from the file.
        let live = s.active(&["d2".to_owned()]).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(s.load().unwrap().subscriptions.len(), 1);
        // Another device cannot drop d2's subscription.
        s.remove("https://fcm.googleapis.com/d2/0", Some("d1"))
            .unwrap();
        assert_eq!(s.load().unwrap().subscriptions.len(), 1);
        s.remove("https://fcm.googleapis.com/d2/0", Some("d2"))
            .unwrap();
        assert_eq!(s.load().unwrap().subscriptions.len(), 0);
    }
}
