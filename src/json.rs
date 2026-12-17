//! The JSON pass: string values whose whole value is a URL.
//!
//! JSON has exactly one string form, so this pass has none of JavaScript's
//! lexical ambiguity: every `"` outside an escape opens a string, and every
//! string is a value. What it maps is the same rule as the rest of the crate —
//! a string whose whole value is a URL pointing at the target origin.
//!
//! An escaped string is left alone: `"\\/api"` and `"\\u002fapi"` are `/api` to
//! the parser, and rewriting the escaped bytes would be guessing at the value
//! rather than reading it. A string is re-emitted with no escape added, because
//! the mapped form (`/sw/http://host/path`) has no byte JSON needs to escape.
//!
//! A response body of JSON is mapped as one document; a `<script type=
//! "application/json">` or an import map goes through the same pass from the
//! HTML side.

use crate::url;

pub struct Scanner {
    origin: String,
    prefix: String,
    /// The largest string this scanner holds; past it the string is copied
    /// through and counted.
    limit: usize,
    out: Vec<u8>,
    hold: Vec<u8>,
    carry: Vec<u8>,
    /// Inside a string, holding its content in `carry`.
    in_string: bool,
    escaped: bool,
    escaped_value: bool,
    skipped: usize,
}

/// Maps the JSON string values in `input`, in one pass.
pub fn rewrite(input: &[u8], origin: &str, prefix: &str) -> Vec<u8> {
    let mut scanner = Scanner::new(origin, prefix, usize::MAX);
    scanner.push(input);
    scanner.finish();
    scanner.into_output()
}

impl Scanner {
    pub fn new(origin: &str, prefix: &str, limit: usize) -> Self {
        Self {
            origin: origin.to_owned(),
            prefix: prefix.to_owned(),
            limit,
            out: Vec::new(),
            hold: Vec::new(),
            carry: Vec::new(),
            in_string: false,
            escaped: false,
            escaped_value: false,
            skipped: 0,
        }
    }

    pub fn push(&mut self, input: &[u8]) {
        if self.hold.is_empty() {
            self.scan(input);
        } else {
            let mut joined = std::mem::take(&mut self.hold);
            joined.extend_from_slice(input);
            self.scan(&joined);
        }
    }

    pub fn finish(&mut self) {
        if !self.hold.is_empty() {
            let held = std::mem::take(&mut self.hold);
            self.out.extend_from_slice(&held);
        }
        // An unterminated string is a malformed document; it is copied back out
        // as it arrived rather than repaired.
        let carry = std::mem::take(&mut self.carry);
        self.out.extend_from_slice(&carry);
        self.in_string = false;
    }

    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn into_output(self) -> Vec<u8> {
        self.out
    }

    pub fn skipped(&self) -> usize {
        self.skipped
    }

    /// The bytes held for an unfinished string, for a host's own bound check.
    pub fn carried(&self) -> usize {
        self.carry.len() + self.hold.len()
    }

    fn scan(&mut self, data: &[u8]) {
        let mut at = 0;
        while at < data.len() {
            let b = data[at];
            if !self.in_string {
                self.out.push(b);
                at += 1;
                if b == b'"' {
                    self.in_string = true;
                    self.carry.clear();
                    self.escaped = false;
                    self.escaped_value = false;
                }
                continue;
            }
            if self.escaped {
                self.escaped = false;
                self.carry.push(b);
                at += 1;
                continue;
            }
            if b == b'\\' {
                self.escaped = true;
                self.escaped_value = true;
                self.carry.push(b);
                at += 1;
                continue;
            }
            if b == b'"' {
                let mapped = if self.escaped_value || self.carry.is_empty() {
                    None
                } else {
                    url::map_value(&self.carry, &self.origin, &self.prefix)
                };
                match mapped {
                    Some(mapped) => self.out.extend_from_slice(&mapped),
                    None => self.out.extend_from_slice(&self.carry),
                }
                self.carry.clear();
                self.out.push(b);
                self.in_string = false;
                self.escaped_value = false;
                at += 1;
                continue;
            }
            self.carry.push(b);
            at += 1;
            if self.carry.len() > self.limit {
                let carry = std::mem::take(&mut self.carry);
                self.skipped += carry.len();
                self.out.extend_from_slice(&carry);
                // Past the bound the rest of this string is copied through: a
                // string is escaped only by a backslash, and the `"` that ends
                // it is the same one the document uses.
                self.skip(data, &mut at);
            }
        }
    }

    /// Copies the rest of an over-long string, stopping after its closing quote.
    fn skip(&mut self, data: &[u8], at: &mut usize) {
        while *at < data.len() {
            let b = data[*at];
            *at += 1;
            self.out.push(b);
            self.skipped += 1;
            if self.escaped {
                self.escaped = false;
                continue;
            }
            if b == b'\\' {
                self.escaped = true;
                continue;
            }
            if b == b'"' {
                self.in_string = false;
                self.escaped_value = false;
                return;
            }
        }
    }
}
