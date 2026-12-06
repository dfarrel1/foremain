//! The drive decision's security claims (design 42), one test per claim.
//! Random cases come from the seeded `SplitMix64` generator, so a failure
//! replays from its seed.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use foremain_core::bus::{Trust, TrustEntry};
use foremain_core::drive::{
    Allowed, Code, Context, Grant, GrantFile, Mode, Origin, Refusal, Request, Signed, Verb, check,
    sign,
};
use foremain_core::lab::rng::Rng;
use foremain_core::time::utc_seconds;

const NOW: i64 = 1_796_500_000;
const HOLDER: &str = "holder";
const PARTY: &str = "alice";

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn kid(n: u8) -> String {
    Trust::entry_for(&key(n), PARTY, "m").0
}

/// Trust holds keys 1 and 2 of our party and key 3 of another party.
fn trust() -> Trust {
    let mut keys = BTreeMap::new();
    for (n, party) in [(1u8, PARTY), (2, PARTY), (3, "bob")] {
        let (k, e): (String, TrustEntry) = Trust::entry_for(&key(n), party, &format!("m{n}"));
        keys.insert(k, e);
    }
    Trust { keys }
}

fn grant_for(principal: &str) -> Grant {
    Grant {
        principal: principal.into(),
        repos: vec!["widgets".into()],
        harnesses: vec!["claude-code".into()],
        accounts: vec!["work".into()],
        max_mode: Mode::Ask,
        max_turns: 20,
        max_budget_usd: 2.0,
        max_sessions: 1,
        expires: utc_seconds(NOW + 86_400),
        ask_first: false,
    }
}

fn grants() -> GrantFile {
    GrantFile {
        schema_version: 1,
        repos: [
            ("widgets".to_owned(), "/srv/src/widgets".to_owned()),
            ("secret-repo".to_owned(), "/srv/src/secret".to_owned()),
        ]
        .into_iter()
        .collect(),
        grants: vec![
            grant_for(&kid(1)),
            grant_for(&kid(3)),
            grant_for("phone:ph1"),
        ],
    }
}

fn start_req() -> Request {
    Request {
        schema_version: 1,
        nonce: "0123456789abcdef0001".into(),
        verb: Verb::Start,
        holder: HOLDER.into(),
        issued: utc_seconds(NOW),
        expires: utc_seconds(NOW + 120),
        repo: Some("widgets".into()),
        harness: Some("claude-code".into()),
        account: Some("work".into()),
        mode: None,
        max_turns: None,
        max_budget_usd: None,
        session: None,
        brief: Some("Fix the flaky test in tests/widgets.rs".into()),
    }
}

struct Facts {
    seen: bool,
    running: u32,
    owner: Option<String>,
}

fn facts() -> Facts {
    Facts {
        seen: false,
        running: 0,
        owner: None,
    }
}

fn decide_with(s: &Signed, g: &GrantFile, f: &Facts) -> Result<Allowed, Refusal> {
    let t = trust();
    let seen = |_: &str| f.seen;
    let running = |_: &str| f.running;
    let owner = |_: &str| f.owner.clone();
    let ctx = Context {
        now: NOW,
        holder: HOLDER,
        own_party: PARTY,
        nonce_seen: &seen,
        running: &running,
        session_owner: &owner,
    };
    check(
        Origin::Signed {
            signed: s,
            trust: &t,
        },
        g,
        &ctx,
    )
}

fn decide(r: &Request) -> Result<Allowed, Refusal> {
    decide_with(&sign(&key(1), r), &grants(), &facts())
}

fn code(r: Result<Allowed, Refusal>) -> Code {
    match r {
        Ok(a) => panic!("expected a refusal, got {a:?}"),
        Err(e) => e.code,
    }
}

#[test]
fn a_request_within_its_grant_is_allowed_and_bounded_by_it() {
    let a = decide(&start_req()).expect("allowed");
    assert_eq!(a.repo, Some(("widgets".into(), "/srv/src/widgets".into())));
    assert_eq!(a.mode, Some(Mode::Ask));
    assert_eq!(a.max_turns, Some(20));
    assert_eq!(a.max_budget_usd, Some(2.0));
    assert!(!a.ask_first);
}

#[test]
fn drive_is_off_until_a_person_writes_a_grant() {
    let empty = GrantFile::parse("").expect("empty file parses");
    assert_eq!(empty.grants, Vec::<Grant>::new());
    let r = decide_with(&sign(&key(1), &start_req()), &empty, &facts());
    assert_eq!(code(r), Code::UnknownPrincipal);
}

#[test]
fn an_unsigned_request_is_refused() {
    let mut s = sign(&key(1), &start_req());
    s.sig = String::new();
    assert_eq!(code(decide_with(&s, &grants(), &facts())), Code::Unsigned);
}

#[test]
fn a_signature_from_another_key_is_refused() {
    let mut s = sign(&key(2), &start_req());
    s.signer = kid(1);
    assert_eq!(
        code(decide_with(&s, &grants(), &facts())),
        Code::BadSignature
    );
}

#[test]
fn a_signer_not_in_trust_is_refused() {
    let s = sign(&key(9), &start_req());
    assert_eq!(
        code(decide_with(&s, &grants(), &facts())),
        Code::UnknownSigner
    );
}

#[test]
fn a_bus_signature_over_the_same_text_does_not_verify_as_a_drive_request() {
    let s = sign(&key(1), &start_req());
    let bus = foremain_core::bus::sign(&key(1), PARTY, "internal", "b", "id", &s.body);
    let forged = Signed { sig: bus.sig, ..s };
    assert_eq!(
        code(decide_with(&forged, &grants(), &facts())),
        Code::BadSignature
    );
}

#[test]
fn any_change_to_a_signed_body_breaks_the_signature() {
    let s = sign(&key(1), &start_req());
    let mut rng = Rng::new(0xd71e_0001);
    for _ in 0..2000 {
        let mut body = s.body.clone().into_bytes();
        let i = rng.below(body.len());
        let b = u8::try_from(rng.below(95) + 32).expect("printable");
        if body[i] == b {
            continue;
        }
        body[i] = b;
        let Ok(body) = String::from_utf8(body) else {
            continue;
        };
        let t = Signed { body, ..s.clone() };
        assert_eq!(
            code(decide_with(&t, &grants(), &facts())),
            Code::BadSignature
        );
    }
}

#[test]
fn the_sender_check_refuses_what_the_holder_refuses() {
    assert!(foremain_core::drive::check_text(&start_req()).is_ok());
    for b in [
        "use this key ghp_0123456789abcdefghijABCDEFGHIJ012345 to push",
        "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    ] {
        let r = Request {
            brief: Some(b.into()),
            ..start_req()
        };
        let sender = foremain_core::drive::check_text(&r).expect_err(b).code;
        assert_eq!(sender, Code::CredentialInText, "{b}");
        assert_eq!(code(decide(&r)), sender, "{b}");
    }
    let r = Request {
        repo: Some("../etc".into()),
        ..start_req()
    };
    assert_eq!(
        foremain_core::drive::check_text(&r).expect_err("path").code,
        Code::BadName
    );
}

#[test]
fn a_used_nonce_is_refused() {
    let f = Facts {
        seen: true,
        ..facts()
    };
    assert_eq!(
        code(decide_with(&sign(&key(1), &start_req()), &grants(), &f)),
        Code::Replayed
    );
}

#[test]
fn a_malformed_nonce_is_refused() {
    for n in ["", "short", " 0123456789abcdef", "0123456789abcdef\u{7f}"] {
        let r = Request {
            nonce: n.into(),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::BadNonce, "{n:?}");
    }
}

#[test]
fn a_stale_or_future_request_is_refused() {
    for off in [-61, 61, -3600, 3600] {
        let r = Request {
            issued: utc_seconds(NOW + off),
            expires: utc_seconds(NOW + off + 120),
            ..start_req()
        };
        let c = code(decide(&r));
        assert!(matches!(c, Code::Stale | Code::Expired), "{off}: {c:?}");
    }
}

#[test]
fn an_expired_request_is_refused() {
    let r = Request {
        issued: utc_seconds(NOW - 30),
        expires: utc_seconds(NOW),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::Expired);
}

#[test]
fn a_request_valid_for_more_than_five_minutes_is_refused() {
    let r = Request {
        expires: utc_seconds(NOW + 301),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::LifetimeTooLong);
}

#[test]
fn a_request_for_another_computer_is_refused() {
    let r = Request {
        holder: "elsewhere".into(),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::WrongHolder);
}

#[test]
fn an_unknown_principal_is_refused() {
    let s = sign(&key(2), &start_req());
    assert_eq!(
        code(decide_with(&s, &grants(), &facts())),
        Code::UnknownPrincipal
    );
}

#[test]
fn an_ended_grant_is_refused() {
    let mut g = grants();
    g.grants[0].expires = utc_seconds(NOW);
    assert_eq!(
        code(decide_with(&sign(&key(1), &start_req()), &g, &facts())),
        Code::GrantExpired
    );
}

#[test]
fn a_repository_harness_or_account_outside_the_grant_is_refused() {
    let r = Request {
        repo: Some("secret-repo".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::RepoNotGranted);
    let r = Request {
        repo: Some("unlisted".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::RepoNotGranted);
    let r = Request {
        harness: Some("codex".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::HarnessNotGranted);
    let r = Request {
        account: Some("personal".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::AccountNotGranted);
}

#[test]
fn every_permission_skipping_mode_is_refused() {
    for m in [
        "bypassPermissions",
        "bypass",
        "--dangerously-skip-permissions",
        "dangerously-skip-permissions",
        "danger-full-access",
        "--dangerously-bypass-approvals-and-sandbox",
        "full-access",
        "Full access",
        "yolo",
        "--yolo",
        "never-ask",
        "BYPASSPERMISSIONS",
    ] {
        let r = Request {
            mode: Some(m.into()),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::Bypass, "{m}");
    }
}

#[test]
fn a_grant_file_cannot_grant_a_permission_skipping_mode() {
    for m in [
        "bypassPermissions",
        "danger-full-access",
        "yolo",
        "full-access",
    ] {
        let text = format!(
            "schema_version: 1\nrepos:\n  w: /srv/w\ngrants:\n  - principal: phone:a\n    repos: [w]\n    harnesses: [codex]\n    accounts: [default]\n    max_mode: {m}\n    max_turns: 1\n    max_budget_usd: 1\n    max_sessions: 1\n    expires: \"2030-01-01T00:00:00Z\"\n"
        );
        assert!(GrantFile::parse(&text).is_err(), "{m}");
    }
}

#[test]
fn a_mode_above_the_cap_or_unknown_is_refused() {
    let r = Request {
        mode: Some("edits".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::ModeAboveCap);
    let r = Request {
        mode: Some("admin".into()),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::UnknownMode);
}

#[test]
fn turns_or_budget_above_the_cap_are_refused() {
    let r = Request {
        max_turns: Some(21),
        ..start_req()
    };
    assert_eq!(code(decide(&r)), Code::TurnsAboveCap);
    for b in [2.01, 1e9, -1.0] {
        let r = Request {
            max_budget_usd: Some(b),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::BudgetAboveCap, "{b}");
    }
}

#[test]
fn more_sessions_than_the_grant_allows_are_refused() {
    let f = Facts {
        running: 1,
        ..facts()
    };
    assert_eq!(
        code(decide_with(&sign(&key(1), &start_req()), &grants(), &f)),
        Code::TooManySessions
    );
}

#[test]
fn a_request_carrying_env_command_path_or_args_is_refused() {
    let s = sign(&key(1), &start_req());
    for (k, v) in [
        ("env", r#"{"ANTHROPIC_API_KEY":"x"}"#),
        ("command", r#""rm -rf /""#),
        ("cwd", r#""/etc""#),
        ("path", r#""/srv/keys/.ssh""#),
        ("args", r#"["--dangerously-skip-permissions"]"#),
        ("config_dir", r#""/srv/agent/.claude""#),
    ] {
        let body = s.body.replacen('{', &format!("{{\"{k}\":{v},"), 1);
        let t = sign_body(&key(1), &body);
        assert_eq!(
            code(decide_with(&t, &grants(), &facts())),
            Code::Malformed,
            "{k}"
        );
    }
}

#[test]
fn a_path_or_option_in_a_name_field_is_refused() {
    for n in [
        "../etc",
        "/srv/src/widgets",
        "-rf",
        "a b",
        "a;b",
        "$(id)",
        ".hidden",
    ] {
        let r = Request {
            repo: Some(n.into()),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::BadName, "repo {n}");
        let r = Request {
            account: Some(n.into()),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::BadName, "account {n}");
    }
}

#[test]
fn credential_shaped_text_is_refused() {
    for b in [
        "use this key ghp_0123456789abcdefghijABCDEFGHIJ012345 to push",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----",
        "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    ] {
        let r = Request {
            brief: Some(b.into()),
            ..start_req()
        };
        assert_eq!(code(decide(&r)), Code::CredentialInText, "{b}");
    }
}

#[test]
fn send_and_stop_reach_only_sessions_this_principal_started() {
    let send = Request {
        verb: Verb::Send,
        repo: None,
        harness: None,
        account: None,
        session: Some("s-1".into()),
        brief: Some("Also update the changelog".into()),
        ..start_req()
    };
    let other = Facts {
        owner: Some(kid(3)),
        ..facts()
    };
    let s = sign(&key(1), &send);
    assert_eq!(
        code(decide_with(&s, &grants(), &other)),
        Code::SessionNotOwned
    );
    assert_eq!(
        code(decide_with(&s, &grants(), &facts())),
        Code::SessionNotOwned
    );
    let own = Facts {
        owner: Some(kid(1)),
        ..facts()
    };
    assert!(decide_with(&s, &grants(), &own).is_ok());
    let stop = Request {
        verb: Verb::Stop,
        brief: None,
        ..send.clone()
    };
    assert!(decide_with(&sign(&key(1), &stop), &grants(), &own).is_ok());
    let widen = Request {
        mode: Some("edits".into()),
        ..send
    };
    assert_eq!(
        code(decide_with(&sign(&key(1), &widen), &grants(), &own)),
        Code::ExtraField
    );
}

#[test]
fn another_partys_request_always_asks_first() {
    let a = decide_with(&sign(&key(3), &start_req()), &grants(), &facts()).expect("allowed");
    assert_eq!(a.party, "bob");
    assert!(a.ask_first);
}

#[test]
fn a_phone_request_is_bound_to_its_device_grant() {
    let t = trust();
    let body = serde_json::to_string(&start_req()).expect("json");
    let f = facts();
    let seen = |_: &str| f.seen;
    let running = |_: &str| f.running;
    let owner = |_: &str| f.owner.clone();
    let ctx = Context {
        now: NOW,
        holder: HOLDER,
        own_party: PARTY,
        nonce_seen: &seen,
        running: &running,
        session_owner: &owner,
    };
    let _ = &t;
    let ok = check(
        Origin::Phone {
            device: "ph1",
            body: &body,
        },
        &grants(),
        &ctx,
    )
    .expect("ph1");
    assert_eq!(ok.principal, "phone:ph1");
    let r = check(
        Origin::Phone {
            device: "ph2",
            body: &body,
        },
        &grants(),
        &ctx,
    );
    assert_eq!(code(r), Code::UnknownPrincipal);
}

fn sign_body(k: &SigningKey, body: &str) -> Signed {
    use ed25519_dalek::Signer;
    let sig = k.sign(format!("{}\n{body}", foremain_core::drive::SIG_DOMAIN).as_bytes());
    Signed {
        ev: 1,
        signer: foremain_core::bus::key_id(&k.verifying_key()),
        body: body.into(),
        sig: foremain_core::lab::rng::hex_lower(&sig.to_bytes()),
    }
}

/// The granted value half the time, else any of `xs`.
fn pick<'a>(rng: &mut Rng, good: &'a str, xs: &[&'a str]) -> &'a str {
    if rng.chance(0.5) {
        good
    } else {
        xs[rng.below(xs.len())]
    }
}

/// One random case: the signing key, the grants, the request, the facts.
fn random_case(rng: &mut Rng, i: usize) -> (u8, GrantFile, Request, Facts) {
    let modes = [
        "plan",
        "ask",
        "edits",
        "bypassPermissions",
        "danger-full-access",
        "yolo",
        "x",
    ];
    let names = [
        "widgets",
        "secret-repo",
        "unlisted",
        "../w",
        "claude-code",
        "codex",
        "work",
        "personal",
    ];
    let small = |n: usize| u32::try_from(n).expect("small");
    let secs = |n: usize| i64::try_from(n).expect("small");
    let signer = [1u8, 2, 3, 9][rng.below(4)];
    let mut grant_file = grants();
    for gr in &mut grant_file.grants {
        gr.max_mode = [Mode::Plan, Mode::Ask, Mode::Edits][rng.below(3)];
        gr.max_turns = small(rng.below(30)) + 1;
        gr.max_budget_usd = rng.next_f64() * 5.0;
        gr.max_sessions = small(rng.below(3)) + 1;
        gr.expires = utc_seconds(NOW + secs(rng.below(400)) - 100);
        gr.ask_first = rng.chance(0.5);
    }
    let issued = NOW + secs(rng.below(160)) - 80;
    let request = Request {
        schema_version: 1,
        nonce: format!("nonce-{i:012}-abcdef"),
        verb: Verb::Start,
        holder: if rng.chance(0.95) {
            HOLDER.into()
        } else {
            "other".into()
        },
        issued: utc_seconds(issued),
        expires: utc_seconds(issued + secs(rng.below(400))),
        repo: Some(pick(rng, "widgets", &names).into()),
        harness: Some(pick(rng, "claude-code", &names).into()),
        account: Some(pick(rng, "work", &names).into()),
        mode: rng
            .chance(0.7)
            .then(|| pick(rng, "plan", &modes).to_owned()),
        max_turns: rng.chance(0.5).then(|| small(rng.below(40))),
        max_budget_usd: rng.chance(0.5).then(|| rng.next_f64() * 6.0),
        session: None,
        brief: Some("Do the work".into()),
    };
    let facts = Facts {
        seen: rng.chance(0.05),
        running: small(rng.below(2)),
        owner: None,
    };
    (signer, grant_file, request, facts)
}

/// Every axis of an allowed decision lies inside the signer's grant.
fn assert_within(
    case: usize,
    signer: u8,
    decision: &Allowed,
    grant_file: &GrantFile,
    facts: &Facts,
) {
    let gr = grant_file
        .grant(&decision.principal)
        .expect("an allowed principal has a grant");
    assert_eq!(decision.principal, kid(signer), "case {case}");
    let (repo, path) = decision.repo.clone().expect("start names a repo");
    assert!(gr.repos.contains(&repo), "case {case}: repo");
    assert_eq!(
        grant_file.repos.get(&repo),
        Some(&path),
        "case {case}: path from the holder"
    );
    assert!(
        gr.harnesses
            .contains(decision.harness.as_ref().expect("harness")),
        "case {case}"
    );
    assert!(
        gr.accounts
            .contains(decision.account.as_ref().expect("account")),
        "case {case}"
    );
    assert!(
        decision.mode.expect("mode") <= gr.max_mode,
        "case {case}: mode"
    );
    let turns = decision.max_turns.expect("turns");
    assert!(turns >= 1 && turns <= gr.max_turns, "case {case}: turns");
    let budget = decision.max_budget_usd.expect("budget");
    assert!(
        budget.is_finite() && (0.0..=gr.max_budget_usd).contains(&budget),
        "case {case}: budget"
    );
    assert!(facts.running < gr.max_sessions, "case {case}: sessions");
    let end = foremain_core::time::parse_utc_seconds(&gr.expires).expect("time");
    assert!(NOW < end, "case {case}: grant ended");
    assert!(!facts.seen, "case {case}: replay");
    assert_eq!(
        decision.ask_first,
        gr.ask_first || decision.party != PARTY,
        "case {case}: ask"
    );
}

/// The property: whatever the request, an allowed decision never exceeds the
/// grant of the key that signed it, and some random requests are allowed.
#[test]
fn no_decision_is_wider_than_its_grant() {
    let mut rng = Rng::new(0xd71e_0002);
    let mut allowed = 0;
    for case in 0..5_000 {
        let (signer, grant_file, request, facts) = random_case(&mut rng, case);
        if let Ok(decision) = decide_with(&sign(&key(signer), &request), &grant_file, &facts) {
            allowed += 1;
            assert_within(case, signer, &decision, &grant_file, &facts);
        }
    }
    assert!(
        allowed > 50,
        "only {allowed} of 5000 random requests were allowed"
    );
}
