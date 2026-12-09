//! The viewer protocol, `leaf.viewer.v1` (docs/foreleaf.md 2.4): the
//! messages the runtime and `open`'s viewer send are the three the Rust type
//! and schemas/leaf-viewer.v1.json describe.

use std::collections::BTreeSet;

use foremain_leaf::model::ViewerMessage;
use serde_json::json;

/// Every `leaf: '<tag>'` a script sends.
fn tags(js: &str) -> BTreeSet<String> {
    js.match_indices("leaf: '")
        .map(|(i, m)| {
            let rest = &js[i + m.len()..];
            rest[..rest.find('\'').unwrap()].to_owned()
        })
        .collect()
}

#[test]
fn the_scripts_send_only_the_three_messages() {
    let runtime = include_str!("../runtime/runtime-1.0.0.js");
    let viewer = include_str!("../web/viewer.js");
    let all: BTreeSet<String> = tags(runtime).union(&tags(viewer)).cloned().collect();
    assert_eq!(
        all,
        BTreeSet::from(["event".into(), "ready".into(), "result".into()])
    );
}

#[test]
fn each_message_as_the_scripts_build_it_reads_as_the_type() {
    // The shapes of runtime-1.0.0.js's emit() and viewer.js's post() calls.
    for m in [
        json!({"leaf": "ready", "viewer": "v:7Hq2xZ"}),
        json!({"leaf": "event", "event": {"control": "approve", "kind": "choice", "value": "yes",
            "viewer": "v:7Hq2xZ", "id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a", "at": "2026-12-08T10:04:11Z"}}),
        json!({"leaf": "result", "id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a", "stored": true, "seq": 3}),
        json!({"leaf": "result", "id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a", "stored": false, "error": "LEAF-050 not an option"}),
        json!({"leaf": "result", "id": "b5d0f1c2-4c1e-4d0e-9a5b-1f2e3d4c5b6a", "stored": false, "retrying": true}),
    ] {
        let read: ViewerMessage =
            serde_json::from_value(m.clone()).unwrap_or_else(|e| panic!("{m}: {e}"));
        assert_eq!(serde_json::to_value(&read).unwrap(), m);
    }
    assert!(serde_json::from_value::<ViewerMessage>(json!({"leaf": "close"})).is_err());
}
