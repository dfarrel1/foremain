//! Account-holding drive (design 42): another computer or a paired phone
//! starts, prompts and stops agent sessions on the computer that holds the
//! harness logins, within a grant that computer's person wrote.
//!
//! This module is the decision, with no I/O: a request, the holder's grant
//! file and the facts the holder knows go in; an [`Allowed`] that is never
//! wider than the grant, or a [`Refusal`] with its reason, comes out. The
//! security claims rest here:
//!
//! - Drive is off until a person writes a grant: an empty grant file refuses
//!   every request.
//! - A request names a repository, a harness and an account; the holder maps
//!   the repository name to a path and the account name to its own login.
//!   A request has no field for a credential, an environment variable, a
//!   path or a command, and any field it does not define is refused.
//! - A request is signed with the sender's bus machine key (the key
//!   `trust.json` lists) under its own domain, so a line copied from the bus
//!   or written by a local process cannot stand in for it.
//! - Each request carries a nonce, is used once, and is accepted only within
//!   [`MAX_SKEW_SECS`] of the holder's clock and before its own expiry.
//! - No mode that skips the harness's permission checks can be requested or
//!   granted: [`Mode`] has no such level.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::bus::envelope::decode_public;
use crate::bus::{Trust, key_id};
use crate::time::parse_utc_seconds;

/// Request and grant file format version.
pub const SCHEMA_VERSION: u32 = 1;
/// Signature domain: a drive signature never verifies as a bus line's.
pub const SIG_DOMAIN: &str = "foremain-drive-v1";
/// A request's `issued` time may differ from the holder's clock by this much.
pub const MAX_SKEW_SECS: i64 = 60;
/// A request may be valid for at most this long after `issued`.
pub const MAX_LIFETIME_SECS: i64 = 300;
/// The longest brief or message text a request may carry, in bytes.
pub const MAX_BRIEF_BYTES: usize = 16 * 1024;

/// What a request asks for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Verb {
    /// Start a session in a granted repository.
    Start,
    /// Send text into a session this principal started.
    Send,
    /// Stop a session this principal started.
    Stop,
}

/// How much a driven session may do without asking, least first. There is
/// no level that skips the harness's permission checks.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Read and plan only (Claude Code `plan`, Codex `read-only`).
    Plan,
    /// Edits and commands need approval; a headless session refuses them
    /// (Claude Code `default`, Codex `read-only` with approvals).
    Ask,
    /// Edits in the worktree without asking (Claude Code `acceptEdits`,
    /// Codex `workspace-write`).
    Edits,
}

impl Mode {
    /// Parse a mode name. A name of any harness's permission-skipping mode
    /// is refused as such, not as unknown.
    pub fn parse(s: &str) -> Result<Mode, Code> {
        let k = s.trim().trim_start_matches('-').to_ascii_lowercase();
        if is_bypass(&k) {
            return Err(Code::Bypass);
        }
        match k.as_str() {
            "plan" => Ok(Mode::Plan),
            "ask" => Ok(Mode::Ask),
            "edits" => Ok(Mode::Edits),
            _ => Err(Code::UnknownMode),
        }
    }

    /// The name requests and grants use.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Plan => "plan",
            Mode::Ask => "ask",
            Mode::Edits => "edits",
        }
    }
}

/// True for a name of a mode that skips permission checks, in any
/// harness's spelling.
fn is_bypass(k: &str) -> bool {
    let k: String = k.chars().filter(char::is_ascii_alphanumeric).collect();
    [
        "bypass",
        "dangerously",
        "danger",
        "fullaccess",
        "yolo",
        "skippermissions",
        "noapproval",
        "neverask",
    ]
    .iter()
    .any(|w| k.contains(w))
}

/// One drive request (`drive-request.v1`). It travels as the JSON text a
/// [`Signed`] carries; any field not listed here is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    title = "drive-request.v1",
    description = "A request to start, prompt or stop an agent session on the computer that holds the accounts (design 42)."
)]
pub struct Request {
    /// Always 1.
    pub schema_version: u32,
    /// 16 to 128 printable characters, used once.
    pub nonce: String,
    /// What the request asks for.
    pub verb: Verb,
    /// The machine name of the computer that should act.
    pub holder: String,
    /// When it was made, RFC 3339 UTC seconds.
    pub issued: String,
    /// When it stops being valid, RFC 3339 UTC seconds; at most five minutes
    /// after `issued`.
    pub expires: String,
    /// Repository name from the holder's grant file (`start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Harness (`start`): `claude-code` or `codex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// Account name on the holder (`start`), never a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Requested mode (`start`): `plan`, `ask` or `edits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Turn cap (`start`); the grant's cap when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// Spending cap in US dollars (`start`); the grant's cap when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    /// The session (`send`, `stop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The brief (`start`) or the message (`send`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
}

/// A request as it travels: the exact JSON text, its signer and signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    /// Envelope version, 1.
    pub ev: u32,
    /// The signer's key ID (`k_` and 16 hex characters).
    pub signer: String,
    /// The request's JSON text, byte for byte as signed.
    pub body: String,
    /// Hex ed25519 signature over `foremain-drive-v1\n<body>`.
    pub sig: String,
}

/// Lower-case hex to bytes.
fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn signed_bytes(body: &str) -> Vec<u8> {
    format!("{SIG_DOMAIN}\n{body}").into_bytes()
}

/// Sign a request with a bus machine key.
pub fn sign(key: &SigningKey, req: &Request) -> Signed {
    let body = serde_json::to_string(req).expect("a request serializes");
    let sig: Signature = key.sign(&signed_bytes(&body));
    Signed {
        ev: 1,
        signer: key_id(&key.verifying_key()),
        body,
        sig: crate::lab::rng::hex_lower(&sig.to_bytes()),
    }
}

/// Sign a request with the 32-byte seed of a bus `machine.key`.
pub fn sign_with_seed(seed: &[u8; 32], req: &Request) -> Signed {
    sign(&SigningKey::from_bytes(seed), req)
}

/// One grant: what one principal may do on this computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// A bus key ID (`k_` and 16 hex characters) from `trust.json`, or
    /// `phone:<device id>` for a phone paired with `foremain serve`.
    pub principal: String,
    /// Repository names from `repos`.
    pub repos: Vec<String>,
    /// Harnesses: `claude-code`, `codex`.
    pub harnesses: Vec<String>,
    /// Account names on this computer.
    pub accounts: Vec<String>,
    /// The highest mode a session may run in.
    pub max_mode: Mode,
    /// The most turns one session may take.
    pub max_turns: u32,
    /// The most one session may spend, in US dollars.
    pub max_budget_usd: f64,
    /// The most sessions this principal may have running at once.
    pub max_sessions: u32,
    /// When the grant ends, RFC 3339 UTC seconds.
    pub expires: String,
    /// Ask this computer's person before each start. Always true for a
    /// principal of another party.
    #[serde(default)]
    pub ask_first: bool,
}

/// `drive.yaml` (`drive-grants.v1`): the holder's grants. Absent or empty,
/// it grants nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    title = "drive-grants.v1",
    description = "The grants a computer that holds agent accounts gives other computers and phones (design 42)."
)]
pub struct GrantFile {
    /// Always 1.
    pub schema_version: u32,
    /// Repository name to its absolute path on this computer.
    #[serde(default)]
    pub repos: BTreeMap<String, String>,
    /// The grants.
    #[serde(default)]
    pub grants: Vec<Grant>,
}

impl GrantFile {
    /// Parse and check `drive.yaml`. Empty text is an empty file.
    pub fn parse(text: &str) -> Result<GrantFile, String> {
        if text.trim().is_empty() {
            return Ok(GrantFile {
                schema_version: SCHEMA_VERSION,
                ..GrantFile::default()
            });
        }
        for line in text.lines() {
            if let Some(v) = line.trim().strip_prefix("max_mode:")
                && is_bypass(&v.trim().to_ascii_lowercase())
            {
                return Err(format!(
                    "drive.yaml: max_mode {} skips the harness's permission checks\nwhy: no grant may let a driven session run unchecked\nfix: use plan, ask or edits",
                    v.trim()
                ));
            }
        }
        let f: GrantFile = serde_norway::from_str(text).map_err(|e| format!("drive.yaml: {e}"))?;
        f.problems()?;
        Ok(f)
    }

    fn problems(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "drive.yaml: schema_version {} (this foremain reads {SCHEMA_VERSION})",
                self.schema_version
            ));
        }
        for (name, path) in &self.repos {
            if !valid_name(name) {
                return Err(format!(
                    "drive.yaml: repository name {name:?} is not a name"
                ));
            }
            if !path.starts_with('/') || path.split('/').any(|c| c == "..") {
                return Err(format!(
                    "drive.yaml: repository {name} path {path:?} must be absolute, without .."
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for g in &self.grants {
            if !valid_principal(&g.principal) {
                return Err(format!(
                    "drive.yaml: principal {:?} is neither a bus key ID nor phone:<device>",
                    g.principal
                ));
            }
            if !seen.insert(g.principal.as_str()) {
                return Err(format!(
                    "drive.yaml: principal {} has two grants",
                    g.principal
                ));
            }
            for r in &g.repos {
                if !self.repos.contains_key(r) {
                    return Err(format!(
                        "drive.yaml: grant for {} names repository {r}, which repos does not list",
                        g.principal
                    ));
                }
            }
            for n in g.harnesses.iter().chain(&g.accounts) {
                if !valid_name(n) {
                    return Err(format!("drive.yaml: {n:?} is not a name"));
                }
            }
            if !g.max_budget_usd.is_finite() || g.max_budget_usd < 0.0 {
                return Err(format!(
                    "drive.yaml: grant for {} has max_budget_usd {}",
                    g.principal, g.max_budget_usd
                ));
            }
            if parse_utc_seconds(&g.expires).is_none() {
                return Err(format!(
                    "drive.yaml: grant for {} expires {:?}, not RFC 3339 UTC seconds",
                    g.principal, g.expires
                ));
            }
        }
        Ok(())
    }

    /// The grant for a principal.
    pub fn grant(&self, principal: &str) -> Option<&Grant> {
        self.grants.iter().find(|g| g.principal == principal)
    }
}

/// A name a request may carry: 1 to 64 of `A-Z a-z 0-9 . _ -`, starting
/// with a letter or digit, never `..`. No path, no option, no shell text.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A grant principal: a bus key ID or `phone:<device id>`.
pub fn valid_principal(s: &str) -> bool {
    if let Some(h) = s.strip_prefix("k_") {
        return h.len() == 16
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    }
    s.strip_prefix("phone:").is_some_and(valid_name)
}

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Code {
    /// No signature.
    Unsigned,
    /// The signature does not verify.
    BadSignature,
    /// The signer is not in `trust.json`.
    UnknownSigner,
    /// Not a request: bad JSON, a field it does not define, a wrong type.
    Malformed,
    /// A schema version this holder does not read.
    WrongVersion,
    /// The request is for another computer.
    WrongHolder,
    /// Missing or malformed nonce.
    BadNonce,
    /// The nonce was already used.
    Replayed,
    /// `issued` is too far from the holder's clock.
    Stale,
    /// The request's own expiry has passed.
    Expired,
    /// The request is valid for longer than five minutes.
    LifetimeTooLong,
    /// No grant names this principal.
    UnknownPrincipal,
    /// The principal's grant has ended.
    GrantExpired,
    /// A name field is not a name.
    BadName,
    /// A field the verb needs is missing.
    MissingField,
    /// A field the verb does not take is present.
    ExtraField,
    /// The repository is not in the grant.
    RepoNotGranted,
    /// The harness is not in the grant.
    HarnessNotGranted,
    /// The account is not in the grant.
    AccountNotGranted,
    /// A permission-skipping mode was asked for.
    Bypass,
    /// Not a mode name.
    UnknownMode,
    /// A mode above the grant's cap.
    ModeAboveCap,
    /// More turns than the grant allows.
    TurnsAboveCap,
    /// A budget above the grant's cap, or not a finite amount.
    BudgetAboveCap,
    /// The principal already runs as many sessions as it may.
    TooManySessions,
    /// The session was not started by this principal.
    SessionNotOwned,
    /// Text in the request looks like a credential.
    CredentialInText,
    /// The brief is longer than [`MAX_BRIEF_BYTES`].
    BriefTooLong,
}

/// A refused request: the reason and a sentence for the sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The reason.
    pub code: Code,
    /// What was wrong.
    pub why: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "drive: refused ({:?}): {}", self.code, self.why)
    }
}

impl std::error::Error for Refusal {}

fn refuse<T>(code: Code, why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal {
        code,
        why: why.into(),
    })
}

/// Where a request came from, as the holder established it.
#[derive(Debug, Clone, Copy)]
pub enum Origin<'a> {
    /// Over the bus: checked against `trust.json`.
    Signed {
        /// The request as it arrived.
        signed: &'a Signed,
        /// The holder's `trust.json`.
        trust: &'a Trust,
    },
    /// From a phone that `foremain serve` authenticated by its device key,
    /// nonce and time (design 11.3).
    Phone {
        /// The device ID.
        device: &'a str,
        /// The request's JSON text.
        body: &'a str,
    },
}

/// What the holder knows when it decides.
pub struct Context<'a> {
    /// Unix seconds now.
    pub now: i64,
    /// This computer's machine name.
    pub holder: &'a str,
    /// This computer's party.
    pub own_party: &'a str,
    /// True when the nonce was used before.
    pub nonce_seen: &'a dyn Fn(&str) -> bool,
    /// Sessions the principal has running now.
    pub running: &'a dyn Fn(&str) -> u32,
    /// The principal that started a session, if it was driven.
    pub session_owner: &'a dyn Fn(&str) -> Option<String>,
}

impl fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("now", &self.now)
            .field("holder", &self.holder)
            .field("own_party", &self.own_party)
            .finish_non_exhaustive()
    }
}

/// An accepted request, bounded by its grant.
#[derive(Debug, Clone, PartialEq)]
pub struct Allowed {
    /// The principal: a bus key ID or `phone:<device>`.
    pub principal: String,
    /// The principal's party.
    pub party: String,
    /// What to do.
    pub verb: Verb,
    /// The request's nonce, to record as used.
    pub nonce: String,
    /// Repository name and its path on this computer (`start`).
    pub repo: Option<(String, String)>,
    /// Harness (`start`).
    pub harness: Option<String>,
    /// Account name (`start`).
    pub account: Option<String>,
    /// Effective mode (`start`).
    pub mode: Option<Mode>,
    /// Effective turn cap (`start`).
    pub max_turns: Option<u32>,
    /// Effective budget (`start`).
    pub max_budget_usd: Option<f64>,
    /// The session (`send`, `stop`).
    pub session: Option<String>,
    /// Brief or message text.
    pub brief: Option<String>,
    /// Ask this computer's person before acting.
    pub ask_first: bool,
}

/// Decide one request. Order: authenticity, then freshness, then the grant.
pub fn check(
    origin: Origin<'_>,
    grants: &GrantFile,
    ctx: &Context<'_>,
) -> Result<Allowed, Refusal> {
    let (principal, party, body) = authenticate(origin, ctx)?;
    let req: Request = serde_json::from_str(body).map_err(|e| Refusal {
        code: Code::Malformed,
        why: format!("not a drive request: {e}"),
    })?;
    if req.schema_version != SCHEMA_VERSION {
        return refuse(
            Code::WrongVersion,
            format!("schema_version {}", req.schema_version),
        );
    }
    if req.holder != ctx.holder {
        return refuse(
            Code::WrongHolder,
            format!("the request is for {}", req.holder),
        );
    }
    fresh(&req, ctx)?;
    let Some(grant) = grants.grant(&principal) else {
        return refuse(
            Code::UnknownPrincipal,
            format!("no grant names {principal}"),
        );
    };
    match parse_utc_seconds(&grant.expires) {
        Some(end) if ctx.now < end => {}
        _ => {
            return refuse(
                Code::GrantExpired,
                format!("the grant for {principal} has ended"),
            );
        }
    }
    check_text(&req)?;
    let ask_first = grant.ask_first || party != ctx.own_party;
    let base = Allowed {
        principal: principal.clone(),
        party,
        verb: req.verb,
        nonce: req.nonce.clone(),
        repo: None,
        harness: None,
        account: None,
        mode: None,
        max_turns: None,
        max_budget_usd: None,
        session: None,
        brief: None,
        ask_first,
    };
    match req.verb {
        Verb::Start => start(&req, grant, grants, ctx, base),
        Verb::Send | Verb::Stop => steer(&req, ctx, base),
    }
}

/// Who sent the request, and its text.
fn authenticate<'a>(
    origin: Origin<'a>,
    ctx: &Context<'_>,
) -> Result<(String, String, &'a str), Refusal> {
    Ok(match origin {
        Origin::Signed { signed, trust } => {
            if signed.sig.trim().is_empty() {
                return refuse(Code::Unsigned, "the request carries no signature");
            }
            if signed.ev != 1 {
                return refuse(
                    Code::Malformed,
                    format!("unknown envelope version {}", signed.ev),
                );
            }
            let Some(entry) = trust.keys.get(&signed.signer) else {
                return refuse(
                    Code::UnknownSigner,
                    format!("signer {} is not in trust.json", signed.signer),
                );
            };
            let vk = decode_public(&entry.public).map_err(|e| Refusal {
                code: Code::UnknownSigner,
                why: e.0,
            })?;
            let sig = unhex(&signed.sig).and_then(|b| Signature::from_slice(&b).ok());
            let Some(sig) = sig else {
                return refuse(
                    Code::BadSignature,
                    "the signature is not an ed25519 signature",
                );
            };
            if vk.verify_strict(&signed_bytes(&signed.body), &sig).is_err() {
                return refuse(Code::BadSignature, "the signature does not verify");
            }
            (
                signed.signer.clone(),
                entry.party.clone(),
                signed.body.as_str(),
            )
        }
        Origin::Phone { device, body } => {
            if !valid_name(device) {
                return refuse(Code::BadName, "the device ID is not a name");
            }
            (format!("phone:{device}"), ctx.own_party.to_owned(), body)
        }
    })
}

/// Every name is a name, no text looks like a credential, the brief fits.
/// The sender runs this before it signs, and the holder runs it again in
/// [`check`]: a request travels the bus byte for byte, because the bus's
/// redaction would change a signed body, so nothing in it may need
/// redacting.
pub fn check_text(req: &Request) -> Result<(), Refusal> {
    for text in [
        &req.repo,
        &req.harness,
        &req.account,
        &req.mode,
        &req.session,
        &req.brief,
    ]
    .into_iter()
    .flatten()
    {
        if crate::redact::secrets(text) != *text {
            return refuse(Code::CredentialInText, "a field looks like a credential");
        }
    }
    for n in [&req.repo, &req.harness, &req.account, &req.session]
        .into_iter()
        .flatten()
    {
        if !valid_name(n) {
            return refuse(Code::BadName, format!("{n:?} is not a name"));
        }
    }
    if let Some(b) = &req.brief {
        if b.len() > MAX_BRIEF_BYTES {
            return refuse(Code::BriefTooLong, format!("{} bytes", b.len()));
        }
        if b.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return refuse(Code::Malformed, "the brief carries control characters");
        }
    }
    Ok(())
}

fn fresh(req: &Request, ctx: &Context<'_>) -> Result<(), Refusal> {
    let n = req.nonce.trim();
    if n.len() < 16 || n.len() > 128 || n != req.nonce || !n.bytes().all(|b| b.is_ascii_graphic()) {
        return refuse(Code::BadNonce, "missing or malformed nonce");
    }
    let (Some(issued), Some(expires)) = (
        parse_utc_seconds(&req.issued),
        parse_utc_seconds(&req.expires),
    ) else {
        return refuse(
            Code::Malformed,
            "issued and expires must be RFC 3339 UTC seconds",
        );
    };
    if (ctx.now - issued).abs() > MAX_SKEW_SECS {
        return refuse(
            Code::Stale,
            "issued is more than 60 seconds from this computer's clock",
        );
    }
    if expires <= ctx.now {
        return refuse(Code::Expired, "the request has expired");
    }
    if expires - issued > MAX_LIFETIME_SECS {
        return refuse(
            Code::LifetimeTooLong,
            "a request may be valid for at most five minutes",
        );
    }
    if (ctx.nonce_seen)(n) {
        return refuse(Code::Replayed, "the nonce was already used");
    }
    Ok(())
}

fn start(
    req: &Request,
    grant: &Grant,
    grants: &GrantFile,
    ctx: &Context<'_>,
    mut a: Allowed,
) -> Result<Allowed, Refusal> {
    if req.session.is_some() {
        return refuse(Code::ExtraField, "start takes no session");
    }
    let (Some(repo), Some(harness), Some(account), Some(brief)) =
        (&req.repo, &req.harness, &req.account, &req.brief)
    else {
        return refuse(
            Code::MissingField,
            "start needs repo, harness, account and brief",
        );
    };
    if !grant.repos.contains(repo) {
        return refuse(
            Code::RepoNotGranted,
            format!("repository {repo} is not granted"),
        );
    }
    let Some(path) = grants.repos.get(repo) else {
        return refuse(
            Code::RepoNotGranted,
            format!("repository {repo} is not listed"),
        );
    };
    if !grant.harnesses.contains(harness) {
        return refuse(
            Code::HarnessNotGranted,
            format!("harness {harness} is not granted"),
        );
    }
    if !grant.accounts.contains(account) {
        return refuse(
            Code::AccountNotGranted,
            format!("account {account} is not granted"),
        );
    }
    let mode = match &req.mode {
        None => Mode::Ask.min(grant.max_mode),
        Some(m) => {
            let m = Mode::parse(m).map_err(|code| Refusal {
                code,
                why: format!("mode {m:?} is not plan, ask or edits"),
            })?;
            if m > grant.max_mode {
                return refuse(
                    Code::ModeAboveCap,
                    format!(
                        "mode {} is above the grant's {}",
                        m.as_str(),
                        grant.max_mode.as_str()
                    ),
                );
            }
            m
        }
    };
    let turns = req.max_turns.unwrap_or(grant.max_turns);
    if turns > grant.max_turns || turns == 0 {
        return refuse(
            Code::TurnsAboveCap,
            format!("{turns} turns; the grant allows {}", grant.max_turns),
        );
    }
    let budget = req.max_budget_usd.unwrap_or(grant.max_budget_usd);
    if !budget.is_finite() || budget < 0.0 || budget > grant.max_budget_usd {
        return refuse(
            Code::BudgetAboveCap,
            format!("budget {budget}; the grant allows {}", grant.max_budget_usd),
        );
    }
    if (ctx.running)(&a.principal) >= grant.max_sessions {
        return refuse(
            Code::TooManySessions,
            format!("{} sessions already running", grant.max_sessions),
        );
    }
    a.repo = Some((repo.clone(), path.clone()));
    a.harness = Some(harness.clone());
    a.account = Some(account.clone());
    a.mode = Some(mode);
    a.max_turns = Some(turns);
    a.max_budget_usd = Some(budget);
    a.brief = Some(brief.clone());
    Ok(a)
}

fn steer(req: &Request, ctx: &Context<'_>, mut a: Allowed) -> Result<Allowed, Refusal> {
    if req.repo.is_some()
        || req.harness.is_some()
        || req.account.is_some()
        || req.mode.is_some()
        || req.max_turns.is_some()
        || req.max_budget_usd.is_some()
    {
        return refuse(Code::ExtraField, "send and stop name only a session");
    }
    let Some(session) = &req.session else {
        return refuse(Code::MissingField, "send and stop need a session");
    };
    match (req.verb, &req.brief) {
        (Verb::Send, None) => return refuse(Code::MissingField, "send needs text"),
        (Verb::Stop, Some(_)) => return refuse(Code::ExtraField, "stop takes no text"),
        _ => {}
    }
    if (ctx.session_owner)(session).as_deref() != Some(a.principal.as_str()) {
        return refuse(
            Code::SessionNotOwned,
            format!("session {session} was not started by {}", a.principal),
        );
    }
    a.session = Some(session.clone());
    a.brief.clone_from(&req.brief);
    Ok(a)
}
