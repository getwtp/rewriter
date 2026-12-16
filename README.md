# The rewriter

Prefix mapping for a response body: the pass that keeps a page's URLs inside
`/sw/` so the service worker carries them.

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
- **Not the JS pass.** `<script>` bodies are copied verbatim; a URL inside a
  JavaScript string is the JS pass's problem, and guessing at it from outside
  would corrupt programs.
- **Not a stream.** The worker buffers a body up to 2 MiB and rewrites it whole;
  past that cap the response streams unrewritten. Bounded memory first, rewriting
  when it fits. A streaming scanner is the next step, not this one.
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

## Rules

- Every behaviour is a case in `tests/grammar.rs`, named for the behaviour.
- A body that needs no mapping must come back byte-identical. That is a test.
- No dependency. The grammar this needs is small enough to own.
