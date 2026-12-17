# Changelog

## 0.2.1 — 2026-12-17

A patch release for two ways a page could steer the pass from its own body. Both
are about what a browser makes of the output rather than which grammar it was
written in, and both are shapes a page can arrange: a dot-segment path that
climbs out of the response's origin, and an empty comment that swallows the rest
of the document.

- **A page could move the rewriting pass to another origin with a dot-segment
  path.** `/a/../../evil.example/x` resolves to the response's own origin as a
  string, but the pass emitted it after the prefix as written, and a browser
  collapsing the dot segments reads `evil.example` as the authority — a URL the
  pass itself produced, pointing off-origin. `.` and `..` (including the `%2e`
  spellings the parser decodes) are now resolved before the prefix is applied, so
  `/a/../../evil.example/x` is emitted as `/sw/http://host/evil.example/x` and no
  output holds a segment a browser would collapse.
  `a_path_that_climbs_is_resolved_inside_the_origin` reproduces the escape,
  `every_rewritten_url_keeps_the_response_origin` holds every emitted URL over
  HTML, CSS, JS and JSON bodies to that invariant, and `resolve_dots` in
  `src/url.rs` is the fix.
- **A page could truncate a streamed body with an empty comment.** `<!-->` and
  `<!--->` are complete comments to a browser, but the streaming scanner waited
  for `-->` and copied everything after them through as comment text, so on a
  body that arrived in chunks a page that opened a comment that way had every
  later URL left unmapped. **The buffered pass was already right at `v0.2.0`**:
  it searched for `-->` from the `<` of the opener, and an empty comment's `-->`
  is inside the opener itself, so it closed there whether or not anyone meant it
  to. The fix names the two empty forms in `src/html.rs` instead of leaving the
  buffered pass to the overlap, and reads them in `src/stream.rs`, which is the
  half that was wrong.
  `an_empty_comment_closes_in_the_stream_too` reproduces the truncation — red at
  `v0.2.0` at 1, 2, 3, 7 and 64-byte chunks, green at all five now —
  `an_empty_comment_closes_and_what_follows_is_mapped` holds the buffered pass,
  which passed at `v0.2.0` and has to keep passing, and
  `what_follows_an_empty_comment_stays_on_the_response_origin` resolves the URL
  after the comment instead of comparing bytes, so a pass that reads the comment
  but leaves what follows it off-origin cannot pass.
- No ABI change: the `rwa_*` calls, their return codes and the 17 exports are
  those of 0.2.0.
- `rewriter.wasm` is 79,100 bytes as built on DESKTOP-OKF8SI2 with rustc 1.100.1,
  against 75,605 for a `v0.2.0` build on the same machine and 75,607 for the
  `v0.2.0` release asset; recorded, not judged — there is no size budget.

## 0.2.0 — 2026-12-17

The release where the pass reads the rest of a page, and stops needing the whole
body in memory. Both additions keep the crate's one rule: a value that is
exactly a URL on the target origin is re-expressed, and everything else comes
back byte for byte.

- **A JavaScript string pass.** A string or template literal whose whole value
  is a URL is mapped: `fetch("/api")` becomes `fetch("/sw/http://host/api")`. A
  literal with an escape, a template with `${}`, a relative URL, another origin,
  and every URL built at run time are left alone. Comments and regex literals are
  skipped with the lexical rules a tokenizer uses, never parsed; a regex is
  copied through, never rewritten. `<script>` bodies are routed by their `type`
  (`module` and the JavaScript MIME types to the JS pass, `application/json`,
  `application/ld+json`, `importmap` and `speculationrules` to JSON, anything
  else copied through).
- A literal that is exactly `"/"` is not mapped in a JS or JSON body. A program
  that joins parts holds that slash as a string, and mapping it turned
  `a + "/" + b` into a sentence: the corpus's `range-resume` and
  `post-multipart` cases caught it on two engines. An attribute's `href="/"` is
  still the root and is still mapped, because there it is a URL.
- **A JSON string pass.** `{"url":"/api"}` becomes `{"url":"/sw/http://host/api"}`.
  An escaped string is left alone, because its bytes are not its value; a
  response of `application/json` and a JSON `<script>` both go through it.
- **A streaming scanner.** `stream::Stream` reads a body in chunks with a 64 KiB
  carry and no whole-body buffer; a construct past the carry is copied through
  and counted rather than held. The worker can now map a body over its 2 MiB
  buffer instead of streaming it unrewritten. `tests/stream.rs` asserts the
  streaming and buffered passes produce identical bytes for every grammar at
  every chunk boundary, and that a four-megabyte body streams with the carry
  under its bound.
- **The boundary grows** `rwa_rewrite_js`, `rwa_rewrite_json` and the
  `rwa_stream_*` calls, with `-4` a stale handle, `-5` no free stream slot and
  `-6` output over the pending bound. The buffered calls and their return codes
  are unchanged.
- `rewriter.wasm` is 75,607 bytes as built on capy-hollis-vm, up from 42,273 for
  `v0.1.1`: three more grammars and a streaming driver, and a rebuild can differ
  by a few bytes. There is no size budget — CI runs the
  artifact rather than weighing it — so this is recorded, not judged.

## 0.1.1 — 2026-12-15

A patch release. Nothing the pass already mapped changed meaning, and every
failure is still a negative return, so a host that does not know the new codes
keeps working; what is new is that a host can size its buffer instead of guessing
and can tell a stale origin from a full one.

- The `rwa_*` boundary reports why a call failed instead of `-1` for
  everything: `-1` a short `out`, `-2` a configuration the pass cannot use (a
  non-UTF-8 origin or prefix, or an origin that is not an absolute URL), `-3` a
  null pointer. A host with a stale origin buffer used to see the same `-1` as a
  host with a small buffer, and rewrite nothing from then on.
- A body of no bytes returns `0` whatever the configuration is.
- `rwa_bound(input_len, origin_len, prefix_len)` reports a capacity that is
  always enough, so a host no longer has to guess a growth factor: the worker's
  `len * 9 + 4096` is short for a dense CSS body against a long origin, and
  being refused there leaves the page's URLs unmapped with nothing saying why.
- The `url=` value of a `<meta http-equiv="refresh">` is mapped, which is the
  navigation the harness used to lose: a refresh to `/next` now goes through
  `/sw/` like an `href`, and the delay and quoting are copied through.
- Map `data` (`<object>`), `imagesrcset` (`<link>`) and `xlink:href` (SVG
  `<image>` and `<use>`) as well, each candidate of `imagesrcset` on its own.
- A `<style>`, `<script>`, `<textarea>` or `<title>` element now ends only at a
  real end tag: `</styled` is text, so the CSS after it is mapped like the rest
  of the block.
- Attribute values and CSS `url()` values are read as bytes, so a page that is
  not UTF-8 — a windows-1252 path — maps instead of being skipped.
- An origin comparison ignores a port that is the scheme's default, so
  `http://example.com:80/a.png` against `http://example.com` is the same origin,
  as it is to the browser.
- `rewriter.wasm` is 42,273 bytes, down from 51,754 for the `v0.1.0` release
  asset. Reading attribute and `url()` values as bytes, and scanning for a real
  end tag, cost less than the UTF-8 decoding they replaced. There is no size
  budget — CI runs the artifact rather than weighing it — so this is recorded,
  not judged.

## 0.1.0 — 2026-12-15

The first release as its own repository. It was written and tested inside
[wayfarer](https://github.com/getwtp/wayfarer), where it took the browser
corpus from two known gaps to none, and it left with its history.

- Prefix mapping for URL-bearing HTML attributes — `href`, `src`, `srcset`,
  `action`, `poster`, `formaction` — and for `url()` values in CSS.
- One rule only: a URL that resolves to the response's own target is
  re-expressed inside `/sw/`; anything else is returned exactly as the origin
  sent it, byte for byte.
- `rewriter.wasm` for the service worker, with the grammar corpus in
  `tests/grammar.rs` covering the shapes that broke pages before it existed.
