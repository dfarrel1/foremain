//! Transport security (docs/design.md section 11): the party certificate
//! authority, machine certificates, and the Zenoh TLS and access-control
//! settings the daemon generates for each session. Nothing here touches the
//! network.

use crate::core::{
    DaemonConfig, KEY_ROOT, Machine, Trust, config_dir, format_ts, now_secs, valid_name,
};
use anyhow::{Context, Result, anyhow, bail};
use foremain_core::team::{TeamView, pem_fingerprint};
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DistinguishedName,
    DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType, SerialNumber,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use x509_parser::prelude::*;

pub const CA_KEY: &str = "ca.key";
pub const CA_CERT: &str = "ca.crt";
pub const MACHINE_KEY: &str = "machine.key";
pub const MACHINE_CSR: &str = "machine.csr";
pub const MACHINE_CERT: &str = "machine.crt";
pub const PARTIES_DIR: &str = "parties";

/// Days a certificate authority is valid for.
pub const CA_DAYS: i64 = 3650;
/// Default days a machine certificate is valid for.
pub const MACHINE_DAYS: i64 = 825;
/// `abusd check` warns when a certificate expires within this many days.
pub const WARN_DAYS: i64 = 30;

/// The Zenoh messages a generated rule allows. `delete` is never allowed:
/// events are immutable.
pub const ALLOWED_MESSAGES: [&str; 8] = [
    "put",
    "declare_subscriber",
    "query",
    "declare_queryable",
    "reply",
    "liveliness_token",
    "declare_liveliness_subscriber",
    "liveliness_query",
];

pub fn tls_dir() -> Result<PathBuf> {
    Ok(config_dir()?.join("tls"))
}

/// The certificate common name of a computer: `<party>.<machine>`.
pub fn common_name(party: &str, machine: &str) -> String {
    format!("{party}.{machine}")
}

// ---------- files ----------

/// Writes a new file with the given mode; refuses to overwrite. Missing
/// directories are made 0700, so another user on the computer cannot list
/// the certificates and keys (design 39.8).
fn write_new(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    if let Some(d) = path.parent() {
        foremain_sys::fsx::ensure_private_dir(d)?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let mut f = opts
        .open(path)
        .with_context(|| format!("create {} (it must not exist yet)", path.display()))?;
    f.write_all(data)?;
    Ok(())
}

/// Replaces a file atomically with the given mode.
fn write_replace(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    write_new(&tmp, data, mode)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    let mut s = String::new();
    fs::File::open(path)
        .with_context(|| format!("open {}", path.display()))?
        .read_to_string(&mut s)?;
    Ok(s)
}

#[cfg(unix)]
fn mode_of(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}
#[cfg(not(unix))]
fn mode_of(_: &Path) -> Option<u32> {
    None
}

fn now_odt() -> ::time::OffsetDateTime {
    ::time::OffsetDateTime::now_utc()
}

fn random_serial() -> Result<SerialNumber> {
    let mut b = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[0] &= 0x7f; // positive
    Ok(SerialNumber::from_slice(&b))
}

// ---------- parsed certificates ----------

/// What the daemon needs to know about one PEM certificate.
#[derive(Debug, Clone)]
pub struct CertInfo {
    pub der: Vec<u8>,
    pub cn: String,
    pub not_after: i64,
    pub is_ca: bool,
}

pub fn load_cert(path: &Path) -> Result<CertInfo> {
    let text = read(path)?;
    let (_, pem) = parse_x509_pem(text.as_bytes())
        .map_err(|e| anyhow!("{}: not a PEM certificate: {e}", path.display()))?;
    let der = pem.contents;
    let (_, cert) = X509Certificate::from_der(&der)
        .map_err(|e| anyhow!("{}: bad certificate: {e}", path.display()))?;
    let cn = cert
        .subject()
        .iter_common_name()
        .next()
        .and_then(|c| c.as_str().ok())
        .unwrap_or("")
        .to_string();
    let not_after = cert.validity().not_after.timestamp();
    let is_ca = cert.is_ca();
    Ok(CertInfo {
        der: der.clone(),
        cn,
        not_after,
        is_ca,
    })
}

fn x509(info: &CertInfo) -> Result<X509Certificate<'_>> {
    Ok(X509Certificate::from_der(&info.der)
        .map_err(|e| anyhow!("bad certificate: {e}"))?
        .1)
}

/// Checks that `leaf` was issued and signed by `ca` and is valid now.
pub fn verify_chain(leaf: &CertInfo, ca: &CertInfo) -> Result<()> {
    let l = x509(leaf)?;
    let c = x509(ca)?;
    if !ca.is_ca {
        bail!("the authority certificate is not a CA certificate");
    }
    if l.issuer() != c.subject() {
        bail!("issued by {}, not by {}", l.issuer(), c.subject());
    }
    l.verify_signature(Some(c.public_key()))
        .map_err(|_| anyhow!("its signature does not verify with the authority's key"))?;
    let now = now_secs();
    if l.validity().not_before.timestamp() > now {
        bail!(
            "not valid before {}",
            format_ts(l.validity().not_before.timestamp())
        );
    }
    if leaf.not_after <= now {
        bail!("expired at {}", format_ts(leaf.not_after));
    }
    Ok(())
}

/// Checks that a CA certificate is self-signed, a CA, and valid now.
pub fn verify_ca(ca: &CertInfo) -> Result<()> {
    let c = x509(ca)?;
    if !ca.is_ca {
        bail!("not a CA certificate");
    }
    c.verify_signature(None)
        .map_err(|_| anyhow!("not self-signed"))?;
    if ca.not_after <= now_secs() {
        bail!("expired at {}", format_ts(ca.not_after));
    }
    Ok(())
}

fn key_matches_cert(key: &KeyPair, cert: &CertInfo) -> Result<bool> {
    let c = x509(cert)?;
    Ok(c.public_key().subject_public_key.data.as_ref() == key.public_key_raw())
}

/// The party a CA certificate was made for (its organization name).
pub fn ca_party(ca: &CertInfo) -> Option<String> {
    let c = x509(ca).ok()?;
    c.subject()
        .iter_organization()
        .next()
        .and_then(|o| o.as_str().ok())
        .map(String::from)
}

// ---------- commands ----------

/// `abusd tls ca`: creates this party's certificate authority.
pub fn cmd_ca(m: &Machine) -> Result<()> {
    let dir = tls_dir()?;
    let (kp, cp) = (dir.join(CA_KEY), dir.join(CA_CERT));
    if kp.exists() || cp.exists() {
        bail!(
            "{} or {} already exists; a party has one authority",
            kp.display(),
            cp.display()
        );
    }
    let key = KeyPair::generate()?;
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, format!("{} agent-bus CA", m.party));
    dn.push(DnType::OrganizationName, m.party.clone());
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    p.not_before = now_odt() - ::time::Duration::hours(1);
    p.not_after = now_odt() + ::time::Duration::days(CA_DAYS);
    p.serial_number = Some(random_serial()?);
    let cert = p.self_signed(&key)?;
    write_new(&kp, key.serialize_pem().as_bytes(), 0o600)?;
    write_new(&cp, cert.pem().as_bytes(), 0o644)?;
    println!(
        "abusd: created the certificate authority of party {}",
        m.party
    );
    println!(
        "  key:         {} (mode 0600; it never leaves this computer)",
        kp.display()
    );
    println!(
        "  certificate: {} (copy it to each of this party's computers)",
        cp.display()
    );
    Ok(())
}

/// `abusd tls request`: creates this computer's private key (if absent) and a
/// signing request for `<party>.<machine>`.
pub fn cmd_request(m: &Machine) -> Result<()> {
    let dir = tls_dir()?;
    let (kp, rp) = (dir.join(MACHINE_KEY), dir.join(MACHINE_CSR));
    let key = if kp.exists() {
        KeyPair::from_pem(&read(&kp)?).with_context(|| format!("read {}", kp.display()))?
    } else {
        let k = KeyPair::generate()?;
        write_new(&kp, k.serialize_pem().as_bytes(), 0o600)?;
        k
    };
    let cn = common_name(&m.party, &m.machine);
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn.clone());
    p.distinguished_name = dn;
    let csr = p.serialize_request(&key)?;
    write_replace(&rp, csr.pem()?.as_bytes(), 0o644)?;
    println!("abusd: signing request for {cn}");
    println!(
        "  key:     {} (mode 0600; it never leaves this computer)",
        kp.display()
    );
    println!("  request: {}", rp.display());
    println!(
        "  next:    copy the request to the computer that holds the {} authority and run",
        m.party
    );
    println!("           abusd tls sign <request>");
    Ok(())
}

/// `abusd tls sign`: signs a request with this party's authority.
pub fn cmd_sign(m: &Machine, csr_path: &Path, out: Option<&Path>, days: i64) -> Result<()> {
    let dir = tls_dir()?;
    let ca_key = KeyPair::from_pem(
        &read(&dir.join(CA_KEY)).context("this computer holds no authority (abusd tls ca)")?,
    )?;
    let ca_pem = read(&dir.join(CA_CERT))?;
    let ca_info = load_cert(&dir.join(CA_CERT))?;
    verify_ca(&ca_info)?;
    if ca_party(&ca_info).as_deref() != Some(m.party.as_str()) {
        bail!(
            "the authority in {} is not party {}'s",
            dir.display(),
            m.party
        );
    }
    let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key)?;
    let mut csr = CertificateSigningRequestParams::from_pem(&read(csr_path)?)
        .map_err(|e| anyhow!("{}: not a valid signing request: {e}", csr_path.display()))?;
    let cn = csr
        .params
        .distinguished_name
        .get(&DnType::CommonName)
        .and_then(|v| match v {
            rcgen::DnValue::Utf8String(s) => Some(s.clone()),
            rcgen::DnValue::PrintableString(s) => Some(s.as_str().to_string()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("the request has no common name"))?;
    let (party, machine) = cn
        .split_once('.')
        .ok_or_else(|| anyhow!("common name {cn:?} is not <party>.<machine>"))?;
    if party != m.party {
        bail!(
            "common name {cn} belongs to party {party}; this authority signs only for {}",
            m.party
        );
    }
    if machine.is_empty()
        || !machine.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
    {
        bail!("machine name in {cn:?} is not valid");
    }
    // Only the public key and the name come from the request.
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn.clone());
    p.distinguished_name = dn;
    if cn
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
    {
        p.subject_alt_names = vec![SanType::DnsName(cn.clone().try_into()?)];
    }
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    p.use_authority_key_identifier_extension = true;
    p.not_before = now_odt() - ::time::Duration::hours(1);
    p.not_after = now_odt() + ::time::Duration::days(days.max(1));
    p.serial_number = Some(random_serial()?);
    csr.params = p;
    let cert = csr.signed_by(&issuer)?;
    let out = out.map_or_else(|| PathBuf::from(format!("{cn}.crt")), PathBuf::from);
    write_replace(&out, cert.pem().as_bytes(), 0o644)?;
    println!("abusd: signed {cn}, valid {} days", days.max(1));
    println!("  certificate: {}", out.display());
    println!(
        "  next:        copy it and {} to {machine} and run there",
        dir.join(CA_CERT).display()
    );
    println!(
        "               abusd tls install {} --ca <copied {CA_CERT}>",
        out.file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("<certificate>")
    );
    Ok(())
}

/// `abusd tls install`: checks and installs this computer's signed certificate.
pub fn cmd_install(m: &Machine, cert_path: &Path, ca: Option<&Path>) -> Result<()> {
    let dir = tls_dir()?;
    let own_ca = dir.join(CA_CERT);
    let ca_path = match ca {
        Some(p) => {
            let given = load_cert(p)?;
            verify_ca(&given).with_context(|| format!("{}", p.display()))?;
            if ca_party(&given).as_deref() != Some(m.party.as_str()) {
                bail!("{} is not an authority of party {}", p.display(), m.party);
            }
            if own_ca.exists() {
                if load_cert(&own_ca)?.der != given.der {
                    bail!("{} already holds a different authority", own_ca.display());
                }
            } else {
                write_new(&own_ca, read(p)?.as_bytes(), 0o644)?;
            }
            own_ca.clone()
        }
        None => own_ca.clone(),
    };
    let ca = load_cert(&ca_path).context("no authority certificate: pass --ca <ca.crt>")?;
    let leaf = load_cert(cert_path)?;
    verify_chain(&leaf, &ca).with_context(|| format!("{}", cert_path.display()))?;
    let want = common_name(&m.party, &m.machine);
    if leaf.cn != want {
        bail!(
            "certificate is for {}, this computer is {want} (config.yaml)",
            leaf.cn
        );
    }
    let key = KeyPair::from_pem(
        &read(&dir.join(MACHINE_KEY)).context("no private key: run abusd tls request first")?,
    )?;
    if !key_matches_cert(&key, &leaf)? {
        bail!(
            "certificate does not match {}",
            dir.join(MACHINE_KEY).display()
        );
    }
    let dst = dir.join(MACHINE_CERT);
    write_replace(&dst, read(cert_path)?.as_bytes(), 0o644)?;
    println!(
        "abusd: installed {want}, valid until {}",
        format_ts(leaf.not_after)
    );
    println!("  certificate: {}", dst.display());
    println!("  authority:   {}", ca_path.display());
    println!(
        "  next:        add \"tls\": {{}} to abusd.json, use tls/ endpoints, run abusd check, then restart abusd"
    );
    Ok(())
}

/// `abusd tls add-party`: installs another party's authority certificate.
pub fn cmd_add_party(party: &str, cert: &Path) -> Result<()> {
    if !valid_name(party) {
        bail!("party {party:?} is not valid");
    }
    let info = load_cert(cert)?;
    verify_ca(&info).with_context(|| format!("{}", cert.display()))?;
    if ca_party(&info).as_deref() != Some(party) {
        bail!(
            "{} is the authority of {:?}, not of {party}",
            cert.display(),
            ca_party(&info)
        );
    }
    let dst = tls_dir()?.join(PARTIES_DIR).join(format!("{party}.crt"));
    write_replace(&dst, read(cert)?.as_bytes(), 0o644)?;
    println!(
        "abusd: installed the authority of party {party}: {}",
        dst.display()
    );
    Ok(())
}

// ---------- configuration ----------

/// The `tls` section of abusd.json. Paths are relative to the agent-bus
/// configuration directory; every field has a default under tls/.
#[derive(Debug, Clone, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct TlsConfig {
    /// This party's authority certificate. Default tls/ca.crt.
    #[serde(default)]
    pub ca: Option<String>,
    /// This computer's certificate. Default tls/machine.crt.
    #[serde(default)]
    pub certificate: Option<String>,
    /// This computer's private key. Default tls/machine.key.
    #[serde(default)]
    pub key: Option<String>,
    /// Other parties' authority certificates, by party. Default
    /// tls/parties/<party>.crt for every link.
    #[serde(default)]
    pub links: BTreeMap<String, String>,
}

/// The `tls` key of abusd.json: absent, `false`, or a [`TlsConfig`] object
/// (`true` is the same as `{}`).
#[derive(Debug, Clone, Default)]
pub enum TlsSetting {
    /// No `tls` key: `abusd run` refuses to start.
    #[default]
    Unset,
    /// `"tls": false`: plain links, access control off, chosen explicitly.
    Off,
    /// Mutual TLS with generated access control.
    On(TlsConfig),
}

impl TlsSetting {
    /// The TLS configuration when TLS is on.
    pub fn config(&self) -> Option<&TlsConfig> {
        match self {
            TlsSetting::On(c) => Some(c),
            TlsSetting::Unset | TlsSetting::Off => None,
        }
    }
}

impl<'de> serde::Deserialize<'de> for TlsSetting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Null => Ok(TlsSetting::Unset),
            Value::Bool(false) => Ok(TlsSetting::Off),
            Value::Bool(true) => Ok(TlsSetting::On(TlsConfig::default())),
            v @ Value::Object(_) => serde_json::from_value(v)
                .map(TlsSetting::On)
                .map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom(
                "tls must be an object (mutual TLS), true, or false (no TLS)",
            )),
        }
    }
}

/// What `abusd run` prints when abusd.json has no `tls` key: what, why, and
/// the two ways forward.
pub const TLS_REQUIRED: &str = "abusd.json has no tls key, and abusd runs only with mutual TLS unless told otherwise
  why: without it, events cross the network unencrypted and any peer that reaches the port can publish
  fix: give each computer a certificate (abusd tls ca, abusd tls request, abusd tls sign, abusd tls install),
       add \"tls\": {} and use tls/ endpoints, then run abusd check;
       or, only for a test on one computer or a network you fully trust, add \"tls\": false";

/// What `abusd run` and `abusd check` say when abusd.json has a `team`
/// section and `"tls": false` (design 39.5 C8).
pub const TEAM_TLS_REQUIRED: &str = "a team link needs mutual TLS, and abusd.json has \"tls\": false
  why: the team link carries other people's events between computers; without TLS any peer that reaches the port reads them and the directory's authorities are not checked
  fix: give this computer a certificate (abusd tls ca, abusd tls request, abusd tls sign, abusd tls install), set \"tls\": {} and use tls/ endpoints for the team link, then run abusd check";

pub struct TlsPaths {
    pub ca: PathBuf,
    pub certificate: PathBuf,
    pub key: PathBuf,
    pub links: BTreeMap<String, PathBuf>,
}

fn resolve(base: &Path, p: Option<&str>, def: &str) -> PathBuf {
    let p = p.unwrap_or(def);
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

impl TlsConfig {
    pub fn paths(&self, cfg: &DaemonConfig) -> Result<TlsPaths> {
        let base = config_dir()?;
        let mut links = BTreeMap::new();
        for party in self.links.keys() {
            if !cfg.links.iter().any(|l| &l.party == party) {
                bail!("tls.links names party {party}, which has no link");
            }
        }
        for l in &cfg.links {
            let def = format!("tls/{PARTIES_DIR}/{}.crt", l.party);
            links.insert(
                l.party.clone(),
                resolve(&base, self.links.get(&l.party).map(String::as_str), &def),
            );
        }
        Ok(TlsPaths {
            ca: resolve(&base, self.ca.as_deref(), "tls/ca.crt"),
            certificate: resolve(&base, self.certificate.as_deref(), "tls/machine.crt"),
            key: resolve(&base, self.key.as_deref(), "tls/machine.key"),
            links,
        })
    }
}

/// What one Zenoh session listens on, connects to, trusts and allows.
pub struct SessionPlan {
    /// "own" for the own-party session, else the other party's name.
    pub party: Option<String>,
    pub listen: Vec<String>,
    pub connect: Vec<String>,
    /// The only authority this session trusts; None without TLS.
    pub root_ca: Option<PathBuf>,
    /// Certificate common names allowed by access control.
    pub subjects: Vec<String>,
    /// Key expressions allowed by access control.
    pub keys: Vec<String>,
    /// Every Zenoh key the daemon sets beyond its fixed peer-mode settings.
    pub zenoh: BTreeMap<String, Value>,
}

impl SessionPlan {
    pub fn label(&self) -> String {
        match &self.party {
            None => "own".into(),
            Some(p) => format!("link {p}"),
        }
    }
}

/// The key expressions of one bus in one namespace: events, the log
/// queryable and liveliness. Chunks that start with `@` are matched only
/// verbatim, so `**` would not cover `@log`, `@peer` or `@canary`.
pub fn bus_keys(base: &str) -> Vec<String> {
    vec![
        format!("{base}/*"),
        format!("{base}/@log"),
        format!("{base}/@peer/*"),
        format!("{base}/@canary"),
    ]
}

fn acl(subjects: &[String], keys: &[String]) -> Value {
    if subjects.is_empty() || keys.is_empty() {
        return json!({"enabled": true, "default_permission": "deny", "rules": [], "subjects": [], "policies": []});
    }
    json!({
        "enabled": true,
        "default_permission": "deny",
        "rules": [{
            "id": "bus",
            "messages": ALLOWED_MESSAGES,
            "flows": ["ingress", "egress"],
            "permission": "allow",
            "key_exprs": keys,
        }],
        "subjects": [{"id": "machines", "cert_common_names": subjects}],
        "policies": [{"rules": ["bus"], "subjects": ["machines"]}],
    })
}

fn tls_keys(root: &Path, p: &TlsPaths) -> Vec<(String, Value)> {
    let s = |p: &Path| Value::String(p.display().to_string());
    vec![
        ("transport/link/tls/root_ca_certificate".into(), s(root)),
        ("transport/link/tls/listen_private_key".into(), s(&p.key)),
        (
            "transport/link/tls/listen_certificate".into(),
            s(&p.certificate),
        ),
        ("transport/link/tls/connect_private_key".into(), s(&p.key)),
        (
            "transport/link/tls/connect_certificate".into(),
            s(&p.certificate),
        ),
        ("transport/link/tls/enable_mtls".into(), Value::Bool(true)),
        // Peers are reached by tailnet address or IP; the certificate names a
        // machine, not a host name. The authority, not the name, is checked.
        (
            "transport/link/tls/verify_name_on_connect".into(),
            Value::Bool(false),
        ),
        (
            "transport/link/tls/close_link_on_expiration".into(),
            Value::Bool(true),
        ),
    ]
}

/// Builds the plan for every session. Fails when the configuration is
/// inconsistent: a hand-written TLS or access-control key, or a non-TLS
/// endpoint while `tls` is set.
pub fn plan(cfg: &DaemonConfig, m: &Machine, trust: &Trust) -> Result<Vec<SessionPlan>> {
    let tls = cfg.tls.config().map(|t| t.paths(cfg)).transpose()?;
    let mut out = vec![];

    let mut own_keys = vec![];
    for bus in &cfg.buses {
        own_keys.extend(bus_keys(&format!("{KEY_ROOT}/{}/internal/{bus}", m.party)));
    }
    for (space, sp) in &cfg.spaces {
        for bus in &sp.buses {
            own_keys.extend(bus_keys(&format!("{KEY_ROOT}/shared/{space}/{bus}")));
        }
    }
    // The own party's computers carry the team space among themselves too.
    if let Some(t) = &cfg.team {
        for bus in &t.buses {
            own_keys.extend(bus_keys(&format!("{KEY_ROOT}/shared/{}/{bus}", t.space())));
        }
    }
    let cns = |party: &str| -> Vec<String> {
        let mut v: Vec<String> = trust
            .keys
            .values()
            .filter(|e| e.party == party)
            .map(|e| common_name(&e.party, &e.machine))
            .collect();
        v.sort();
        v.dedup();
        v
    };
    out.push(session(
        None,
        &cfg.listen,
        &cfg.connect,
        &cfg.zenoh,
        tls.as_ref().map(|t| t.ca.clone()),
        tls.as_ref(),
        cns(&m.party),
        own_keys,
    )?);
    for l in &cfg.links {
        let mut keys = vec![];
        for space in &l.spaces {
            for bus in &cfg.spaces[space].buses {
                keys.extend(bus_keys(&format!("{KEY_ROOT}/shared/{space}/{bus}")));
            }
        }
        out.push(session(
            Some(l.party.clone()),
            &l.listen,
            &l.connect,
            &l.zenoh,
            tls.as_ref().map(|t| t.links[&l.party].clone()),
            tls.as_ref(),
            cns(&l.party),
            keys,
        )?);
    }
    Ok(out)
}

/// The authorities a team's link session trusts, as one PEM bundle: each
/// other party's certificate from the directory, kept only when it is a
/// valid authority of that party whose fingerprint matches the directory.
pub struct TeamBundle {
    pub pem: String,
    /// Parties whose authority is in the bundle.
    pub accepted: Vec<String>,
    /// Parties left out, each with why.
    pub problems: Vec<String>,
}

pub fn team_bundle(view: &TeamView) -> TeamBundle {
    let mut b = TeamBundle {
        pem: String::new(),
        accepted: vec![],
        problems: vec![],
    };
    for (party, o) in &view.others {
        let Some(pem) = &o.authority else {
            b.problems.push(format!(
                "{party}: the directory carries no authority_certificate, so the team link cannot trust {party}'s machines"
            ));
            continue;
        };
        if pem_fingerprint(pem).as_deref() != Some(o.fingerprint.as_str()) {
            b.problems.push(format!(
                "{party}: authority_certificate does not match authority_fingerprint {}",
                o.fingerprint
            ));
            continue;
        }
        let checked = parse_x509_pem(pem.as_bytes())
            .map_err(|e| anyhow!("not a PEM certificate: {e}"))
            .and_then(|(_, p)| {
                let info = CertInfo {
                    is_ca: X509Certificate::from_der(&p.contents).is_ok_and(|(_, c)| c.is_ca()),
                    not_after: X509Certificate::from_der(&p.contents)
                        .map_or(0, |(_, c)| c.validity().not_after.timestamp()),
                    der: p.contents.clone(),
                    cn: String::new(),
                };
                verify_ca(&info)?;
                if ca_party(&info).as_deref() != Some(party.as_str()) {
                    bail!("it is not party {party}'s authority");
                }
                Ok(())
            });
        if let Err(e) = checked {
            b.problems
                .push(format!("{party}: authority_certificate: {e:#}"));
            continue;
        }
        b.pem.push_str(pem.trim_end());
        b.pem.push('\n');
        b.accepted.push(party.clone());
    }
    b
}

/// The team's link session: it listens on `team.listen`, connects to the
/// other member parties' machines, trusts only their authorities (the
/// bundle at `bundle_path`) and admits only their certificate names to the
/// team space's keys. With TLS on, a party whose authority is not in the
/// bundle is left out. `None` when there is nobody to link to.
pub fn team_plan(
    cfg: &DaemonConfig,
    view: &TeamView,
    bundle: &TeamBundle,
    bundle_path: &Path,
) -> Result<Option<SessionPlan>> {
    let Some(t) = &cfg.team else { return Ok(None) };
    if !view.member {
        return Ok(None);
    }
    let tls = cfg.tls.config().map(|c| c.paths(cfg)).transpose()?;
    let keep = |party: &String| tls.is_none() || bundle.accepted.contains(party);
    let mut connect = vec![];
    let mut subjects = vec![];
    for (party, o) in &view.others {
        if keep(party) {
            connect.extend(o.endpoints.iter().cloned());
            subjects.extend(o.subjects.iter().cloned());
        }
    }
    connect.sort();
    connect.dedup();
    subjects.sort();
    if connect.is_empty() && subjects.is_empty() {
        return Ok(None);
    }
    let mut keys = vec![];
    for bus in &t.buses {
        keys.extend(bus_keys(&format!("{KEY_ROOT}/shared/{}/{bus}", t.space())));
    }
    session(
        Some(t.space()),
        &t.listen,
        &connect,
        &t.zenoh,
        tls.as_ref().map(|_| bundle_path.to_path_buf()),
        tls.as_ref(),
        subjects,
        keys,
    )
    .map(Some)
}

/// Where a team's authority bundle is written: tls/team-<name>.crt.
pub fn team_bundle_path(team: &str) -> Result<PathBuf> {
    Ok(tls_dir()?.join(format!("team-{team}.crt")))
}

/// Writes the bundle when its content changed.
pub fn write_team_bundle(path: &Path, pem: &str) -> Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(pem) {
        return Ok(());
    }
    write_replace(path, pem.as_bytes(), 0o644)
}

#[allow(clippy::too_many_arguments)]
fn session(
    party: Option<String>,
    listen: &[String],
    connect: &[String],
    extra: &BTreeMap<String, Value>,
    root: Option<PathBuf>,
    tls: Option<&TlsPaths>,
    subjects: Vec<String>,
    keys: Vec<String>,
) -> Result<SessionPlan> {
    let label = party
        .as_deref()
        .map_or_else(|| "own".into(), |p| format!("link {p}"));
    for k in extra.keys() {
        let k = k.trim_start_matches('/');
        if k.starts_with("transport/unicast/compression") {
            bail!(
                "{label}: zenoh key {k} is refused: abusd does not use Zenoh compression, whose LZ4 decompressor in zenoh 1.10.2 has a known flaw (RUSTSEC-2026-0041); remove the key"
            );
        }
        if k.starts_with("transport/auth") {
            bail!(
                "{label}: zenoh key {k} is refused: abusd authenticates computers with mutual TLS (the tls key), not Zenoh user or public-key authentication; remove the key"
            );
        }
        if k.starts_with("access_control") {
            bail!(
                "{label}: zenoh key {k} is generated by the daemon and must not be set in abusd.json"
            );
        }
        if tls.is_some() && k.starts_with("transport/link/tls") {
            bail!("{label}: zenoh key {k} is generated by the daemon when tls is set");
        }
    }
    let mut zenoh: BTreeMap<String, Value> = extra.clone();
    if let (Some(root), Some(t)) = (&root, tls) {
        for e in listen.iter().chain(connect) {
            if !e.starts_with("tls/") {
                bail!("{label}: endpoint {e} is not tls/ but tls is set in abusd.json");
            }
        }
        for (k, v) in tls_keys(root, t) {
            zenoh.insert(k, v);
        }
        zenoh.insert("access_control".into(), acl(&subjects, &keys));
    }
    Ok(SessionPlan {
        party,
        listen: listen.to_vec(),
        connect: connect.to_vec(),
        root_ca: root,
        subjects,
        keys,
        zenoh,
    })
}

// ---------- check ----------

/// `abusd check`: validates abusd.json, the certificates and keys, and prints
/// what each session will listen on, connect to and allow. Returns the
/// number of problems found.
#[allow(clippy::too_many_lines)] // one report, in the order it prints
pub fn check(cfg: &DaemonConfig, m: &Machine, trust: &Trust) -> Result<usize> {
    let mut problems = 0usize;
    let mut bad = |msg: String| {
        println!("  PROBLEM {msg}");
        problems += 1;
    };
    let me = common_name(&m.party, &m.machine);
    println!("abusd check: this computer is {me}");
    if !trust
        .keys
        .values()
        .any(|e| e.party == m.party && e.machine == m.machine)
    {
        bad(format!(
            "trust.json has no entry for {me} (add the output of abusd keygen)"
        ));
    }
    let plans = match plan(cfg, m, trust) {
        Ok(p) => p,
        Err(e) => {
            bad(format!("{e:#}"));
            println!("abusd check: {problems} problem(s)");
            return Ok(problems);
        }
    };
    let now = now_secs();
    let expiry = |what: &str, c: &CertInfo, bad: &mut dyn FnMut(String)| {
        let days = (c.not_after - now) / 86400;
        if days < WARN_DAYS {
            bad(format!(
                "{what} expires in {days} days ({})",
                format_ts(c.not_after)
            ));
        }
    };
    match &cfg.tls {
        TlsSetting::Unset => bad(TLS_REQUIRED.to_string()),
        TlsSetting::Off => {
            println!("tls: false; links are not encrypted and access control is off");
            if cfg.team.is_some() {
                bad(TEAM_TLS_REQUIRED.to_string());
            }
        }
        TlsSetting::On(t) => {
            let p = t.paths(cfg)?;
            println!("tls:");
            match load_cert(&p.ca).and_then(|ca| verify_ca(&ca).map(|()| ca)) {
                Err(e) => bad(format!("authority {}: {e:#}", p.ca.display())),
                Ok(ca) => {
                    println!(
                        "  authority   {} ({}, until {})",
                        p.ca.display(),
                        ca.cn,
                        format_ts(ca.not_after)
                    );
                    if ca_party(&ca).as_deref() != Some(m.party.as_str()) {
                        bad(format!(
                            "authority {} is not party {}'s",
                            p.ca.display(),
                            m.party
                        ));
                    }
                    expiry("authority", &ca, &mut bad);
                    match load_cert(&p.certificate) {
                        Err(e) => bad(format!("certificate: {e:#}")),
                        Ok(leaf) => {
                            println!(
                                "  certificate {} ({}, until {})",
                                p.certificate.display(),
                                leaf.cn,
                                format_ts(leaf.not_after)
                            );
                            if let Err(e) = verify_chain(&leaf, &ca) {
                                bad(format!("certificate {}: {e:#}", p.certificate.display()));
                            }
                            if leaf.cn != me {
                                bad(format!(
                                    "certificate common name {} is not {me} (config.yaml)",
                                    leaf.cn
                                ));
                            }
                            expiry("certificate", &leaf, &mut bad);
                            match read(&p.key).ok().and_then(|k| KeyPair::from_pem(&k).ok()) {
                                None => bad(format!(
                                    "key {}: missing or not a private key",
                                    p.key.display()
                                )),
                                Some(k) => {
                                    println!("  key         {}", p.key.display());
                                    if !key_matches_cert(&k, &leaf).unwrap_or(false) {
                                        bad("key does not match the certificate".into());
                                    }
                                    if let Some(mode) = mode_of(&p.key)
                                        && mode & 0o077 != 0
                                    {
                                        bad(format!(
                                            "key {} has mode {mode:o}; want 0600",
                                            p.key.display()
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for (party, path) in &p.links {
                match load_cert(path).and_then(|c| verify_ca(&c).map(|()| c)) {
                    Err(e) => bad(format!("authority of {party} {}: {e:#}", path.display())),
                    Ok(c) => {
                        println!(
                            "  link {party} authority {} ({}, until {})",
                            path.display(),
                            c.cn,
                            format_ts(c.not_after)
                        );
                        if ca_party(&c).as_deref() != Some(party.as_str()) {
                            bad(format!(
                                "{} is not the authority of {party}",
                                path.display()
                            ));
                        }
                        if load_cert(&p.ca).is_ok_and(|own| own.der == c.der) {
                            bad(format!(
                                "the authority for {party} is this party's own authority"
                            ));
                        }
                        expiry(&format!("authority of {party}"), &c, &mut bad);
                    }
                }
            }
        }
    }
    for s in &plans {
        println!("session {}:", s.label());
        println!(
            "  listen  {}",
            if s.listen.is_empty() {
                "-".into()
            } else {
                s.listen.join(" ")
            }
        );
        println!(
            "  connect {}",
            if s.connect.is_empty() {
                "-".into()
            } else {
                s.connect.join(" ")
            }
        );
        match &s.root_ca {
            None => println!("  trusts  any peer (no tls); access control off"),
            Some(r) => {
                println!("  trusts  {}", r.display());
                println!(
                    "  allow   common names: {}",
                    if s.subjects.is_empty() {
                        "(none)".into()
                    } else {
                        s.subjects.join(" ")
                    }
                );
                for k in &s.keys {
                    println!("          {k}");
                }
                println!("  deny    everything else");
                if s.subjects.is_empty() {
                    bad(format!(
                        "session {}: no computer of {} in trust.json, so access control allows nobody",
                        s.label(),
                        s.party.as_deref().unwrap_or(&m.party)
                    ));
                }
            }
        }
    }
    for (bus, paths) in &cfg.legacy_sources {
        for p in paths {
            let state = if Path::new(p).exists() {
                "present"
            } else {
                "absent; imported once it appears"
            };
            println!("legacy source {p} -> bus {bus} internal ({state})");
        }
    }
    println!(
        "abusd check: {}",
        if problems == 0 {
            "ok".to_string()
        } else {
            format!("{problems} problem(s)")
        }
    );
    Ok(problems)
}

/// The generated Zenoh keys of every session, for `abusd check --zenoh`.
pub fn zenoh_json(plans: &[SessionPlan]) -> Value {
    let mut m = serde_json::Map::new();
    for s in plans {
        let mut z = serde_json::Map::new();
        z.insert("listen/endpoints".into(), json!(s.listen));
        z.insert("connect/endpoints".into(), json!(s.connect));
        for (k, v) in &s.zenoh {
            z.insert(k.clone(), v.clone());
        }
        m.insert(s.label(), Value::Object(z));
    }
    Value::Object(m)
}
