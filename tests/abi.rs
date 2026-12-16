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
