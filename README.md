# The rewriter

Prefix mapping for a response body: the pass that keeps a page's URLs inside
`/sw/` so the service worker carries them — in HTML attributes and CSS `url()`,
in a JavaScript string literal whose whole value is a URL, in a JSON string
value, and over a body that arrives in chunks instead of being held whole.

```sh
cd rewriter && cargo test && cargo clippy --all-targets && cargo fmt --check
cd rewriter && cargo build --release --target wasm32-unknown-unknown   # rewriter.wasm
cd rewriter && node tests/wasm-smoke.mjs       # calls the built wasm once
```

## Why it exists

A proxied page lives at `/sw/<target url>`. A relative URL resolves inside that
prefix and comes back through the worker, which is why the v1 browser path could
load `example.com` with no rewriting. A root-absolute or absolute URL does not:
`/logo.png` resolves against the harness origin, the request never reaches the
relay, and the page is missing pieces. The corpus recorded exactly that as
`root-absolute-url`, and this crate is the answer to it.

## What it changes

| Where | What | Example |
|---|---|---|
| HTML attributes | `href`, `xlink:href`, `src`, `srcset`, `imagesrcset`, `action`, `poster`, `formaction`, `data` | `<img src="/a.png">` → `<img src="/sw/http://host/a.png">` |
| HTML `style` attribute and `<style>` block | `url()` values | `background: url(/bg.png)` |
| HTML `content` of a `<meta http-equiv="refresh">` | the `url=` value only | `content="0; url=/next"` → `content="0; url=/sw/http://host/next"` |
| A CSS response body | `url()` values | `@font-face { src: url(/f.woff2) }` |
| A JS response body, or a `<script>` whose `type` is JavaScript | a string literal whose **whole** value is a URL | `fetch("/api")` → `fetch("/sw/http://host/api")` |
| A JSON response body, or a `<script type="application/json">` | a string value whose whole value is a URL | `{"url":"/api"}` → `{"url":"/sw/http://host/api"}` |

Nothing else. A relative URL is left alone (it already works), a URL on another
origin is left alone (that traffic was going direct), and a `mailto:`, `data:`,
`javascript:` or `#fragment` is not a network URL at all. A literal `%` in a
mapped path is escaped once more, because the worker decodes the prefix slice;
the crate's tests assert that whatever it writes decodes back to the same target.

A `meta` refresh is a navigation the browser performs without a status line, so
it is mapped the way the worker maps a `Refresh:` header: only the `url=` value
moves into the prefix, and the delay, the spacing and the quotes stay the
page's. `http-equiv` may come before or after `content`.

## What it is not

- **Not a DOM.** No tree, no document model, no interpretation. A scanner that
  copies bytes and looks only at the values it is about to write.
- **Not a JavaScript parser or an interpreter.** The JS pass is lexical: it finds
  string and template literals, and it maps one only when its whole value is a
  URL. A URL assembled at run time — by `+`, by a template with `${}`, by
  `String.replace`, from user input — is left exactly as written. That is a gap
  a proxy client can see, not a rewrite this pass pretends to make.
- **Not a resolver.** It does not resolve a relative URL, follow a redirect, or
  know what a page intends; it compares a value to the target origin and
  re-expresses the ones that point at it.
- **Not a cache, a sandbox, or a policy engine.** It maps URLs and has no opinion
  about the page.

## Boundary

`rwa_*` in `src/abi.rs`, in the same shape as the translator's `waf_*`:
integers and pointers into linear memory, no Rust types crossing it.

```js
// Enough room for any body of `len` bytes; a caller that guesses instead may be
// refused, which is a failure it cannot tell from a broken configuration.
const cap = rwa_bound(len, o_len, p_len);
const n = rwa_rewrite_html(input, len, origin, o_len, prefix, p_len, out, cap);
// n >= 0: read `out..out+n` (0 for a body of no bytes)
// -1: `cap` was short, nothing written — retry with `rwa_bound`
// -2: the configuration is wrong (origin or prefix is not UTF-8, origin is not
//     an absolute URL); passing the body through again will not help
// -3: a pointer the call needs is null
```

| code | name | meaning |
|---|---|---|
| `>= 0` | — | bytes written to `out`: the mapped body |
| `-1` | `RWA_ERR_SHORT_OUTPUT` | `out_cap` is short of the mapped body; nothing was written. Retry with at least `rwa_bound` |
| `-2` | `RWA_ERR_BAD_CONFIG` | `origin` or `prefix` is not UTF-8, or `origin` is not an absolute `scheme://authority` URL |
| `-3` | `RWA_ERR_BAD_SPAN` | `out` is null, or a span that needs reading is null |

The streaming boundary is `rwa_stream_open/write/read/pending/end/close`, with
`rwa_stream_carry_max()` (65536) and `rwa_stream_out_max()` (1048576) as the two
bounds, plus `-4` a handle that does not exist, `-5` every stream slot in use,
and `-6` a write that produced more pending output than the bound allows, which
also closes the stream rather than losing the bytes silently.

```js
const h = rwa_stream_open(0 /* html */, origin, o_len, prefix, p_len);
let n = rwa_stream_write(h, chunk, chunk_len);   // >= 0: bytes pending
rwa_stream_read(h, out, out_len);                // drain, in order
n = rwa_stream_end(h);                           // flush the carry
rwa_stream_skipped(h);                           // bytes a construct over the carry left unmapped
rwa_stream_close(h);
```

A host that cannot tell a short buffer from a wrong origin never learns that it
has stopped rewriting, so the two are separate codes: `-1` is worth a second
call, `-2` and `-3` are the caller's bug.

`rwa_bound(input_len, origin_len, prefix_len)` is the capacity to allocate
instead of guessing: the rewriter inserts the prefix and the origin into every
mapped URL and escapes a `%` in its path, so a body grows by at most
`input_len * (prefix_len + origin_len + 1) / 2`. A fixed multiplier cannot be
right for every target — 9x is short of a body of `url(/)` against a 54-byte
origin — and a refused call is silent in the worker, so the page just loads
with its root-absolute URLs intact.

## Reading a trap

A trap names an index and stops there:

    RuntimeError: unreachable at wasm://wasm/00266d6e:wasm-function[1701]

Every release publishes `rewriter.names.json` beside `rewriter.wasm`, mapping
each function index to the symbol the linker emitted for the build that
produced those bytes.

```sh
node tools/wasm-names.mjs resolve rewriter.names.json 1701
```

The map holds only for the module whose `sha256` it records — indices move when
the compiler, the flags or the code move, so a map from another build is wrong
rather than close, and `probe` refuses one that does not match. The name section
stays in `rewriter.wasm` because it is 8.8 KiB of a 77.2 KiB module; the map is
published anyway, since a copied file outlives a section.

## Rebuilding a release

The compiler is pinned in [rust-toolchain.toml](rust-toolchain.toml): rustup
installs that version, `clippy`, `rustfmt` and `wasm32-unknown-unknown` on the
first `cargo` command, and CI refuses to build on any other. So a published
asset can be rebuilt from its tag instead of only on the runner that happened
to make it. `v0.2.1` is **79,099 bytes**, sha256
`1f06fabce8449542da19e17bcc645008ea08b852c1e3171157302aa7569990d9`. Three
commands at the tag rebuild it, and the last must print that digest:

```sh
git checkout v0.2.1 && git checkout main -- tools/wasm-names.mjs   # this tag predates the map tool
cargo build --release --target wasm32-unknown-unknown
node tools/wasm-names.mjs emit target/wasm32-unknown-unknown/release/rewriter.wasm dist/rewriter.wasm dist/rewriter.names.json --keep-name && sha256sum dist/rewriter.wasm
```

What the bytes depend on is the compiler, the target, the flags and the host:
`rustc 1.100.1`, `wasm32-unknown-unknown`, the default release profile, no
`RUSTFLAGS` — and `x86_64-unknown-linux-gnu`, which is what CI runs. The same
rustc on Windows embeds `\`-separated source paths where this module has `/`,
which is 79,100 bytes and a different digest, so rebuild on Linux. A tag needs
no toolchain installation of its own: the pin travels with the checkout.

## Rules

- Every behaviour is a case in `tests/grammar.rs`, named for the behaviour.
- A body that needs no mapping must come back byte-identical. That is a test.
- No dependency. The grammar this needs is small enough to own.
