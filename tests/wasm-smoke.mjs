// The wasm the worker downloads, called the way the worker calls it.
//
// `cargo test` runs the boundary on the host; this runs it out of the built
// module, so a missing export, a panic path or a wasm-only failure fails the
// build instead of shipping a body the worker cannot map.
//
//   node tests/wasm-smoke.mjs [path to rewriter.wasm]
//
// No dependencies: a browser tab is the real host, and it has this much.

import { readFile } from "node:fs/promises";

const wasm =
  process.argv[2] ?? "target/wasm32-unknown-unknown/release/rewriter.wasm";
const { instance } = await WebAssembly.instantiate(await readFile(wasm), {});
const core = instance.exports;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function fail(what) {
  console.error(`wasm smoke: ${what}`);
  process.exit(1);
}

function same(what, got, want) {
  if (got !== want) fail(`${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
}

const EXPORTS = [
  "memory",
  "rwa_alloc",
  "rwa_dealloc",
  "rwa_rewrite_html",
  "rwa_rewrite_css",
  "rwa_rewrite_js",
  "rwa_rewrite_json",
  "rwa_bound",
  "rwa_stream_open",
  "rwa_stream_write",
  "rwa_stream_read",
  "rwa_stream_pending",
  "rwa_stream_end",
  "rwa_stream_close",
  "rwa_stream_skipped",
  "rwa_stream_carry_max",
  "rwa_stream_out_max",
];
for (const name of EXPORTS) {
  if (!(name in core)) fail(`the module exports no ${name}`);
}

const ORIGIN = encoder.encode("http://127.0.0.1:8080");
const PREFIX = encoder.encode("/sw/");
const INSIDE = "/sw/http://127.0.0.1:8080";

// The worker's pattern: one allocation per span, the body written in, a free
// for every alloc, and `cap` left to `rwa_bound` unless the test is about cap.
function rewrite(kind, body, origin, prefix, cap) {
  const capUsed = cap ?? core.rwa_bound(body.length, origin.length, prefix.length);
  const input = core.rwa_alloc(Math.max(body.length, 1));
  const org = core.rwa_alloc(Math.max(origin.length, 1));
  const pre = core.rwa_alloc(Math.max(prefix.length, 1));
  const out = core.rwa_alloc(Math.max(capUsed, 1));
  try {
    const mem = () => new Uint8Array(core.memory.buffer);
    mem().set(body, input);
    mem().set(origin, org);
    mem().set(prefix, pre);
    const call = {
      html: core.rwa_rewrite_html,
      css: core.rwa_rewrite_css,
      js: core.rwa_rewrite_js,
      json: core.rwa_rewrite_json,
    }[kind];
    if (!call) fail(`no pass for ${kind}`);
    const n = call(
      input,
      body.length,
      org,
      origin.length,
      pre,
      prefix.length,
      out,
      capUsed,
    );
    return { n, body: n >= 0 ? decoder.decode(mem().slice(out, out + n)) : null };
  } finally {
    core.rwa_dealloc(input, Math.max(body.length, 1));
    core.rwa_dealloc(org, Math.max(origin.length, 1));
    core.rwa_dealloc(pre, Math.max(prefix.length, 1));
    core.rwa_dealloc(out, Math.max(capUsed, 1));
  }
}

const page = encoder.encode(
  '<meta http-equiv="refresh" content="0; url=/next"><img src="/a.png"><style>a{background:url(/bg.png)}</style>',
);
const mapped = rewrite("html", page, ORIGIN, PREFIX);
if (mapped.n < 0) fail(`a page came back refused with ${mapped.n}`);
for (const want of [
  `content="0; url=${INSIDE}/next"`,
  `src="${INSIDE}/a.png"`,
  `url(${INSIDE}/bg.png)`,
]) {
  if (!mapped.body.includes(want)) fail(`a mapped page is missing ${want}: ${mapped.body}`);
}

const js = rewrite(
  "js",
  encoder.encode('fetch("/api"); const u = "rel";'),
  ORIGIN,
  PREFIX,
);
same("a js body", js.body, `fetch("${INSIDE}/api"); const u = "rel";`);

const json = rewrite(
  "json",
  encoder.encode('{"url":"/api","n":1}'),
  ORIGIN,
  PREFIX,
);
same("a json body", json.body, `{"url":"${INSIDE}/api","n":1}`);

// The streaming boundary: a body fed in chunks, drained, ended and closed.
function streamed(kind, body, chunk) {
  const org = core.rwa_alloc(ORIGIN.length);
  const pre = core.rwa_alloc(PREFIX.length);
  new Uint8Array(core.memory.buffer).set(ORIGIN, org);
  new Uint8Array(core.memory.buffer).set(PREFIX, pre);
  const handle = core.rwa_stream_open(kind, org, ORIGIN.length, pre, PREFIX.length);
  core.rwa_dealloc(org, ORIGIN.length);
  core.rwa_dealloc(pre, PREFIX.length);
  if (handle < 1) fail(`a stream did not open: ${handle}`);
  const out = [];
  const cap = core.rwa_stream_out_max();
  const buf = core.rwa_alloc(cap);
  drain();
  for (let at = 0; at < body.length; at += chunk) {
    const piece = body.subarray(at, Math.min(at + chunk, body.length));
    const input = core.rwa_alloc(piece.length);
    new Uint8Array(core.memory.buffer).set(piece, input);
    const pending = core.rwa_stream_write(handle, input, piece.length);
    core.rwa_dealloc(input, piece.length);
    if (pending < 0) fail(`a stream write refused with ${pending}`);
    drain();
  }
  const tail = core.rwa_stream_end(handle);
  if (tail < 0) fail(`a stream end refused with ${tail}`);
  drain();
  const skipped = core.rwa_stream_skipped(handle);
  core.rwa_stream_close(handle);
  core.rwa_dealloc(buf, cap);
  return { text: decoder.decode(Uint8Array.from(out)), skipped };

  function drain() {
    for (;;) {
      const pending = core.rwa_stream_pending(handle);
      if (pending < 0) fail(`a stream pending refused with ${pending}`);
      if (pending === 0) return;
      const n = core.rwa_stream_read(handle, buf, pending);
      if (n <= 0) fail(`a stream read returned ${n}`);
      const view = new Uint8Array(core.memory.buffer, buf, n);
      for (const byte of view) out.push(byte);
    }
  }
}

const streamedPage = streamed(0, encoder.encode('<img src="/a.png"><img src="/b.png">'), 3);
same(
  "a streamed page",
  streamedPage.text,
  `<img src="${INSIDE}/a.png"><img src="${INSIDE}/b.png">`,
);
same("a streamed page with no gap", streamedPage.skipped, 0);
same("the stream carry", core.rwa_stream_carry_max(), 65536);
if (core.rwa_stream_out_max() <= core.rwa_stream_carry_max()) {
  fail("the output bound is not bigger than the carry");
}

const css = rewrite(
  "css",
  encoder.encode("@font-face { src: url(/f.woff2) }"),
  ORIGIN,
  PREFIX,
);
same("a css body", css.body, `@font-face { src: url(${INSIDE}/f.woff2) }`);

same("an empty body", rewrite("html", encoder.encode(""), ORIGIN, PREFIX).n, 0);
same(
  "a short output",
  rewrite("html", encoder.encode('<img src="/a.png">'), ORIGIN, PREFIX, 4).n,
  -1,
);
same(
  "an origin that is not UTF-8",
  rewrite("html", encoder.encode('<img src="/a.png">'), Uint8Array.of(0xff), PREFIX).n,
  -2,
);

// The bound has to be enough for the densest body the grammar allows, or the
// worker's retry would be refused too.
const dense = encoder.encode("url(/)".repeat(23_333));
const wide = encoder.encode(`http://${"a".repeat(42)}.test`);
same("a 54-byte origin", wide.length, 54);
const denseResult = rewrite("css", dense, wide, PREFIX);
if (denseResult.n < 0) fail(`a dense body came back refused with ${denseResult.n} at rwa_bound`);
same(
  "a dense body at the bound",
  denseResult.body.length,
  23_333 * (`url(`.length + PREFIX.length + wide.length + "/)".length),
);

console.log(
  `wasm smoke: ${EXPORTS.length} exports, a page, a css body and ${dense.length} dense bytes mapped`,
);
