//! The grammar corpus: what the pass may change, and what it must not.
//!
//! Every case is named for the behaviour. A case that fails says which rule a
//! page depends on, because a body that is rewritten too much is worse than one
//! that is not rewritten at all.

use rewriter::Rewriter;

const ORIGIN: &str = "http://127.0.0.1:8080";
const PREFIX: &str = "/sw/";

fn js(input: &str) -> String {
    let out = Rewriter::new(ORIGIN, PREFIX).rewrite_js(input.as_bytes());
    String::from_utf8(out).expect("rewritten JavaScript stays UTF-8")
}

fn json(input: &str) -> String {
    let out = Rewriter::new(ORIGIN, PREFIX).rewrite_json(input.as_bytes());
    String::from_utf8(out).expect("rewritten JSON stays UTF-8")
}

fn html(input: &str) -> String {
    let out = Rewriter::new(ORIGIN, PREFIX).rewrite_html(input.as_bytes());
    String::from_utf8(out).expect("rewritten HTML stays UTF-8")
}

fn css(input: &str) -> String {
    let out = Rewriter::new(ORIGIN, PREFIX).rewrite_css(input.as_bytes());
    String::from_utf8(out).expect("rewritten CSS stays UTF-8")
}

fn html_at(origin: &str, input: &str) -> String {
    let out = Rewriter::new(origin, PREFIX).rewrite_html(input.as_bytes());
    String::from_utf8(out).expect("rewritten HTML stays UTF-8")
}

/// `<prefix><origin>` is what every mapped URL starts with.
const INSIDE: &str = "/sw/http://127.0.0.1:8080";

#[test]
fn a_latin1_attribute_value_is_still_mapped() {
    // A windows-1252 page is bytes, not text. The high byte is the origin's
    // business; the URL in front of it is still ours to map.
    let out = html_bytes(b"<img src=\"/caf\xe9.png\">");
    assert_eq!(
        out,
        [
            b"<img src=\"".as_slice(),
            INSIDE.as_bytes(),
            b"/caf\xe9.png\">"
        ]
        .concat()
    );
    let out = html_bytes(b"<a href=\"http://127.0.0.1:8080/caf\xe9.png\">x</a>");
    assert_eq!(
        out,
        [
            b"<a href=\"".as_slice(),
            INSIDE.as_bytes(),
            b"/caf\xe9.png\">x</a>"
        ]
        .concat()
    );
}

#[test]
fn a_latin1_srcset_candidate_is_still_mapped() {
    let out = html_bytes(b"<img srcset=\"/a.png 1x, /caf\xe9.png 2x\">");
    assert_eq!(
        out,
        [
            b"<img srcset=\"".as_slice(),
            INSIDE.as_bytes(),
            b"/a.png 1x, ",
            INSIDE.as_bytes(),
            b"/caf\xe9.png 2x\">"
        ]
        .concat()
    );
}

#[test]
fn a_latin1_value_in_a_css_context_is_still_mapped() {
    let want = [
        b"a { background: url(".as_slice(),
        INSIDE.as_bytes(),
        b"/caf\xe9.png) }",
    ]
    .concat();
    assert_eq!(css_bytes(b"a { background: url(/caf\xe9.png) }"), want);
    let want = [
        b"<style>a { background: url(\"".as_slice(),
        INSIDE.as_bytes(),
        b"/caf\xe9.png\") }</style>",
    ]
    .concat();
    assert_eq!(
        html_bytes(b"<style>a { background: url(\"/caf\xe9.png\") }</style>"),
        want
    );
    let want = [
        b"<div style=\"background: url(".as_slice(),
        INSIDE.as_bytes(),
        b"/caf\xe9.png)\">x</div>",
    ]
    .concat();
    assert_eq!(
        html_bytes(b"<div style=\"background: url(/caf\xe9.png)\">x</div>"),
        want
    );
}

#[test]
fn a_latin1_value_that_is_not_ours_is_left_alone() {
    // Mapping is not a licence to rewrite: a value that is not ours comes back
    // byte for byte, high byte included.
    let input: &[u8] = b"<img src=\"caf\xe9.png\"><img src=\"https://cdn.other.test/caf\xe9.png\">";
    assert_eq!(html_bytes(input), input);
    let input: &[u8] = b"a { background: url(https://cdn.other.test/caf\xe9.png) }";
    assert_eq!(css_bytes(input), input);
}

fn html_bytes(input: &[u8]) -> Vec<u8> {
    Rewriter::new(ORIGIN, PREFIX).rewrite_html(input)
}

fn css_bytes(input: &[u8]) -> Vec<u8> {
    Rewriter::new(ORIGIN, PREFIX).rewrite_css(input)
}

#[test]
fn a_root_absolute_src_stays_inside_the_prefix() {
    assert_eq!(
        html(r#"<img src="/logo.png">"#),
        format!(r#"<img src="{INSIDE}/logo.png">"#)
    );
}

#[test]
fn an_absolute_src_on_the_target_stays_inside_the_prefix() {
    assert_eq!(
        html(r#"<img src="http://127.0.0.1:8080/logo.png">"#),
        format!(r#"<img src="{INSIDE}/logo.png">"#)
    );
}

#[test]
fn a_relative_src_is_left_alone() {
    assert_eq!(html(r#"<img src="logo.png">"#), r#"<img src="logo.png">"#);
    assert_eq!(
        html(r#"<img src="../a/b.png">"#),
        r#"<img src="../a/b.png">"#
    );
}

#[test]
fn a_cross_origin_src_is_left_alone() {
    assert_eq!(
        html(r#"<img src="https://cdn.other.test/logo.png">"#),
        r#"<img src="https://cdn.other.test/logo.png">"#
    );
    assert_eq!(
        html(r#"<img src="//cdn.other.test/logo.png">"#),
        r#"<img src="//cdn.other.test/logo.png">"#
    );
    assert_eq!(
        html(r#"<img src="http://127.0.0.1:9999/logo.png">"#),
        r#"<img src="http://127.0.0.1:9999/logo.png">"#
    );
}

#[test]
fn a_protocol_relative_url_on_the_target_is_mapped() {
    assert_eq!(
        html(r#"<img src="//127.0.0.1:8080/a.png">"#),
        format!(r#"<img src="{INSIDE}/a.png">"#)
    );
}

#[test]
fn an_explicit_default_port_on_the_url_matches_the_origin() {
    // The browser serialises `http://example.com:80/a.png` to
    // `http://example.com/a.png`: same origin as the target, so the same request.
    assert_eq!(
        html_at(
            "http://example.com",
            r#"<img src="http://example.com:80/a.png">"#
        ),
        r#"<img src="/sw/http://example.com/a.png">"#
    );
    assert_eq!(
        html_at(
            "http://example.com",
            r#"<img src="http://EXAMPLE.com:80/a.png">"#
        ),
        r#"<img src="/sw/http://example.com/a.png">"#
    );
    assert_eq!(
        html_at(
            "http://example.com",
            r#"<img src="//example.com:80/a.png">"#
        ),
        r#"<img src="/sw/http://example.com/a.png">"#
    );
}

#[test]
fn an_explicit_default_port_on_the_origin_matches_the_url() {
    assert_eq!(
        html_at(
            "http://example.com:80",
            r#"<img src="http://example.com/a.png">"#
        ),
        r#"<img src="/sw/http://example.com:80/a.png">"#
    );
}

#[test]
fn a_default_port_is_the_one_its_own_scheme_has() {
    assert_eq!(
        html_at(
            "https://example.com",
            r#"<img src="https://example.com:443/a.png">"#
        ),
        r#"<img src="/sw/https://example.com/a.png">"#
    );
    // `:80` is not https's default, and `:443` is not http's.
    assert_eq!(
        html_at(
            "https://example.com",
            r#"<img src="https://example.com:80/a.png">"#
        ),
        r#"<img src="https://example.com:80/a.png">"#
    );
    assert_eq!(
        html_at(
            "http://example.com",
            r#"<img src="http://example.com:443/a.png">"#
        ),
        r#"<img src="http://example.com:443/a.png">"#
    );
}

#[test]
fn a_non_default_port_is_still_a_different_origin() {
    assert_eq!(
        html_at(
            "http://example.com",
            r#"<img src="http://example.com:8080/a.png">"#
        ),
        r#"<img src="http://example.com:8080/a.png">"#
    );
    assert_eq!(
        html_at(
            "http://example.com:8080",
            r#"<img src="http://example.com:80/a.png">"#
        ),
        r#"<img src="http://example.com:80/a.png">"#
    );
    assert_eq!(
        html_at(
            "http://example.com:8080",
            r#"<img src="http://example.com:8081/a.png">"#
        ),
        r#"<img src="http://example.com:8081/a.png">"#
    );
}

#[test]
fn href_and_action_and_poster_are_mapped() {
    assert_eq!(
        html(r#"<a href="/page">x</a>"#),
        format!(r#"<a href="{INSIDE}/page">x</a>"#)
    );
    assert_eq!(
        html(r#"<form action="/post"></form>"#),
        format!(r#"<form action="{INSIDE}/post"></form>"#)
    );
    assert_eq!(
        html(r#"<video poster="/frame.png"></video>"#),
        format!(r#"<video poster="{INSIDE}/frame.png"></video>"#)
    );
}

#[test]
fn an_unquoted_value_is_mapped() {
    assert_eq!(
        html(r#"<img src=/logo.png>"#),
        format!(r#"<img src={INSIDE}/logo.png>"#)
    );
}

#[test]
fn an_object_data_url_is_mapped() {
    assert_eq!(
        html(r#"<object data="/movie.swf"></object>"#),
        format!(r#"<object data="{INSIDE}/movie.swf"></object>"#)
    );
}

#[test]
fn a_custom_data_attribute_is_not_a_url() {
    let body = r#"<img data-src="/a.png" datasrc="/b.png" data-id="c">"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_link_imagesrcset_is_mapped_candidate_by_candidate() {
    assert_eq!(
        html(r#"<link rel="preload" as="image" imagesrcset="/a.png 1x, /b.png 2x">"#),
        format!(
            r#"<link rel="preload" as="image" imagesrcset="{INSIDE}/a.png 1x, {INSIDE}/b.png 2x">"#
        )
    );
}

#[test]
fn a_meta_refresh_url_is_mapped() {
    // A refresh is a navigation: the browser reads `url=` and goes there, so a
    // root-absolute value has to stay inside the prefix like an `href`.
    assert_eq!(
        html(r#"<meta http-equiv="refresh" content="0; url=/next">"#),
        format!(r#"<meta http-equiv="refresh" content="0; url={INSIDE}/next">"#)
    );
}

#[test]
fn a_meta_refresh_url_keeps_its_delay_spacing_and_quotes() {
    assert_eq!(
        html(r#"<meta http-equiv="refresh" content="5; URL='/next'">"#),
        format!(r#"<meta http-equiv="refresh" content="5; URL='{INSIDE}/next'">"#)
    );
    assert_eq!(
        html(r#"<meta http-equiv='refresh' content=' 3 ;  url = "/next" '>"#),
        format!(r#"<meta http-equiv='refresh' content=' 3 ;  url = "{INSIDE}/next" '>"#)
    );
}

#[test]
fn a_meta_refresh_url_is_mapped_whatever_the_attribute_order() {
    // `http-equiv` after `content` is still a live refresh, so the pass reads the
    // whole tag before it decides.
    assert_eq!(
        html(r#"<meta content="0;url=/next" http-equiv=refresh>"#),
        format!(r#"<meta content="0;url={INSIDE}/next" http-equiv=refresh>"#)
    );
    assert_eq!(
        html(r#"<META CONTENT="0;url=/next" HTTP-EQUIV="Refresh">"#),
        format!(r#"<META CONTENT="0;url={INSIDE}/next" HTTP-EQUIV="Refresh">"#)
    );
}

#[test]
fn a_meta_refresh_value_that_is_not_a_url_is_left_alone() {
    // No `url=`: the delay is all there is, and it is not a URL.
    let body = r#"<meta http-equiv="refresh" content="5">"#;
    assert_eq!(html(body), body);
    // A refresh to another origin was going direct.
    let body = r#"<meta http-equiv="refresh" content="0; url=https://other.test/next">"#;
    assert_eq!(html(body), body);
    // A relative one already resolves inside the prefix.
    let body = r#"<meta http-equiv="refresh" content="0; url=next.html">"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_content_attribute_that_is_not_a_meta_refresh_is_left_alone() {
    let body =
        r#"<meta name="description" content="url=/next"><div content="0; url=/next">x</div>"#;
    assert_eq!(html(body), body);
    let body = r#"<meta http-equiv="content-type" content="0; url=/next">"#;
    assert_eq!(html(body), body);
}

#[test]
fn an_svg_xlink_href_is_mapped() {
    assert_eq!(
        html(r#"<image xlink:href="/x.png"/>"#),
        format!(r#"<image xlink:href="{INSIDE}/x.png"/>"#)
    );
    assert_eq!(
        html(r#"<use xlink:href="/s.svg#a"></use>"#),
        format!(r#"<use xlink:href="{INSIDE}/s.svg#a"></use>"#)
    );
}

#[test]
fn a_single_quoted_value_is_mapped() {
    assert_eq!(
        html(r#"<img src='/logo.png'>"#),
        format!(r#"<img src='{INSIDE}/logo.png'>"#)
    );
}

#[test]
fn attribute_names_are_case_insensitive() {
    assert_eq!(
        html(r#"<IMG SRC="/logo.png">"#),
        format!(r#"<IMG SRC="{INSIDE}/logo.png">"#)
    );
}

#[test]
fn a_query_string_is_not_escaped() {
    assert_eq!(
        html(r#"<a href="/s?q=a%20b">x</a>"#),
        format!(r#"<a href="{INSIDE}/s?q=a%20b">x</a>"#)
    );
}

#[test]
fn a_percent_in_the_path_is_escaped_once_more() {
    assert_eq!(
        html(r#"<img src="/a%2Fb.png">"#),
        format!(r#"<img src="{INSIDE}/a%252Fb.png">"#)
    );
}

#[test]
fn every_srcset_candidate_is_mapped_on_its_own() {
    assert_eq!(
        html(
            r#"<img srcset="/a.png 1x, http://127.0.0.1:8080/b.png 2x, https://cdn.other.test/c.png 3x">"#
        ),
        format!(
            r#"<img srcset="{INSIDE}/a.png 1x, {INSIDE}/b.png 2x, https://cdn.other.test/c.png 3x">"#
        )
    );
}

#[test]
fn a_script_body_is_mapped_only_where_a_string_is_a_url() {
    // A script is a JS body inside an HTML body: the attribute pass hands it to
    // the JS pass, which maps a string whose whole value is a URL and nothing
    // else. The markup inside a string is not markup and stays text.
    let body = r#"<script>var url = "/api"; var img = "<img src=/x>"; var cdn = "https://cdn.other.test/x";</script>"#;
    assert_eq!(
        html(body),
        format!(
            r#"<script>var url = "{INSIDE}/api"; var img = "<img src=/x>"; var cdn = "https://cdn.other.test/x";</script>"#
        )
    );
}

#[test]
fn a_script_that_is_not_javascript_is_not_read() {
    // `type` says what the body is. A template or a data block is not a
    // program, and a pass that ran the JS grammar over one would be guessing.
    let body = r#"<script type="text/template">var url = "/api";</script>"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_json_script_body_is_read_as_json() {
    let body = r#"<script type="application/ld+json">{"url":"/a"}</script>"#;
    assert_eq!(
        html(body),
        format!(r#"<script type="application/ld+json">{{"url":"{INSIDE}/a"}}</script>"#)
    );
}

#[test]
fn a_textarea_and_a_title_are_not_touched() {
    let body = r#"<title>a < b</title><textarea><img src="/x"></textarea>"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_raw_text_element_does_not_end_at_a_false_end_tag() {
    // The browser reads `</textareab>` as textarea text, so the `img` inside it
    // is never fetched and must not be mapped.
    let body = r#"<textarea>a</textareab><img src="/x.png"></textarea>"#;
    assert_eq!(html(body), body);
    let body = r#"<title>a</titlex><img src="/x.png"></title>"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_script_body_ends_only_at_a_real_end_tag() {
    let body = r#"<script>var a = "</scripted>";</script>"#;
    assert_eq!(html(body), body);
    let body = r#"<script>var a = "</scripted><a href=/p>x";</script>"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_comment_is_not_touched() {
    let body = r#"<!-- <img src="/x.png"> -->"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_doctype_and_an_end_tag_are_not_touched() {
    let body = r#"<!doctype html><p>x</p>"#;
    assert_eq!(html(body), body);
}

#[test]
fn a_url_that_is_not_a_network_url_is_left_alone() {
    assert_eq!(
        html(r#"<a href="mailto:a@b.test">m</a>"#),
        r#"<a href="mailto:a@b.test">m</a>"#
    );
    assert_eq!(
        html(r#"<a href="javascript:void(0)">j</a>"#),
        r#"<a href="javascript:void(0)">j</a>"#
    );
    assert_eq!(html("<a href=\"#top\">t</a>"), "<a href=\"#top\">t</a>");
    assert_eq!(html(r#"<img src="">"#), r#"<img src="">"#);
}

#[test]
fn a_style_block_rewrites_its_url_values() {
    assert_eq!(
        html(r#"<style>a { background: url(/bg.png) }</style>"#),
        format!(r#"<style>a {{ background: url({INSIDE}/bg.png) }}</style>"#)
    );
}

#[test]
fn a_style_block_ends_only_at_a_real_end_tag() {
    // `</styled>` is CSS text, not an end tag: the browser keeps reading the
    // block, so the `url()` after it is a live fetch and belongs in the prefix.
    assert_eq!(
        html("<style>a{}</styled>b{background:url(/bg.png)}</style>"),
        format!("<style>a{{}}</styled>b{{background:url({INSIDE}/bg.png)}}</style>")
    );
    assert_eq!(
        html("<style>a{}</style-x>b{background:url(/bg.png)}</style>"),
        format!("<style>a{{}}</style-x>b{{background:url({INSIDE}/bg.png)}}</style>")
    );
}

#[test]
fn a_style_block_ends_at_an_uppercase_end_tag() {
    assert_eq!(
        html("<style>a{background:url(/bg.png)}</STYLE><p>x"),
        format!("<style>a{{background:url({INSIDE}/bg.png)}}</STYLE><p>x")
    );
}

#[test]
fn a_style_attribute_rewrites_its_url_values() {
    assert_eq!(
        html(r#"<div style="background: url('/bg.png')">x</div>"#),
        format!(r#"<div style="background: url('{INSIDE}/bg.png')">x</div>"#)
    );
}

#[test]
fn a_css_document_rewrites_its_url_values() {
    assert_eq!(
        css(r#"@font-face { src: url("/f.woff2") format("woff2") }"#),
        format!(r#"@font-face {{ src: url("{INSIDE}/f.woff2") format("woff2") }}"#)
    );
}

#[test]
fn a_url_value_inside_a_css_string_or_comment_is_left_alone() {
    assert_eq!(
        css(r#"a { content: "url(/x)"; }"#),
        r#"a { content: "url(/x)"; }"#
    );
    assert_eq!(css("/* url(/x) */"), "/* url(/x) */");
}

#[test]
fn a_css_url_on_another_origin_is_left_alone() {
    assert_eq!(
        css(r#"a { background: url(https://cdn.other.test/bg.png) }"#),
        r#"a { background: url(https://cdn.other.test/bg.png) }"#
    );
}

#[test]
fn everything_but_the_mapped_value_is_byte_identical() {
    let input = "<!doctype html>\n<!-- c -->\n<DIV  Class=x  >\n  <IMG\n    alt=\"a  b\"\n    src =\n      \"/a.png\"\n  >\n</DIV>\n";
    let output = html(input);
    let expected = input.replace(r#""/a.png""#, &format!("\"{INSIDE}/a.png\""));
    assert_eq!(output, expected);
}

#[test]
fn a_body_that_needs_no_mapping_is_returned_unchanged() {
    let input = "<p>nothing to map</p>\n";
    assert_eq!(html(input), input);
}

#[test]
fn a_body_with_no_urls_at_all_survives() {
    let input = "plain text, no markup";
    assert_eq!(html(input), input);
    assert_eq!(css("p { color: red }"), "p { color: red }");
}

#[test]
fn the_mapping_decodes_back_to_the_same_target() {
    // The worker cuts the prefix off and parses the rest, so whatever the pass
    // writes has to be readable by that rule.
    for value in ["/a.png", "/a%2Fb.png", "/s?q=1"] {
        let mapped = html(&format!(r#"<img src="{value}">"#));
        let start = mapped.find(INSIDE).expect("mapped");
        let inside = &mapped[start..mapped.rfind('"').expect("closing quote")];
        let decoded = inside[INSIDE.len()..].replace("%25", "%");
        assert_eq!(
            format!("{ORIGIN}{decoded}"),
            format!("{ORIGIN}{value}"),
            "{value}"
        );
    }
}

// --- the JavaScript and JSON passes -----------------------------------------
//
// A URL built in JavaScript is the class the live tier loses pages to: the
// markup pass never looked inside a script, so `/api` resolved against the
// harness and the request left the prefix. These cases are the pass's contract,
// and every negative is as load-bearing as the positive.

#[test]
fn a_javascript_string_that_is_a_url_is_mapped() {
    assert_eq!(
        js(r#"fetch("/api/items").then((r) => r.json());"#),
        format!(r#"fetch("{INSIDE}/api/items").then((r) => r.json());"#)
    );
    // A single-quoted literal is the same literal.
    assert_eq!(
        js(r#"const u = '/api';"#),
        format!(r#"const u = '{INSIDE}/api';"#)
    );
    // A plain template literal too: no interpolation means the value is fixed.
    assert_eq!(
        js("const u = `/api`;"),
        format!("const u = `{INSIDE}/api`;")
    );
}

#[test]
fn a_javascript_string_that_is_not_a_url_is_left_alone() {
    // Relative: it already resolves inside the prefix.
    assert_eq!(js(r#"fetch("api")"#), r#"fetch("api")"#);
    // Another origin: that traffic was going direct.
    assert_eq!(
        js(r#"fetch("https://cdn.other.test/x.js")"#),
        r#"fetch("https://cdn.other.test/x.js")"#
    );
    // Not a network URL at all.
    for value in [
        r#""mailto:a@b""#,
        r#""data:text/plain,x""#,
        r#""javascript:void 0""#,
        r##""#/top""##,
    ] {
        let input = format!("const u = {value};");
        assert_eq!(js(&input), input);
    }
    // Whitespace means the value is not the URL, and mapping would change it.
    assert_eq!(js(r#"const u = " /api ";"#), r#"const u = " /api ";"#);
}

#[test]
fn a_javascript_string_with_an_escape_is_not_rewritten() {
    // `"\/api"` is `/api` to the engine. The bytes are not the value, and
    // rewriting them would be guessing at it.
    for input in [r#"const u = "\/api";"#, r#"const u = "\u002fapi";"#] {
        assert_eq!(js(input), input);
    }
}

#[test]
fn a_template_with_an_interpolation_is_not_rewritten() {
    let input = "const u = `/api/${id}`;";
    assert_eq!(js(input), input);
    let input = "const u = `${base}/api`;";
    assert_eq!(js(input), input);
}

#[test]
fn a_url_in_a_comment_is_not_a_string() {
    let input = "// const u = \"/api\";\nconst v = \"/x\";\n/* \"/y\" */ const w = \"/z\";";
    assert_eq!(
        js(input),
        format!(
            "// const u = \"/api\";\nconst v = \"{INSIDE}/x\";\n/* \"/y\" */ const w = \"{INSIDE}/z\";"
        )
    );
}

#[test]
fn a_quote_inside_a_regex_is_not_a_string() {
    // A regex literal is not a string; a quote inside it opens nothing.
    let input = r#"const re = /["']/; const u = "/api";"#;
    assert_eq!(
        js(input),
        format!(r#"const re = /["']/; const u = "{INSIDE}/api";"#)
    );
    // A `/` inside a character class does not end the regex.
    let input = r#"const re = /[/]/; fetch("/api");"#;
    assert_eq!(
        js(input),
        format!(r#"const re = /[/]/; fetch("{INSIDE}/api");"#)
    );
}

#[test]
fn a_division_is_not_a_regex() {
    // After a value a `/` divides, and the string after it is still a string.
    let input = r#"const half = total / 2; const u = "/api";"#;
    assert_eq!(
        js(input),
        format!(r#"const half = total / 2; const u = "{INSIDE}/api";"#)
    );
}

#[test]
fn a_regex_after_a_keyword_is_a_regex() {
    // `return /…/` is a regex even though an identifier precedes the slash.
    let input = r#"function f(x) { return /["']/.test(x); } const u = "/api";"#;
    assert_eq!(
        js(input),
        format!(r#"function f(x) {{ return /["']/.test(x); }} const u = "{INSIDE}/api";"#)
    );
}

#[test]
fn each_literal_of_a_concatenation_is_mapped_on_its_own() {
    // Mapping the first literal keeps the concatenation meaning what it meant:
    // the prefix plus the same query.
    assert_eq!(
        js(r#"fetch("/api" + query)"#),
        format!(r#"fetch("{INSIDE}/api" + query)"#)
    );
}

#[test]
fn a_javascript_body_with_nothing_to_map_is_byte_identical() {
    let input = "const a = 1; // a comment\nconst b = `x${a}`;\nconst c = /[a-z]+/g;\n";
    assert_eq!(js(input), input);
}

#[test]
fn a_json_url_field_is_mapped() {
    assert_eq!(
        json(r#"{"url":"/api/x","name":"x"}"#),
        format!(r#"{{"url":"{INSIDE}/api/x","name":"x"}}"#)
    );
    assert_eq!(
        json(r#"["/a","https://cdn.other.test/b","plain"]"#),
        format!(r#"["{INSIDE}/a","https://cdn.other.test/b","plain"]"#)
    );
}

#[test]
fn a_json_string_with_an_escape_or_a_space_is_left_alone() {
    for input in [
        r#"{"url":"\/api"}"#,
        r#"{"url":" /api "}"#,
        r#"{"url":"api"}"#,
    ] {
        assert_eq!(json(input), input);
    }
}

#[test]
fn a_json_body_with_nothing_to_map_is_byte_identical() {
    let input = r#"{"a":1,"b":[true,null],"c":"text"}"#;
    assert_eq!(json(input), input);
}

#[test]
fn a_request_built_by_a_fetched_script_is_mapped() {
    // The same pass over a `.js` response: the worker hands a JS body to the JS
    // grammar, not to the attribute one.
    let input = r#"addEventListener("click", () => fetch("/api/click", { method: "POST" }));"#;
    assert_eq!(
        js(input),
        format!(
            r#"addEventListener("click", () => fetch("{INSIDE}/api/click", {{ method: "POST" }}));"#
        )
    );
}

#[test]
fn a_bare_slash_is_a_separator_not_a_url() {
    // `head + "/" + tail` is how a program joins two parts. Mapping that slash
    // into the prefix would turn a concatenation into a sentence, and it cost a
    // corpus case its answer when it did.
    assert_eq!(
        js(r#"const both = a + "/" + b;"#),
        r#"const both = a + "/" + b;"#
    );
    assert_eq!(json(r#"{"sep":"/"}"#), r#"{"sep":"/"}"#);
    // A path with anything after the slash is still a URL.
    assert_eq!(
        js(r#"fetch("/api");"#),
        format!(r#"fetch("{INSIDE}/api");"#)
    );
}

#[test]
fn a_path_that_climbs_is_resolved_inside_the_origin() {
    // `/a/../../evil.example/x` names another origin once a browser collapses
    // it. Resolved here, it is `/evil.example/x` on the response's own origin,
    // and the output holds no segment a browser would collapse.
    assert_eq!(
        html(r#"<img src="/a/../../evil.example/x">"#),
        r#"<img src="/sw/http://127.0.0.1:8080/evil.example/x">"#
    );
    assert_eq!(
        html(r#"<img src="/%2e%2e/%2e%2e/evil.example/x">"#),
        r#"<img src="/sw/http://127.0.0.1:8080/evil.example/x">"#
    );
    // Above the root is the root, as in the URL parser.
    assert_eq!(
        html(r#"<img src="/../../../x.png">"#),
        r#"<img src="/sw/http://127.0.0.1:8080/x.png">"#
    );
    // The query is not a path and keeps its dots.
    assert_eq!(
        html(r#"<img src="/a/../b.png?q=/../y">"#),
        r#"<img src="/sw/http://127.0.0.1:8080/b.png?q=/../y">"#
    );
    // A name that merely contains dots is a name.
    assert_eq!(
        html(r#"<img src="/v1.2/..a/x.png">"#),
        r#"<img src="/sw/http://127.0.0.1:8080/v1.2/..a/x.png">"#
    );
}

/// Removes dot segments the way a URL parser does, over a path.
fn collapsed(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for (at, segment) in path.split('/').enumerate() {
        let decoded = segment.replace("%2e", ".").replace("%2E", ".");
        if decoded == "." {
            continue;
        }
        if decoded == ".." {
            kept.pop();
            continue;
        }
        if at == 0 || !segment.is_empty() || !kept.is_empty() {
            kept.push(segment);
        }
    }
    kept.join("/")
}

#[test]
fn every_rewritten_url_keeps_the_response_origin() {
    // The second layer: whatever a body asks for, the URL this pass emits
    // resolves — against the document it is served in — to the same target
    // origin. Checked by collapsing each emitted URL as a browser would: the
    // collapse must be a no-op, and what is left must still start with the
    // prefix and the target origin.
    let bodies = [
        r#"<a href="/a/../../evil.example/x">"#,
        r#"<a href="/%2e%2e%2fevil.example/x">"#,
        r#"<a href="/..%2f..%2fevil.example/x">"#,
        r#"<a href="//127.0.0.1:8080/./a/../b">"#,
        r#"<style>a{background:url(/a/../../evil.example/x)}</style>"#,
        r#"<script>fetch("/../../../evil.example/x")</script>"#,
        r#"<script>{"u":"/..\\/../evil.example/x"}</script>"#,
    ];
    for body in bodies {
        let out = html(body);
        for url in out.split('"').filter(|part| part.starts_with(PREFIX)) {
            let own = collapsed(url);
            assert_eq!(
                own, url,
                "a rewritten URL still holds a segment a browser would collapse: {url}"
            );
            assert!(
                url.starts_with(INSIDE),
                "a rewritten URL left the response origin: {url} in {out}"
            );
        }
    }
}

#[test]
fn an_empty_comment_closes_and_what_follows_is_mapped() {
    // `<!-->` and `<!--->` are complete comments: a parser that waits for `-->`
    // treats the rest of the document as comment text and maps nothing after it.
    assert_eq!(
        html(r#"<!--><img src="/after.png">"#),
        r#"<!--><img src="/sw/http://127.0.0.1:8080/after.png">"#
    );
    assert_eq!(
        html(r#"<!---><img src="/after.png">"#),
        r#"<!---><img src="/sw/http://127.0.0.1:8080/after.png">"#
    );
    // And a comment that is not empty still ends where it always did.
    let body = r#"<!-- <img src="/x.png"> --><img src="/y.png">"#;
    let expect = r#"<!-- <img src="/x.png"> --><img src="/sw/http://127.0.0.1:8080/y.png">"#;
    assert_eq!(html(body), expect);
}

/// Every `<prefix>` reference in a document, up to the byte that ends it.
fn emitted_urls(out: &str) -> Vec<&str> {
    let mut urls = Vec::new();
    let mut rest = out;
    while let Some(at) = rest.find(PREFIX) {
        let tail = &rest[at..];
        let end = tail.find(['"', ')', '\'', ' ']).unwrap_or(tail.len());
        urls.push(&tail[..end]);
        rest = &tail[end..];
    }
    urls
}

#[test]
fn what_follows_an_empty_comment_stays_on_the_response_origin() {
    // The buffered pass read `<!-->` and `<!--->` correctly at v0.2.0, but by
    // accident: `through("-->")` searched from the `<` of the opener, and an
    // empty comment's `-->` is inside the opener itself. A refactor that
    // searched from after the `<!--` would swallow the rest of the document —
    // `an_empty_comment_closes_and_what_follows_is_mapped` catches that — and
    // this one holds the property even when that literal is updated to match:
    // what follows the comment still resolves onto the target origin.
    for body in [
        r#"<!--><a href="/after.html">x</a>"#,
        r#"<!---><a href="/after.html">x</a>"#,
        r#"<!--><a href="/a/../../evil.example/x">x</a>"#,
        r#"<!---><style>a{background:url(/a/../../evil.example/x)}</style>"#,
    ] {
        let out = html(body);
        let urls = emitted_urls(&out);
        assert!(
            !urls.is_empty(),
            "nothing after the comment was mapped: {out}"
        );
        for url in urls {
            assert_eq!(
                collapsed(url),
                url,
                "a browser would collapse {url} in {out}"
            );
            assert!(
                url.starts_with(INSIDE),
                "{url} left the response origin in {out}"
            );
        }
    }
}
