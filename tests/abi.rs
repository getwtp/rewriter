//! The `rwa_*` boundary, called the way the service worker calls it.
//!
//! The grammar corpus covers `Rewriter`; this covers the only surface the worker
//! actually sees — one allocation per span, a call, a free — so a change here
//! cannot break page loads behind a green grammar suite.

use rewriter::abi::{
    rwa_alloc, rwa_bound, rwa_dealloc, rwa_rewrite_css, rwa_rewrite_html, RWA_ERR_BAD_CONFIG,
    RWA_ERR_BAD_SPAN, RWA_ERR_SHORT_OUTPUT,
};
use rewriter::Rewriter;

const ORIGIN: &str = "http://127.0.0.1:8080";
const PREFIX: &str = "/sw/";
const INSIDE: &str = "/sw/http://127.0.0.1:8080";

/// What the call returned, and the whole output span afterwards, so a test can
/// say that a refused call wrote nothing.
struct Answer {
    n: isize,
    out: Vec<u8>,
}

impl Answer {
    fn mapped(&self) -> String {
        assert!(self.n >= 0, "the call failed with {}", self.n);
        let n = self.n as usize;
        String::from_utf8(self.out[..n].to_vec()).expect("a mapped body stays UTF-8")
    }
}

/// The host pattern: one `rwa_alloc` per span, the body and the configuration
/// written before the call, the buffer prefilled with `0xAA` to catch a stray
/// write, and every span freed afterwards. `origin` is allocated as at least one
/// byte because `rwa_alloc(0)` is null and the worker does the same.
fn call(css: bool, body: &[u8], origin: &[u8], prefix: &[u8], cap: usize) -> Answer {
    let body_len = body.len();
    let origin_len = origin.len().max(1);
    let prefix_len = prefix.len().max(1);
    let room = cap.max(1);
    unsafe {
        let input = rwa_alloc(body_len.max(1));
        let org = rwa_alloc(origin_len);
        let pre = rwa_alloc(prefix_len);
        let out = rwa_alloc(room);
        std::ptr::copy_nonoverlapping(body.as_ptr(), input, body_len);
        std::ptr::copy_nonoverlapping(origin.as_ptr(), org, origin.len());
        std::ptr::copy_nonoverlapping(prefix.as_ptr(), pre, prefix.len());
        std::ptr::write_bytes(out, 0xAA, room);
        let n = if css {
            rwa_rewrite_css(
                input,
                body_len,
                org,
                origin.len(),
                pre,
                prefix.len(),
                out,
                cap,
            )
        } else {
            rwa_rewrite_html(
                input,
                body_len,
                org,
                origin.len(),
                pre,
                prefix.len(),
                out,
                cap,
            )
        };
        let shown = std::slice::from_raw_parts(out, room).to_vec();
        rwa_dealloc(input, body_len.max(1));
        rwa_dealloc(org, origin_len);
        rwa_dealloc(pre, prefix_len);
        rwa_dealloc(out, room);
        Answer { n, out: shown }
    }
}

fn html(body: &str) -> Answer {
    call(
        false,
        body.as_bytes(),
        ORIGIN.as_bytes(),
        PREFIX.as_bytes(),
        4096,
    )
}

#[test]
fn a_mapped_body_crosses_the_boundary() {
    assert_eq!(
        html(r#"<img src="/a.png">"#).mapped(),
        format!(r#"<img src="{INSIDE}/a.png">"#)
    );
    let answer = call(
        true,
        b"a { background: url(/bg.png) }",
        ORIGIN.as_bytes(),
        PREFIX.as_bytes(),
        4096,
    );
    assert_eq!(
        answer.mapped(),
        format!("a {{ background: url({INSIDE}/bg.png) }}")
    );
}

#[test]
fn an_empty_body_returns_zero() {
    assert_eq!(
        call(false, b"", ORIGIN.as_bytes(), PREFIX.as_bytes(), 4096).n,
        0
    );
    assert_eq!(
        call(true, b"", ORIGIN.as_bytes(), PREFIX.as_bytes(), 4096).n,
        0
    );
}

#[test]
fn a_short_output_is_refused_and_leaves_the_buffer_untouched() {
    let answer = call(
        false,
        b"<img src=\"/a.png\">",
        ORIGIN.as_bytes(),
        PREFIX.as_bytes(),
        8,
    );
    assert_eq!(answer.n, RWA_ERR_SHORT_OUTPUT);
    assert!(
        answer.out.iter().all(|b| *b == 0xAA),
        "a refused call must not write into out"
    );
}

#[test]
fn an_origin_that_is_not_utf8_is_a_configuration_error() {
    // A stale or off-by-one origin buffer used to look exactly like a short
    // output, so a host never learned it had stopped rewriting.
    let answer = call(
        false,
        b"<img src=\"/a.png\">",
        &[0xff, 0xfe],
        PREFIX.as_bytes(),
        4096,
    );
    assert_eq!(answer.n, RWA_ERR_BAD_CONFIG);
}

#[test]
fn an_origin_that_is_not_an_absolute_url_is_a_configuration_error() {
    for origin in ["", "example.com", "/sw/"] {
        let answer = call(
            false,
            b"<img src=\"/a.png\">",
            origin.as_bytes(),
            PREFIX.as_bytes(),
            4096,
        );
        assert_eq!(answer.n, RWA_ERR_BAD_CONFIG, "{origin}");
    }
}

#[test]
fn a_prefix_that_is_not_utf8_is_a_configuration_error() {
    let answer = call(
        false,
        b"<img src=\"/a.png\">",
        ORIGIN.as_bytes(),
        &[0xff],
        4096,
    );
    assert_eq!(answer.n, RWA_ERR_BAD_CONFIG);
}

#[test]
fn an_empty_body_needs_no_configuration() {
    // Nothing to map and nothing to write: there is no buffer to be short and no
    // origin to be wrong about.
    let answer = call(false, b"", &[0xff, 0xfe], &[0xff], 0);
    assert_eq!(answer.n, 0);
}

#[test]
fn a_null_output_is_a_bad_span() {
    let body = b"<img src=\"/a.png\">";
    unsafe {
        let n = rwa_rewrite_html(
            body.as_ptr(),
            body.len(),
            ORIGIN.as_ptr(),
            ORIGIN.len(),
            PREFIX.as_ptr(),
            PREFIX.len(),
            std::ptr::null_mut(),
            4096,
        );
        assert_eq!(n, RWA_ERR_BAD_SPAN);
    }
}

#[test]
fn the_allocator_gives_a_span_and_no_span_for_nothing() {
    unsafe {
        assert!(rwa_alloc(0).is_null(), "an empty span has no pointer");
        let span = rwa_alloc(8);
        assert!(!span.is_null());
        std::ptr::write_bytes(span, 0x5A, 8);
        assert_eq!(std::slice::from_raw_parts(span, 8), &[0x5A; 8]);
        rwa_dealloc(span, 8);
        rwa_dealloc(std::ptr::null_mut(), 8);
        rwa_dealloc(span, 0);
    }
}

#[test]
fn the_bound_is_enough_for_a_dense_css_body() {
    // The shape a fixed growth factor gets wrong: an origin of 54 characters
    // grows a `url(/)` from 6 bytes to 59, and no multiplier the caller picks
    // for itself is right for every target. The worker used `len * 9 + 4096`.
    let origin = format!("http://{}.test", "a".repeat(42));
    assert_eq!(origin.len(), 54);
    let body = "url(/)".repeat(23_333);
    let guess = body.len() * 9 + 4096;
    let answer = call(
        true,
        body.as_bytes(),
        origin.as_bytes(),
        PREFIX.as_bytes(),
        guess,
    );
    assert_eq!(
        answer.n, RWA_ERR_SHORT_OUTPUT,
        "a 9x guess is short of a dense body"
    );

    let cap = rwa_bound(body.len(), origin.len(), PREFIX.len());
    assert!(cap > guess);
    let answer = call(
        true,
        body.as_bytes(),
        origin.as_bytes(),
        PREFIX.as_bytes(),
        cap,
    );
    assert_eq!(
        answer.mapped(),
        String::from_utf8(Rewriter::new(&origin, PREFIX).rewrite_css(body.as_bytes()))
            .expect("UTF-8")
    );
}

#[test]
fn the_bound_is_enough_for_the_densest_body_the_grammar_allows() {
    // A srcset candidate is a whole mapped URL for two bytes of input — a `/`
    // and the comma after it — which is the most a body can grow per byte.
    let mut body = String::from("<img srcset=");
    for _ in 0..1000 {
        body.push_str("/,");
    }
    body.push_str("/>");
    let cap = rwa_bound(body.len(), ORIGIN.len(), PREFIX.len());
    let answer = call(
        false,
        body.as_bytes(),
        ORIGIN.as_bytes(),
        PREFIX.as_bytes(),
        cap,
    );
    assert_eq!(
        answer.mapped(),
        String::from_utf8(Rewriter::new(ORIGIN, PREFIX).rewrite_html(body.as_bytes()))
            .expect("UTF-8")
    );
}

#[test]
fn the_bound_covers_a_body_of_no_mapping() {
    let body = "<p>nothing to map</p>\n";
    let cap = rwa_bound(body.len(), ORIGIN.len(), PREFIX.len());
    let answer = call(
        false,
        body.as_bytes(),
        ORIGIN.as_bytes(),
        PREFIX.as_bytes(),
        cap,
    );
    assert_eq!(answer.mapped(), body);
}

// --- the JS, JSON and streaming boundary ------------------------------------

use rewriter::abi::{
    rwa_rewrite_js, rwa_rewrite_json, rwa_stream_carry_max, rwa_stream_close, rwa_stream_end,
    rwa_stream_open, rwa_stream_out_max, rwa_stream_pending, rwa_stream_read, rwa_stream_skipped,
    rwa_stream_write, RWA_ERR_BAD_HANDLE, RWA_ERR_STREAM_FULL,
};

#[test]
fn a_js_body_is_mapped_through_the_boundary() {
    let body = b"fetch(\"/api\");";
    let answer = call_kind(rwa_rewrite_js, body);
    assert_eq!(
        answer.mapped(),
        format!("fetch(\"{INSIDE}/api\");"),
        "a JS body maps its URL literal"
    );
}

#[test]
fn a_json_body_is_mapped_through_the_boundary() {
    let body = br#"{"url":"/api"}"#;
    let answer = call_kind(rwa_rewrite_json, body);
    assert_eq!(answer.mapped(), format!(r#"{{"url":"{INSIDE}/api"}}"#));
}

/// The buffered host pattern, for a pass that is not HTML or CSS.
fn call_kind(
    pass: unsafe extern "C" fn(
        *const u8,
        usize,
        *const u8,
        usize,
        *const u8,
        usize,
        *mut u8,
        usize,
    ) -> isize,
    body: &[u8],
) -> Answer {
    let origin = ORIGIN.as_bytes();
    let prefix = PREFIX.as_bytes();
    let cap = rwa_bound(body.len(), origin.len(), prefix.len());
    unsafe {
        let input = rwa_alloc(body.len().max(1));
        let org = rwa_alloc(origin.len());
        let pre = rwa_alloc(prefix.len());
        let out = rwa_alloc(cap.max(1));
        std::ptr::copy_nonoverlapping(body.as_ptr(), input, body.len());
        std::ptr::copy_nonoverlapping(origin.as_ptr(), org, origin.len());
        std::ptr::copy_nonoverlapping(prefix.as_ptr(), pre, prefix.len());
        let n = pass(
            input,
            body.len(),
            org,
            origin.len(),
            pre,
            prefix.len(),
            out,
            cap,
        );
        let shown = std::slice::from_raw_parts(out, cap.max(1)).to_vec();
        rwa_dealloc(input, body.len().max(1));
        rwa_dealloc(org, origin.len());
        rwa_dealloc(pre, prefix.len());
        rwa_dealloc(out, cap.max(1));
        Answer { n, out: shown }
    }
}

/// Opens a stream of `kind` and returns its handle.
fn open(kind: u32) -> usize {
    let origin = ORIGIN.as_bytes();
    let prefix = PREFIX.as_bytes();
    let handle = unsafe {
        rwa_stream_open(
            kind,
            origin.as_ptr(),
            origin.len(),
            prefix.as_ptr(),
            prefix.len(),
        )
    };
    assert!(handle > 0, "open returned {handle}");
    handle as usize
}

/// Drains a stream's pending output into a body.
fn drain(handle: usize, out: &mut Vec<u8>) {
    let mut buf = vec![0u8; 4096];
    loop {
        let pending = rwa_stream_pending(handle);
        assert!(pending >= 0, "pending returned {pending}");
        if pending == 0 {
            return;
        }
        let n = unsafe { rwa_stream_read(handle, buf.as_mut_ptr(), buf.len()) };
        assert!(n > 0, "read returned {n}");
        out.extend_from_slice(&buf[..n as usize]);
    }
}

#[test]
fn a_body_streams_through_the_boundary_in_chunks() {
    let body: Vec<u8> = b"<img src=\"/a.png\"><p>text</p><img src=\"/b.png\">".to_vec();
    let handle = open(0);
    let mut out = Vec::new();
    for chunk in body.chunks(3) {
        let pending = unsafe { rwa_stream_write(handle, chunk.as_ptr(), chunk.len()) };
        assert!(pending >= 0, "write returned {pending}");
        drain(handle, &mut out);
    }
    let pending = rwa_stream_end(handle);
    assert!(pending >= 0);
    drain(handle, &mut out);
    assert_eq!(rwa_stream_skipped(handle), 0);
    assert_eq!(rwa_stream_close(handle), 0);

    let text = String::from_utf8(out).expect("UTF-8 in, UTF-8 out");
    assert_eq!(
        text,
        format!("<img src=\"{INSIDE}/a.png\"><p>text</p><img src=\"{INSIDE}/b.png\">")
    );
}

#[test]
fn a_stream_reports_a_handle_it_does_not_have() {
    assert_eq!(rwa_stream_pending(0), RWA_ERR_BAD_HANDLE);
    assert_eq!(rwa_stream_skipped(99), RWA_ERR_BAD_HANDLE);
    assert_eq!(rwa_stream_close(99), RWA_ERR_BAD_HANDLE);
    assert_eq!(rwa_stream_end(99), RWA_ERR_BAD_HANDLE);
}

#[test]
fn a_closed_stream_cannot_be_written_again() {
    let handle = open(2);
    assert_eq!(rwa_stream_close(handle), 0);
    let byte = b"x";
    let n = unsafe { rwa_stream_write(handle, byte.as_ptr(), byte.len()) };
    assert_eq!(n, RWA_ERR_BAD_HANDLE);
    assert_eq!(rwa_stream_close(handle), RWA_ERR_BAD_HANDLE, "closed twice");
}

#[test]
fn a_kind_that_is_not_a_grammar_is_a_bad_config() {
    let origin = ORIGIN.as_bytes();
    let prefix = PREFIX.as_bytes();
    let n = unsafe {
        rwa_stream_open(
            9,
            origin.as_ptr(),
            origin.len(),
            prefix.as_ptr(),
            prefix.len(),
        )
    };
    assert_eq!(n, rewriter::abi::RWA_ERR_BAD_CONFIG);
}

#[test]
fn every_stream_slot_is_bounded_and_reported() {
    let mut handles = Vec::new();
    for _ in 0..8 {
        handles.push(open(2));
    }
    let origin = ORIGIN.as_bytes();
    let prefix = PREFIX.as_bytes();
    let n = unsafe {
        rwa_stream_open(
            2,
            origin.as_ptr(),
            origin.len(),
            prefix.as_ptr(),
            prefix.len(),
        )
    };
    assert_eq!(n, RWA_ERR_STREAM_FULL);
    for handle in handles {
        assert_eq!(rwa_stream_close(handle), 0);
    }
}

#[test]
fn the_stream_bounds_are_constants_not_body_sizes() {
    assert_eq!(rwa_stream_carry_max(), rewriter::stream::CARRY_MAX);
    assert!(rwa_stream_out_max() > rwa_stream_carry_max());
}
