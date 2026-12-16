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
  "rwa_bound",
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
    const call = kind === "css" ? core.rwa_rewrite_css : core.rwa_rewrite_html;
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
