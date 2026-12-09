//! Fuzz foreleaf's check and stamp (docs/foreleaf.md 2.2): a page is
//! untrusted input, so any text must be checked without a panic, and a page
//! `build` stamps must never be refused for its runtime or its policy.

#![no_main]

use foremain_leaf::{build, page};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _ = page::check(text);
    if let Ok(stamped) = build::hand_written(text, false) {
        let r = page::check(&stamped);
        for f in &r.refusals {
            assert!(
                f.code != "LEAF-030" && f.code != "LEAF-034",
                "a stamped page was refused with {}: {}",
                f.code,
                f.message
            );
        }
    }
});
