# Changelog

## 0.1.0 — 2026-12-15

The first release as its own repository. It was written and tested inside
[wayfarer](https://github.com/getwtp/wayfarer), where it took the browser
corpus from two known gaps to none, and it left with its history.

- Prefix mapping for URL-bearing HTML attributes — `href`, `src`, `srcset`,
  `action`, `poster`, `data`, `formaction` and the rest of the table in
  `src/html.rs` — and for `url()` values in CSS.
- One rule only: a URL that resolves to the response's own target is
  re-expressed inside `/sw/`; anything else is returned exactly as the origin
  sent it, byte for byte.
- `rewriter.wasm` for the service worker, with the grammar corpus in
  `tests/grammar.rs` covering the shapes that broke pages before it existed.
