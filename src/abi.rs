//! The WASM boundary, in the same shape as the translator's: integers and
//! pointers into linear memory, no Rust types and no panics across it.
//!
//! Host pattern:
//! ```ignore
//! let inp = rwa_alloc(len);          // body bytes in here
//! let org = rwa_alloc(o_len);        // "http://127.0.0.1:8080"
//! let pre = rwa_alloc(p_len);        // "/sw/"
//! let out = rwa_alloc(cap);          // room for the rewritten body
//! let n = rwa_rewrite_html(inp, len, org, o_len, pre, p_len, out, cap);
//! match n {
//!     n if n >= 0 => read memory[out..out + n],
//!     RWA_ERR_SHORT_OUTPUT => retry with a bigger `out`,
//!     _ => pass the body through, and fix the caller,
//! }
//! ```
//!
//! Return values, all `isize`:
//!
//! | value | name | meaning |
//! |---|---|---|
//! | `>= 0` | — | bytes written to `out`: the mapped body. `0` for a body of no bytes |
//! | `-1` | [`RWA_ERR_SHORT_OUTPUT`] | `out_cap` is short of the mapped body. Nothing was written; retry with at least [`rwa_bound`] |
//! | `-2` | [`RWA_ERR_BAD_CONFIG`] | `origin` or `prefix` is not UTF-8, or `origin` is not an absolute `scheme://authority` URL |
//! | `-3` | [`RWA_ERR_BAD_SPAN`] | `out` is null, or a span that needs reading is null |
//!
//! A body of no bytes returns `0` before the configuration is looked at: there
//! is nothing to read and nothing to write, so there is nothing to be wrong.

use std::alloc::{alloc, dealloc, Layout};

use crate::url;
use crate::Rewriter;

/// `out_cap` was smaller than the mapped body, and nothing was written.
pub const RWA_ERR_SHORT_OUTPUT: isize = -1;

/// `origin` or `prefix` is not UTF-8, or `origin` is not an absolute URL.
/// Repeating the call cannot help: the caller's configuration is wrong.
pub const RWA_ERR_BAD_CONFIG: isize = -2;

/// A pointer the call needs is null. The caller passed a span it cannot read or
/// a buffer it cannot write.
pub const RWA_ERR_BAD_SPAN: isize = -3;

#[no_mangle]
pub extern "C" fn rwa_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    unsafe { alloc(Layout::from_size_align_unchecked(len, 1)) }
}

/// # Safety
///
/// `ptr` must come from `rwa_alloc` with the same `len`, and must not be
/// used again afterwards.
#[no_mangle]
pub unsafe extern "C" fn rwa_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    dealloc(ptr, Layout::from_size_align_unchecked(len, 1));
}

/// # Safety
///
/// Both input spans and the output span must be buffers in this module's
/// memory, and `out` must have room for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_rewrite_html(
    input: *const u8,
    input_len: usize,
    origin: *const u8,
    origin_len: usize,
    prefix: *const u8,
    prefix_len: usize,
    out: *mut u8,
    out_cap: usize,
) -> isize {
    run(
        input, input_len, origin, origin_len, prefix, prefix_len, out, out_cap, false,
    )
}

/// # Safety
///
/// Both input spans and the output span must be buffers in this module's
/// memory, and `out` must have room for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_rewrite_css(
    input: *const u8,
    input_len: usize,
    origin: *const u8,
    origin_len: usize,
    prefix: *const u8,
    prefix_len: usize,
    out: *mut u8,
    out_cap: usize,
) -> isize {
    run(
        input, input_len, origin, origin_len, prefix, prefix_len, out, out_cap, true,
    )
}

#[allow(clippy::too_many_arguments)]
unsafe fn run(
    input: *const u8,
    input_len: usize,
    origin: *const u8,
    origin_len: usize,
    prefix: *const u8,
    prefix_len: usize,
    out: *mut u8,
    out_cap: usize,
    css: bool,
) -> isize {
    if input_len == 0 {
        return 0;
    }
    if input.is_null() || out.is_null() {
        return RWA_ERR_BAD_SPAN;
    }
    if (origin.is_null() && origin_len > 0) || (prefix.is_null() && prefix_len > 0) {
        return RWA_ERR_BAD_SPAN;
    }
    let body = slice(input, input_len);
    let (Some(origin), Some(prefix)) = (utf8(origin, origin_len), utf8(prefix, prefix_len)) else {
        return RWA_ERR_BAD_CONFIG;
    };
    if !url::is_absolute_url(origin) {
        return RWA_ERR_BAD_CONFIG;
    }
    let rewriter = Rewriter::new(origin, prefix);
    let mapped = if css {
        rewriter.rewrite_css(body)
    } else {
        rewriter.rewrite_html(body)
    };
    if mapped.len() > out_cap {
        return RWA_ERR_SHORT_OUTPUT;
    }
    std::ptr::copy_nonoverlapping(mapped.as_ptr(), out, mapped.len());
    mapped.len() as isize
}

unsafe fn slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

unsafe fn utf8<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
    std::str::from_utf8(slice(ptr, len)).ok()
}
