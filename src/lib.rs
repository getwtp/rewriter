//! The rewriter: prefix mapping for a response body.
//!
//! A proxied page lives under `/sw/<target url>`, and a URL is only carried by
//! the worker if it stays under that prefix. Relative URLs do; root-absolute
//! and absolute ones do not, so a body that mentions `/logo.png` or
//! `http://host/logo.png` sends the browser to the harness origin and the
//! request never reaches the relay.
//!
//! This crate is the pass that maps those URLs back inside the prefix. It is a
//! mapping pass, not a page rewriter: a URL is read, compared to the target
//! origin, and re-expressed; every other byte of the body is copied unchanged,
//! including the bytes of tags the pass does not understand. Nothing here
//! parses a document into a tree, and nothing here knows what the page means.
//!
//! ```ignore
//! let rw = Rewriter::new("http://127.0.0.1:8080", "/sw/");
//! let out = rw.rewrite_html(b"<img src=\"/a.png\">");
//! assert_eq!(out, b"<img src=\"/sw/http://127.0.0.1:8080/a.png\">");
//! ```
//!
//! What is mapped, and what is not:
//!
//! - HTML attributes `href`, `xlink:href`, `src`, `srcset`, `imagesrcset`,
//!   `action`, `poster`, `formaction`, `data`, and CSS `url()` inside a `style`
//!   attribute, a `<style>` block, or a CSS response body.
//! - A relative URL is left alone: it already resolves inside the prefix, so
//!   rewriting it would change nothing.
//! - Anything on another origin is left alone, so traffic that was going direct
//!   keeps going direct.
//! - A JavaScript string literal whose whole value is a URL, a JSON string
//!   value whose whole value is a URL, and a `<script>` body whose `type` says
//!   it is either. Nothing is evaluated: a URL assembled at run time stays as
//!   the page wrote it.
//! - A body that arrives in chunks: [`stream`] is the same passes, run with a
//!   bounded carry instead of a whole body in memory.

#![deny(clippy::all)]

pub mod abi;
pub mod stream;

mod css;
mod html;
mod js;
mod json;
mod scan;
mod url;

pub use url::{map, map_bytes};

/// Maps the URLs that point at `origin` into `prefix`, leaving every other byte
/// of the body alone.
pub struct Rewriter<'a> {
    origin: &'a str,
    prefix: &'a str,
}

impl<'a> Rewriter<'a> {
    pub fn new(origin: &'a str, prefix: &'a str) -> Self {
        Self { origin, prefix }
    }

    /// An HTML document: attribute values and CSS in `style` contexts.
    pub fn rewrite_html(&self, input: &[u8]) -> Vec<u8> {
        html::rewrite(input, self.origin, self.prefix)
    }

    /// A CSS document: `url()` values only.
    pub fn rewrite_css(&self, input: &[u8]) -> Vec<u8> {
        css::rewrite(input, self.origin, self.prefix)
    }

    /// A JavaScript document: string literals whose whole value is a URL.
    pub fn rewrite_js(&self, input: &[u8]) -> Vec<u8> {
        js::rewrite(input, self.origin, self.prefix)
    }

    /// A JSON document: string values whose whole value is a URL.
    pub fn rewrite_json(&self, input: &[u8]) -> Vec<u8> {
        json::rewrite(input, self.origin, self.prefix)
    }
}
