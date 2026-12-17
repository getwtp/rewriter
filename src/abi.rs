//! The WASM boundary, in the same shape as the translator's: integers and
//! pointers into linear memory, no Rust types and no panics across it.
//!
//! Host pattern:
//! ```ignore
//! let inp = rwa_alloc(len);          // body bytes in here
//! let org = rwa_alloc(o_len);        // "http://127.0.0.1:8080"
//! let pre = rwa_alloc(p_len);        // "/sw/"
//! let cap = rwa_bound(len, o_len, p_len);  // enough for any body of `len` bytes
//! let out = rwa_alloc(cap);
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
use std::cell::UnsafeCell;

use crate::stream::{Kind, Stream, CARRY_MAX};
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

/// The stream handle names no open stream: it was closed, already ended, or was
/// never opened. Repeating the call cannot help.
pub const RWA_ERR_BAD_HANDLE: isize = -4;

/// Every stream slot is in use. The host must close one before opening another.
pub const RWA_ERR_STREAM_FULL: isize = -5;

/// One write produced more output than the stream's bound allows. The stream is
/// closed, because bytes that reached it cannot be unwound; the host passes the
/// rest of the body through and reports why.
pub const RWA_ERR_OUTPUT_FULL: isize = -6;

/// How many streams can be open at once. A service worker interleaves a handful
/// of documents; more than this is a host that forgot to close one.
const MAX_STREAMS: usize = 8;

/// The most pending output one stream holds before the host has to drain it.
/// A write of [`STREAM_CHUNK`] bytes against a 64-byte origin expands to at most
/// `rwa_bound` of it, which is under a quarter of this bound.
pub const OUT_MAX: usize = 1024 * 1024;

/// The chunk the bound above is stated for. A host may write more at once; it
/// then owns the arithmetic, and `RWA_ERR_OUTPUT_FULL` is what it gets wrong.
pub const STREAM_CHUNK: usize = 16 * 1024;

struct Slot {
    stream: Option<Stream>,
    out: Vec<u8>,
}

struct Registry(UnsafeCell<[Option<Slot>; MAX_STREAMS]>);

// The module is single-threaded: a wasm instance runs one task at a time, so a
// mutable registry behind an `UnsafeCell` is the same contract as the rest of
// this boundary.
unsafe impl Sync for Registry {}

static REGISTRY: Registry = Registry(UnsafeCell::new([
    None, None, None, None, None, None, None, None,
]));

#[allow(clippy::mut_from_ref)]
fn slots() -> &'static mut [Option<Slot>; MAX_STREAMS] {
    unsafe { &mut *REGISTRY.0.get() }
}

fn slot(handle: usize) -> Option<&'static mut Slot> {
    let index = handle.checked_sub(1)?;
    slots().get_mut(index)?.as_mut()
}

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

/// A capacity that is always enough for a body of `input_len` bytes mapped
/// against an origin of `origin_len` bytes into a prefix of `prefix_len` bytes.
///
/// Only a mapped URL grows: it gains the prefix and the origin, and a `%` in its
/// path is escaped once more, so a value of `v` bytes is written as at most
/// `prefix_len + origin_len + 2v`. It also costs at least two bytes of input —
/// one for the value itself, which is never shorter than `/`, and one for
/// whatever separates it from the next — so the growth a body of `input_len`
/// bytes can reach is `input_len * (prefix_len + origin_len + 1) / 2`, and that
/// is the room this reports.
///
/// One capacity covers every body of that length, so a host can allocate once
/// and never see [`RWA_ERR_SHORT_OUTPUT`]. Saturation rather than wrapping: a
/// bound this module cannot size is one the host cannot allocate either.
#[no_mangle]
pub extern "C" fn rwa_bound(input_len: usize, origin_len: usize, prefix_len: usize) -> usize {
    let growth = prefix_len.saturating_add(origin_len).saturating_add(1);
    let room = input_len.saturating_mul(growth);
    input_len.saturating_add(room / 2 + room % 2)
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
        input,
        input_len,
        origin,
        origin_len,
        prefix,
        prefix_len,
        out,
        out_cap,
        Kind::Html,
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
        input,
        input_len,
        origin,
        origin_len,
        prefix,
        prefix_len,
        out,
        out_cap,
        Kind::Css,
    )
}

/// # Safety
///
/// Both input spans and the output span must be buffers in this module's
/// memory, and `out` must have room for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_rewrite_js(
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
        input,
        input_len,
        origin,
        origin_len,
        prefix,
        prefix_len,
        out,
        out_cap,
        Kind::Js,
    )
}

/// # Safety
///
/// Both input spans and the output span must be buffers in this module's
/// memory, and `out` must have room for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_rewrite_json(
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
        input,
        input_len,
        origin,
        origin_len,
        prefix,
        prefix_len,
        out,
        out_cap,
        Kind::Json,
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
    kind: Kind,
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
    let mapped = match kind {
        Kind::Html => rewriter.rewrite_html(body),
        Kind::Css => rewriter.rewrite_css(body),
        Kind::Js => rewriter.rewrite_js(body),
        Kind::Json => rewriter.rewrite_json(body),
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

// --- the streaming boundary -------------------------------------------------
//
// A body larger than the host wants to hold is fed in chunks: open once, write
// each chunk, read what is pending, end at the end of the body, close. The
// stream holds at most `rwa_stream_carry_max()` bytes of an unfinished construct
// and `rwa_stream_out_max()` bytes of output the host has not drained, both of
// which are constants rather than functions of the body's size.
//
// | call | returns |
// |---|---|
// | `rwa_stream_open(kind, origin, origin_len, prefix, prefix_len)` | a handle `>= 1`, or `RWA_ERR_BAD_CONFIG`, `RWA_ERR_BAD_SPAN`, `RWA_ERR_STREAM_FULL` |
// | `rwa_stream_write(handle, input, input_len)` | bytes pending, or `RWA_ERR_BAD_HANDLE`, `RWA_ERR_OUTPUT_FULL` (the stream is closed) |
// | `rwa_stream_read(handle, out, out_cap)` | bytes copied out and dropped |
// | `rwa_stream_pending(handle)` | bytes waiting to be read |
// | `rwa_stream_end(handle)` | bytes pending after the carry is flushed; the stream no longer accepts writes |
// | `rwa_stream_close(handle)` | `0`, or `RWA_ERR_BAD_HANDLE` |
// | `rwa_stream_skipped(handle)` | bytes copied through because a construct was over the carry |

/// The most a stream holds for one unfinished construct.
#[no_mangle]
pub extern "C" fn rwa_stream_carry_max() -> usize {
    CARRY_MAX
}

/// The most pending output one stream holds before the host must drain it.
#[no_mangle]
pub extern "C" fn rwa_stream_out_max() -> usize {
    OUT_MAX
}

/// The chunk `OUT_MAX` is stated for: `rwa_bound(STREAM_CHUNK, ...)` is under it.
#[no_mangle]
pub extern "C" fn rwa_stream_chunk() -> usize {
    STREAM_CHUNK
}

/// # Safety
///
/// `origin` and `prefix` must be readable buffers of the lengths given.
#[no_mangle]
pub unsafe extern "C" fn rwa_stream_open(
    kind: u32,
    origin: *const u8,
    origin_len: usize,
    prefix: *const u8,
    prefix_len: usize,
) -> isize {
    let Some(kind) = Kind::from_code(kind) else {
        return RWA_ERR_BAD_CONFIG;
    };
    if (origin.is_null() && origin_len > 0) || (prefix.is_null() && prefix_len > 0) {
        return RWA_ERR_BAD_SPAN;
    }
    let (Some(origin), Some(prefix)) = (utf8(origin, origin_len), utf8(prefix, prefix_len)) else {
        return RWA_ERR_BAD_CONFIG;
    };
    if !url::is_absolute_url(origin) {
        return RWA_ERR_BAD_CONFIG;
    }
    let slots = slots();
    let Some(index) = slots.iter().position(|slot| slot.is_none()) else {
        return RWA_ERR_STREAM_FULL;
    };
    slots[index] = Some(Slot {
        stream: Some(Stream::new(kind, origin, prefix)),
        out: Vec::new(),
    });
    (index + 1) as isize
}

/// # Safety
///
/// `input` must be readable for `input_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_stream_write(
    handle: usize,
    input: *const u8,
    input_len: usize,
) -> isize {
    let Some(slot) = slot(handle) else {
        return RWA_ERR_BAD_HANDLE;
    };
    let Some(stream) = slot.stream.as_mut() else {
        return RWA_ERR_BAD_HANDLE;
    };
    let produced = stream.push(slice(input, input_len));
    if slot.out.len() + produced.len() > OUT_MAX {
        // The bytes are already in the pass; closing is the only honest answer.
        slot.stream = None;
        slot.out.clear();
        return RWA_ERR_OUTPUT_FULL;
    }
    slot.out.extend_from_slice(&produced);
    slot.out.len() as isize
}

/// # Safety
///
/// `out` must be writable for `out_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn rwa_stream_read(handle: usize, out: *mut u8, out_cap: usize) -> isize {
    let Some(slot) = slot(handle) else {
        return RWA_ERR_BAD_HANDLE;
    };
    if out.is_null() && out_cap > 0 {
        return RWA_ERR_BAD_SPAN;
    }
    let take = out_cap.min(slot.out.len());
    if take > 0 {
        std::ptr::copy_nonoverlapping(slot.out.as_ptr(), out, take);
        slot.out.drain(..take);
    }
    take as isize
}

#[no_mangle]
pub extern "C" fn rwa_stream_pending(handle: usize) -> isize {
    match slot(handle) {
        Some(slot) => slot.out.len() as isize,
        None => RWA_ERR_BAD_HANDLE,
    }
}

/// Ends the body. The carry is flushed into the output; the stream then accepts
/// no more writes, and `close` frees the slot.
#[no_mangle]
pub extern "C" fn rwa_stream_end(handle: usize) -> isize {
    let Some(slot) = slot(handle) else {
        return RWA_ERR_BAD_HANDLE;
    };
    let Some(mut stream) = slot.stream.take() else {
        return RWA_ERR_BAD_HANDLE;
    };
    let tail = stream.end();
    if slot.out.len() + tail.len() > OUT_MAX {
        slot.out.clear();
        return RWA_ERR_OUTPUT_FULL;
    }
    slot.out.extend_from_slice(&tail);
    slot.out.len() as isize
}

/// Bytes copied through rather than read, because a single construct was over
/// the carry. A gap the host can report; `0` for a stream that has been ended.
#[no_mangle]
pub extern "C" fn rwa_stream_skipped(handle: usize) -> isize {
    match slot(handle) {
        Some(slot) => slot
            .stream
            .as_ref()
            .map(|stream| stream.skipped() as isize)
            .unwrap_or(0),
        None => RWA_ERR_BAD_HANDLE,
    }
}

#[no_mangle]
pub extern "C" fn rwa_stream_close(handle: usize) -> isize {
    let Some(index) = handle.checked_sub(1) else {
        return RWA_ERR_BAD_HANDLE;
    };
    let slots = slots();
    let Some(entry) = slots.get_mut(index) else {
        return RWA_ERR_BAD_HANDLE;
    };
    if entry.take().is_none() {
        return RWA_ERR_BAD_HANDLE;
    }
    0
}
