# AGENTS.md

Instructions for anyone working in this repository.

## What this is

`rewriter` is one pass over a response body: it maps URL-bearing HTML attributes
and CSS `url()` values so that a page served at `/sw/<target>` keeps its own
URLs inside the prefix. It is a pure function — bytes in, bytes out — and it
knows nothing about WTP, the relay, the worker or the product.

That is the whole reason it can live here: anyone serving a proxied page needs
this pass, and needs nothing else from Wayfarer to use it.

## The one rule

A URL that resolves to the response's own target is re-expressed in the prefix.
Everything else — a cross-origin URL, a `data:` URI, a fragment, a mailto — is
returned exactly as the origin sent it, byte for byte. There are no site patches
and no heuristics: a shape this pass does not understand is left alone, which is
the failure a reader can see and report.

## Commands

```sh
cargo test                       # the grammar corpus, the boundary, and the negatives
cargo clippy --all-targets       # must be clean; clippy::all is denied
cargo fmt --check
cargo build --release --target wasm32-unknown-unknown   # rewriter.wasm
node tests/wasm-smoke.mjs        # the built wasm, called the way the worker calls it
```

## Rules

1. **Grammar first, then the change.** A new attribute or a new CSS context
   arrives with a case in `tests/grammar.rs` that fails before it passes.
2. **Never rewrite what you cannot parse.** Leaving a URL alone is always
   acceptable; emitting a wrong one is not.
3. **No dependency on the data path without a reason in the commit.** The wasm
   is downloaded by a browser tab.
4. **Tests are part of the change**, named for the behaviour.
5. **Commits**: imperative subject under ~70 characters, body explains why,
   always pushed. Tags `v*` publish `rewriter.wasm` as a release asset, which is
   what consumers pin.
