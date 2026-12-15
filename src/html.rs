//! The HTML pass.
//!
//! A scanner, not a parser: it walks the bytes once, copies everything it reads,
//! and only at an attribute value whose name it recognizes does it look at the
//! text instead of copying it. Comments, doctypes, end tags, bogus markup and
//! attribute order all fall through as bytes.

use crate::css;
use crate::scan::{find, find_end_tag, is_ws};
use crate::url;

/// Attributes whose value is a URL the browser will fetch.
const URL_ATTRS: [&[u8]; 7] = [
    b"href",
    b"xlink:href",
    b"src",
    b"action",
    b"poster",
    b"formaction",
    b"data",
];

/// Attributes whose value is a srcset: a list of URLs, each with a descriptor.
const SRC_SET_ATTRS: [&[u8]; 2] = [b"srcset", b"imagesrcset"];

/// Elements whose content is not markup. Only `style` is rewritten inside.
const RAW_TEXT: [&[u8]; 4] = [b"script", b"style", b"textarea", b"title"];

pub fn rewrite(input: &[u8], origin: &str, prefix: &str) -> Vec<u8> {
    let mut scanner = Scanner {
        input,
        pos: 0,
        out: Vec::with_capacity(input.len() + input.len() / 8 + 64),
        origin,
        prefix,
    };
    scanner.run();
    scanner.out
}

struct Scanner<'a> {
    input: &'a [u8],
    pos: usize,
    out: Vec<u8>,
    origin: &'a str,
    prefix: &'a str,
}

impl Scanner<'_> {
    fn run(&mut self) {
        while self.pos < self.input.len() {
            if self.input[self.pos] == b'<' {
                self.markup();
            } else {
                self.text();
            }
        }
    }

    fn text(&mut self) {
        let start = self.pos;
        while self.pos < self.input.len() && self.input[self.pos] != b'<' {
            self.pos += 1;
        }
        self.out.extend_from_slice(&self.input[start..self.pos]);
    }

    fn markup(&mut self) {
        if self.at(b"<!--") {
            self.through(b"-->");
        } else if self.at(b"</") || self.at(b"<!") || self.input.get(self.pos + 1) == Some(&b'?') {
            self.copy_tag_end();
        } else if self
            .input
            .get(self.pos + 1)
            .is_some_and(|b| b.is_ascii_alphabetic())
        {
            self.tag();
        } else {
            self.out.push(b'<');
            self.pos += 1;
        }
    }

    fn at(&self, needle: &[u8]) -> bool {
        self.input[self.pos..].starts_with(needle)
    }

    fn through(&mut self, needle: &[u8]) {
        let end = find(&self.input[self.pos..], needle)
            .map(|i| self.pos + i + needle.len())
            .unwrap_or(self.input.len());
        self.out.extend_from_slice(&self.input[self.pos..end]);
        self.pos = end;
    }

    fn copy_tag_end(&mut self) {
        let end = self.input[self.pos..]
            .iter()
            .position(|b| *b == b'>')
            .map(|i| self.pos + i + 1)
            .unwrap_or(self.input.len());
        self.out.extend_from_slice(&self.input[self.pos..end]);
        self.pos = end;
    }

    fn tag(&mut self) {
        self.out.push(b'<');
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.input.len() && is_name(self.input[self.pos]) {
            self.pos += 1;
        }
        let name = self.input[start..self.pos].to_ascii_lowercase();
        self.out.extend_from_slice(&self.input[start..self.pos]);
        self.attributes();
        if RAW_TEXT.contains(&name.as_slice()) {
            self.raw(&name);
        }
    }

    fn attributes(&mut self) {
        while let Some(&b) = self.input.get(self.pos) {
            if b == b'>' {
                self.out.push(b);
                self.pos += 1;
                return;
            }
            if is_ws(b) || b == b'/' {
                self.out.push(b);
                self.pos += 1;
                continue;
            }
            self.attribute();
        }
    }

    fn attribute(&mut self) {
        let start = self.pos;
        while self.pos < self.input.len() {
            let b = self.input[self.pos];
            if is_ws(b) || matches!(b, b'=' | b'>' | b'/') {
                break;
            }
            self.pos += 1;
        }
        let name = self.input[start..self.pos].to_ascii_lowercase();
        self.out.extend_from_slice(&self.input[start..self.pos]);
        self.space();
        if self.input.get(self.pos) != Some(&b'=') {
            return;
        }
        self.out.push(b'=');
        self.pos += 1;
        self.space();
        self.value(&name);
    }

    fn space(&mut self) {
        while self.input.get(self.pos).is_some_and(|b| is_ws(*b)) {
            self.out.push(self.input[self.pos]);
            self.pos += 1;
        }
    }

    fn value(&mut self, name: &[u8]) {
        let quote = self.input.get(self.pos).copied().filter(|b| is_quote(*b));
        if let Some(q) = quote {
            self.out.push(q);
            self.pos += 1;
        }
        let start = self.pos;
        match quote {
            Some(q) => {
                while self.pos < self.input.len() && self.input[self.pos] != q {
                    self.pos += 1;
                }
            }
            None => {
                while self.pos < self.input.len()
                    && !is_ws(self.input[self.pos])
                    && self.input[self.pos] != b'>'
                {
                    self.pos += 1;
                }
            }
        }
        let value = &self.input[start..self.pos];
        self.emit(name, value);
        if quote.is_some() && self.pos < self.input.len() {
            self.out.push(self.input[self.pos]);
            self.pos += 1;
        }
    }

    fn emit(&mut self, name: &[u8], value: &[u8]) {
        if value.is_empty() {
            return;
        }
        if is(name, b"style") {
            let out = css::rewrite(value, self.origin, self.prefix);
            self.out.extend_from_slice(&out);
            return;
        }
        let out = if SRC_SET_ATTRS.contains(&name) {
            Some(srcset(value, self.origin, self.prefix))
        } else if URL_ATTRS.contains(&name) {
            url::map_bytes(value, self.origin, self.prefix)
        } else {
            None
        };
        self.out.extend_from_slice(out.as_deref().unwrap_or(value));
    }

    fn raw(&mut self, name: &[u8]) {
        let end = find_end_tag(&self.input[self.pos..], name)
            .map(|i| self.pos + i)
            .unwrap_or(self.input.len());
        if is(name, b"style") {
            let out = css::rewrite(&self.input[self.pos..end], self.origin, self.prefix);
            self.out.extend_from_slice(&out);
        } else {
            self.out.extend_from_slice(&self.input[self.pos..end]);
        }
        self.pos = end;
    }
}

/// Each candidate is a URL followed by an optional descriptor; the leading
/// whitespace and the descriptor are the page's, so they are copied through.
fn srcset(value: &[u8], origin: &str, prefix: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len() + 64);
    for (i, candidate) in value.split(|b| *b == b',').enumerate() {
        if i > 0 {
            out.push(b',');
        }
        let lead = candidate.iter().take_while(|b| is_ws(**b)).count();
        out.extend_from_slice(&candidate[..lead]);
        let tail_start = candidate[lead..]
            .iter()
            .position(|b| is_ws(*b))
            .map(|at| lead + at)
            .unwrap_or(candidate.len());
        let candidate_url = &candidate[lead..tail_start];
        match url::map_bytes(candidate_url, origin, prefix) {
            Some(mapped) => out.extend_from_slice(&mapped),
            None => out.extend_from_slice(candidate_url),
        }
        out.extend_from_slice(&candidate[tail_start..]);
    }
    out
}

fn is(name: &[u8], word: &[u8]) -> bool {
    name == word
}

fn is_quote(b: u8) -> bool {
    b == b'"' || b == b'\''
}

fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_')
}
