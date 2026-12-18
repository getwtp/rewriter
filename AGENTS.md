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
node tools/wasm-names.mjs emit target/wasm32-unknown-unknown/release/rewriter.wasm dist/rewriter.wasm dist/rewriter.names.json --keep-name
node tools/wasm-names.mjs probe dist/rewriter.wasm dist/rewriter.names.json --call rwa_dealloc --args 268435440,16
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
6. **A release names its functions and its compiler.** `rewriter.names.json`
   ships beside `rewriter.wasm`, and the release body carries the `rustc -Vv`,
   the toolchain in force, the flags and every asset's sha256. A trap names an
   index the binary cannot resolve, and a binary whose compiler is unrecorded
   cannot be rebuilt; both make a release unanswerable. The compiler is
   `rust-toolchain.toml`'s pin, never the runner's default: moving it is a
   commit that says which release was built with the new one, and README.md
   carries the commands that rebuild the published asset.
