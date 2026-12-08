//! Phase 7 parity gate (design 17): the vectors captured from today's lens
//! TypeScript functions (`cargo xtask vectors`) give the same results from
//! `foremain.wasm`, compared byte for byte as canonical
//! JSON (keys sorted, numbers as ECMAScript prints them).
//!
//! The module under test is the built `wasm32-unknown-unknown` release
//! artifact, run in the `wasmi` interpreter: `FOREMAIN_WASM` names it, or the
//! test builds it with the pinned toolchain. The same vectors also run
//! through the native `call`, so a failure says whether the port or the wasm
//! build is at fault.
//!
//! One deliberate change from today's tools: today's private deck is the
//! generic `custom` deck (design 13.6, L6). The capture renames it, so the
//! vectors carry `custom`, its caption says `custom card`, and a custom card
//! with no type is sub-titled `Card`.

use std::path::PathBuf;
use std::process::Command;

use foremain_core::js::Json;

fn vectors(name: &str) -> Vec<(String, u32, Json, Json)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/vectors/{name}"));
    let text = std::fs::read_to_string(&path).expect("vector file");
    let doc = Json::parse(&text).expect("vector file is JSON");
    doc.get("cases")
        .and_then(Json::as_array)
        .expect("cases")
        .iter()
        .map(|c| {
            let name = c
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or("?")
                .to_owned();
            let Some(Json::Num(op)) = c.get("op") else {
                panic!("{name}: no op")
            };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let op = *op as u32;
            let req = c.get("request").cloned().unwrap_or(Json::Null);
            let resp = c.get("response").cloned().unwrap_or(Json::Null);
            (name, op, req, resp)
        })
        .collect()
}

fn all() -> Vec<(String, u32, Json, Json)> {
    let v = vectors("lens.json");
    for op in [11, 20, 22, 24, 25] {
        assert!(v.iter().any(|c| c.1 == op), "no vectors for op {op}");
    }
    assert!(v.len() >= 60, "too few vectors: {}", v.len());
    v
}

fn check(run: &mut dyn FnMut(u32, &[u8]) -> String) {
    let mut failed = Vec::new();
    let cases = all();
    for (name, op, req, want) in &cases {
        let got = run(*op, req.stringify().as_bytes());
        let got = Json::parse(&got).map_or(got, |j| j.canonical());
        let want = want.canonical();
        if got != want {
            failed.push(format!("{name} (op {op}):\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {} vectors differ:\n{}",
        failed.len(),
        cases.len(),
        failed.join("\n")
    );
}

#[test]
fn native_port_matches_todays_tools() {
    check(&mut |op, req| foremain_wasm::call(op, req));
}

/// The release `foremain.wasm`: `FOREMAIN_WASM`, or built here.
fn wasm_bytes() -> Vec<u8> {
    if let Ok(p) = std::env::var("FOREMAIN_WASM") {
        return std::fs::read(&p).unwrap_or_else(|e| panic!("FOREMAIN_WASM={p}: {e}"));
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(&root)
        .args([
            "build",
            "-p",
            "foremain-wasm",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .args(["--release", "--locked", "--quiet"])
        .env("CARGO_TARGET_DIR", &target)
        .status()
        .expect("run cargo build for foremain.wasm");
    assert!(
        status.success(),
        "building foremain.wasm failed; fix: rustup target add wasm32-unknown-unknown, or set FOREMAIN_WASM to a built module"
    );
    let p = target.join("wasm32-unknown-unknown/release/foremain_wasm.wasm");
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn built_wasm_matches_todays_tools() {
    use wasmi::{Engine, Linker, Module, Store};
    let engine = Engine::default();
    let module = Module::new(&engine, &wasm_bytes()[..]).expect("foremain.wasm loads");
    assert_eq!(
        module.imports().count(),
        0,
        "foremain.wasm must import nothing"
    );
    let mut store = Store::new(&engine, ());
    let instance = Linker::<()>::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .expect("instantiate");
    let memory = instance
        .get_memory(&store, "memory")
        .expect("memory export");
    let alloc = instance
        .get_typed_func::<i32, i32>(&store, "alloc")
        .expect("alloc");
    let free = instance
        .get_typed_func::<(i32, i32), ()>(&store, "free")
        .expect("free");
    let call = instance
        .get_typed_func::<(i32, i32, i32), i32>(&store, "foremain_call")
        .expect("foremain_call");
    let as_i32 = |n: usize| i32::try_from(n).expect("fits wasm32");
    let as_usize = |n: i32| usize::try_from(n).expect("wasm32 pointer");
    check(&mut |op, req| {
        let p = alloc.call(&mut store, as_i32(req.len())).expect("alloc");
        memory
            .write(&mut store, as_usize(p), req)
            .expect("write request");
        let r = call
            .call(
                &mut store,
                (i32::try_from(op).expect("op"), p, as_i32(req.len())),
            )
            .expect("foremain_call");
        let mut len = [0u8; 4];
        memory
            .read(&store, as_usize(r), &mut len)
            .expect("read length");
        let len = u32::from_le_bytes(len) as usize;
        let mut body = vec![0u8; len];
        memory
            .read(&store, as_usize(r) + 4, &mut body)
            .expect("read body");
        free.call(&mut store, (r, as_i32(len + 4)))
            .expect("free response");
        free.call(&mut store, (p, as_i32(req.len())))
            .expect("free request");
        String::from_utf8(body).expect("UTF-8 response")
    });
}
