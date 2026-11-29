//! `foremain.wasm`: a JSON-in, JSON-out ABI over `foremain-core` for lens.
//!
//! One export `foremain_call(op, ptr, len) -> ptr` plus `alloc` and `free`;
//! no imports (design 7.1). The returned pointer addresses a 4-byte
//! little-endian length followed by that many bytes of JSON; the caller frees
//! it with `free(ptr, 4 + length)`.
//!
//! Operations built so far: `0` = version. Every other operation returns
//! `{"error":"designed, not built"}`.

use serde_json::{Value, json};

/// Operation code: return `{"version": "<foremAIn version>"}`.
pub const OP_VERSION: u32 = 0;

/// Run one operation on a JSON request and return the JSON response.
/// Safe Rust; the `ffi` module only moves bytes across the boundary.
pub fn call(op: u32, request: &[u8]) -> Value {
    if !request.is_empty() && serde_json::from_slice::<Value>(request).is_err() {
        return json!({ "error": "request is not JSON" });
    }
    match op {
        OP_VERSION => json!({ "version": foremain_core::VERSION }),
        _ => json!({ "error": foremain_core::NOT_BUILT }),
    }
}

/// Frame a response as a 4-byte little-endian length plus the bytes.
pub fn frame(response: &Value) -> Vec<u8> {
    let body = response.to_string().into_bytes();
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[allow(unsafe_code)]
// Exported unmangled only on wasm32: on a native target the name `free`
// would replace the C library's allocator. Public so native builds test it.
pub mod ffi {
    use std::alloc::{Layout, alloc as raw_alloc, dealloc};

    fn layout(len: usize) -> Option<Layout> {
        Layout::from_size_align(len.max(1), 1).ok()
    }

    /// Allocate `len` bytes for the host to write a request into.
    #[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
    pub extern "C" fn alloc(len: usize) -> *mut u8 {
        match layout(len) {
            // SAFETY: the layout has a non-zero size.
            Some(l) => unsafe { raw_alloc(l) },
            None => std::ptr::null_mut(),
        }
    }

    /// Free memory returned by `alloc` or `foremain_call`.
    ///
    /// # Safety
    /// `ptr` must come from `alloc(len)` or be a `foremain_call` result whose
    /// total framed length is `len`, and must not be freed twice.
    #[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
    pub unsafe extern "C" fn free(ptr: *mut u8, len: usize) {
        if let (false, Some(l)) = (ptr.is_null(), layout(len)) {
            // SAFETY: guaranteed by the caller contract above.
            unsafe { dealloc(ptr, l) };
        }
    }

    /// Run operation `op` on the `len` request bytes at `ptr`.
    ///
    /// # Safety
    /// `ptr` must address `len` readable bytes (or `len` must be 0).
    #[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
    pub unsafe extern "C" fn foremain_call(op: u32, ptr: *const u8, len: usize) -> *mut u8 {
        let request = if len == 0 || ptr.is_null() {
            &[][..]
        } else {
            // SAFETY: guaranteed by the caller contract above.
            unsafe { std::slice::from_raw_parts(ptr, len) }
        };
        let framed = super::frame(&super::call(op, request));
        let out = alloc(framed.len());
        if !out.is_null() {
            // SAFETY: `out` was just allocated with `framed.len()` bytes.
            unsafe { std::ptr::copy_nonoverlapping(framed.as_ptr(), out, framed.len()) };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_op_returns_the_core_version() {
        assert_eq!(call(OP_VERSION, b"{}")["version"], foremain_core::VERSION);
        assert_eq!(call(OP_VERSION, b"")["version"], foremain_core::VERSION);
    }

    #[test]
    fn unknown_op_and_bad_json_are_errors() {
        assert_eq!(call(99, b"{}")["error"], foremain_core::NOT_BUILT);
        assert_eq!(call(OP_VERSION, b"{nope")["error"], "request is not JSON");
    }

    #[test]
    fn frame_prefixes_little_endian_length() {
        let f = frame(&json!({"a": 1}));
        let len = u32::from_le_bytes([f[0], f[1], f[2], f[3]]) as usize;
        assert_eq!(len, f.len() - 4);
        assert_eq!(&f[4..], br#"{"a":1}"#);
    }

    #[test]
    fn ffi_round_trip() {
        let req = b"{}";
        let p = ffi::alloc(req.len());
        // SAFETY (test): p has req.len() bytes; result framing per the module docs.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::copy_nonoverlapping(req.as_ptr(), p, req.len());
            let r = ffi::foremain_call(OP_VERSION, p, req.len());
            let len = u32::from_le_bytes(*r.cast::<[u8; 4]>()) as usize;
            let body = std::slice::from_raw_parts(r.add(4), len);
            let v: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(v["version"], foremain_core::VERSION);
            ffi::free(r, len + 4);
            ffi::free(p, req.len());
        }
    }
}
