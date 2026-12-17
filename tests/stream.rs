//! The streaming pass: the same bytes out, a bounded amount held.
//!
//! Two properties are asserted here, and either one failing is a bug a page
//! would pay for:
//!
//! 1. **Agreement.** For a body that fits the carry, splitting it into chunks at
//!    any boundary must produce exactly what the buffered pass produces. A
//!    chunk boundary is where a value is hardest to read, so the corpus in this
//!    file is fed one byte at a time and in uneven patterns.
//! 2. **Bound.** A body of megabytes must stream with a carry that never grows
//!    past `CARRY_MAX`, and a single construct past it must be copied through
//!    and counted rather than buffered.

use rewriter::stream::{Kind, Stream, CARRY_MAX};
use rewriter::Rewriter;

const ORIGIN: &str = "http://127.0.0.1:8080";
const PREFIX: &str = "/sw/";
const INSIDE: &str = "/sw/http://127.0.0.1:8080";

fn buffered(kind: Kind, input: &[u8]) -> Vec<u8> {
    let rewriter = Rewriter::new(ORIGIN, PREFIX);
    match kind {
        Kind::Html => rewriter.rewrite_html(input),
        Kind::Css => rewriter.rewrite_css(input),
        Kind::Js => rewriter.rewrite_js(input),
        Kind::Json => rewriter.rewrite_json(input),
    }
}

/// Splits `input` by the sizes in `pattern`, cycling, so a two-byte value lands
/// across a boundary as often as a value that fits in one chunk.
fn streamed(kind: Kind, input: &[u8], pattern: &[usize]) -> (Vec<u8>, usize, usize) {
    let mut scanner = Stream::new(kind, ORIGIN, PREFIX);
    let mut out = Vec::new();
    let mut at = 0;
    let mut i = 0;
    let mut held = 0;
    while at < input.len() {
        let size = pattern[i % pattern.len()].max(1);
        let end = (at + size).min(input.len());
        out.extend_from_slice(&scanner.push(&input[at..end]));
        held = held.max(scanner.held());
        at = end;
        i += 1;
    }
    out.extend_from_slice(&scanner.end());
    (out, held, scanner.skipped())
}

const PATTERNS: [[usize; 5]; 6] = [
    [1, 1, 1, 1, 1],
    [2, 3, 1, 5, 7],
    [3, 1, 4, 1, 5],
    [13, 1, 29, 2, 1],
    [64, 3, 300, 1, 17],
    [4096, 1, 2, 8192, 5],
];

fn corpus() -> Vec<(Kind, &'static str)> {
    vec![
        (
            Kind::Html,
            r#"<!doctype html><html><head><title>t</title><link rel="stylesheet" href="/s.css"></head><body><img src="/a.png"><a href="https://other.test/x">x</a><p class="c">text &amp; more</p></body></html>"#,
        ),
        (
            Kind::Html,
            r#"<meta http-equiv="refresh" content="0; url=/next"><div style="background:url(/bg.png)">x</div>"#,
        ),
        (
            Kind::Html,
            r#"<!-- a comment with /a.png inside --><img src='unquoted'><img srcset="/a 1x, /b 2x"><input formaction="/go">"#,
        ),
        (
            Kind::Html,
            r#"<img alt="a > b" src="/gt.png"><img src=/bare/><img src = "/spaced.png">"#,
        ),
        (
            Kind::Html,
            r#"<textarea><img src="/not-markup"></textarea><title>/x</title><script>var u = "/api"; var s = "<img src=/no>";</script>"#,
        ),
        (
            Kind::Html,
            r#"<script type="application/json">{"url":"/j","n":1}</script><script type="text/template"><b src="/raw"></script>"#,
        ),
        (
            Kind::Html,
            r#"<style>a{background:url(/bg.png)} b{content:"url(/no)"}</style><p>after</p>"#,
        ),
        (Kind::Html, r#"<div><span>text only</span></div>"#),
        (Kind::Html, r#"trailing text with no markup"#),
        (Kind::Html, r#"<div class="open-tag"#),
        (Kind::Html, "a < b and <3 and <p>"),
        (Kind::Css, r#"a{background:url(/bg.png);color:red}"#),
        (
            Kind::Css,
            r#"@font-face{src:url("/f.woff2")} b{background:url( /x.png )}"#,
        ),
        (
            Kind::Css,
            r#"/* url(/no) */ .c{content:"url(/no)"} d{background:url(/yes.png)}"#,
        ),
        (Kind::Css, r#"p { color: red }"#),
        (Kind::Css, r#"a{background:url(/a) }/* unterminated-ish"#),
        (
            Kind::Js,
            r#"fetch("/api"); const u = '/x'; const t = `/y`; const z = "rel"; const o = "https://other.test/p";"#,
        ),
        (
            Kind::Js,
            r#"// "/no" in a line comment\n/* "/also-no" */ const re = /["']/; const u = "/yes";"#,
        ),
        (
            Kind::Js,
            r#"const half = total / 2; const u = "/api" + q; const e = "\/escaped";"#,
        ),
        (Kind::Js, r#"const s = `a${x}b`; const t = "plain";"#),
        (
            Kind::Js,
            r#"function f(x){ return /"[a-z]/.test(x); } fetch("/api")"#,
        ),
        (
            Kind::Json,
            r#"{"url":"/api/x","list":["/a","https://other.test/b"],"n":null}"#,
        ),
        (
            Kind::Json,
            r#"{"escaped":"\/a","spaced":" /b ","plain":"text"}"#,
        ),
    ]
}

#[test]
fn the_streaming_passes_agree_with_the_buffered_ones_on_chunked_input() {
    for (kind, input) in corpus() {
        let want = buffered(kind, input.as_bytes());
        for pattern in PATTERNS {
            let (got, held, skipped) = streamed(kind, input.as_bytes(), &pattern);
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&want),
                "kind {kind:?}, chunk pattern {pattern:?}, input {input:?}"
            );
            assert_eq!(skipped, 0, "a short body was copied through: {input:?}");
            assert!(held <= CARRY_MAX);
        }
    }
}

#[test]
fn a_body_over_two_mebibytes_streams_with_a_bounded_carry() {
    // Four MiB of ordinary markup: the body the worker used to give up on at its
    // 2 MiB cap. Every image is mapped, and nothing is ever held for more than a
    // tag.
    let mut body = Vec::from(b"<!doctype html><body>".as_slice());
    let mut images = 0;
    while body.len() < 4 * 1024 * 1024 {
        body.extend_from_slice(b"<img src=\"/a.png\"><p>some text, a lot of it</p>");
        images += 1;
    }
    body.extend_from_slice(b"</body>");

    let mut scanner = Stream::new(Kind::Html, ORIGIN, PREFIX);
    let mut out = Vec::new();
    let mut held = 0;
    for chunk in body.chunks(4096) {
        out.extend_from_slice(&scanner.push(chunk));
        held = held.max(scanner.held());
    }
    out.extend_from_slice(&scanner.end());
    let text = String::from_utf8(out).expect("mapped HTML stays UTF-8");

    assert_eq!(scanner.skipped(), 0);
    assert!(held <= CARRY_MAX, "held {held} bytes");
    assert_eq!(
        text.matches(&format!("src=\"{INSIDE}/a.png\"")).count(),
        images,
        "every image mapped"
    );
    assert!(text.len() > body.len());
}

#[test]
fn a_construct_over_the_carry_is_copied_through_and_counted() {
    // One tag with a 96 KiB data-URI value: too big to hold, so it is copied
    // through and counted, and the scanner picks up again at the next tag.
    let mut body = Vec::from(b"<img data-x=\"".as_slice());
    body.extend(std::iter::repeat_n(b'a', 96 * 1024));
    body.extend_from_slice(b"\"><img src=\"/after.png\">");

    let (out, held, skipped) = streamed(Kind::Html, &body, &[4096]);
    let text = String::from_utf8(out).expect("UTF-8 in, UTF-8 out");

    assert!(held <= CARRY_MAX);
    assert!(
        skipped >= 96 * 1024,
        "the over-cap tag was counted: {skipped}"
    );
    assert!(
        text.contains(&format!("src=\"{INSIDE}/after.png\"")),
        "the tag after the over-cap one is still mapped"
    );
    assert!(text.ends_with(&format!("src=\"{INSIDE}/after.png\">")));
}

#[test]
fn a_multi_megabyte_script_body_streams_and_is_mapped() {
    // A script body larger than the worker's old cap: the JS grammar reads it as
    // one body, with only the literal being held.
    let mut js = Vec::new();
    for i in 0..120_000 {
        js.extend_from_slice(format!("fetch(\"/api/{i}\");\n").as_bytes());
    }
    let mut body = Vec::from(b"<script>".as_slice());
    body.extend_from_slice(&js);
    body.extend_from_slice(b"</script>");

    let (out, held, skipped) = streamed(Kind::Html, &body, &[4096, 7, 16384]);
    let text = String::from_utf8(out).expect("UTF-8 in, UTF-8 out");

    assert!(body.len() > 2 * 1024 * 1024, "the body is over 2 MiB");
    assert_eq!(skipped, 0);
    assert!(held <= CARRY_MAX);
    assert_eq!(
        text.matches(&format!("fetch(\"{INSIDE}/api/")).count(),
        120_000
    );
    assert!(text.contains("</script>"));
}

#[test]
fn an_end_tag_split_across_chunks_still_ends_the_element() {
    let body = b"<script>var u = \"/api\";</script><img src=\"/a.png\">";
    let (out, _, skipped) = streamed(Kind::Html, body, &[29, 1, 2]);
    let text = String::from_utf8(out).expect("UTF-8 in, UTF-8 out");
    assert_eq!(skipped, 0);
    assert!(text.contains(&format!("\"{INSIDE}/api\"")));
    assert!(text.contains(&format!("src=\"{INSIDE}/a.png\"")));
}

#[test]
fn a_longer_literal_than_the_carry_is_copied_through() {
    // A 100 KiB string literal: too long to hold, so the JS scanner stops
    // holding it, copies it through, and keeps scanning after it.
    let mut body = Vec::from(b"var big = \"".as_slice());
    body.extend(std::iter::repeat_n(b'x', 100 * 1024));
    body.extend_from_slice(b"\"; var u = \"/api\";");

    let (out, held, skipped) = streamed(Kind::Js, &body, &[4096]);
    let text = String::from_utf8(out).expect("UTF-8 in, UTF-8 out");

    assert!(held <= CARRY_MAX);
    assert!(skipped >= 100 * 1024);
    assert!(text.contains(&format!("\"{INSIDE}/api\"")));
}

#[test]
fn a_body_of_no_bytes_produces_no_bytes() {
    for kind in [Kind::Html, Kind::Css, Kind::Js, Kind::Json] {
        let mut scanner = Stream::new(kind, ORIGIN, PREFIX);
        let out = scanner.push(b"");
        assert!(out.is_empty());
        assert!(scanner.end().is_empty());
        assert_eq!(scanner.held(), 0);
    }
}

#[test]
fn an_empty_comment_closes_in_the_stream_too() {
    // `<!-->` and `<!--->` are complete comments. A scanner that waits for `-->`
    // copies the rest of the document through as comment text — the URLs after
    // it are still there, and none of them is mapped.
    let body = br#"<!--><img src="/after.png"><!---><img src="/also.png">"#;
    let want = buffered(Kind::Html, body);
    for pattern in [&[1usize][..], &[2, 1], &[7, 3], &[64]] {
        let (out, held, skipped) = streamed(Kind::Html, body, pattern);
        assert_eq!(
            out, want,
            "chunks {pattern:?} disagreed with the buffered pass"
        );
        assert_eq!(skipped, 0, "chunks {pattern:?} skipped bytes");
        assert!(held <= CARRY_MAX);
    }
    let text = String::from_utf8(want).expect("rewritten HTML stays UTF-8");
    assert!(text.contains(&format!("{INSIDE}/after.png")), "{text}");
    assert!(text.contains(&format!("{INSIDE}/also.png")), "{text}");
}
