//! The JavaScript pass: string literals whose whole value is a URL.
//!
//! This is a lexical pass, not a parser. It walks the bytes once, copies every
//! byte it reads, and looks only at the contents of a quoted string or a
//! template literal. The token boundaries it needs are the lexical ones — a
//! comment, a regex literal, an identifier — and the only decision it makes is
//! whether a literal's whole value is a URL that points at the target origin.
//!
//! What it will and will not map:
//!
//! - A literal maps only when its whole value is a URL: `fetch("/api")` becomes
//!   `fetch("/sw/http://host/api")`. `"api"` is relative and already works.
//! - A literal with an escape in it is left alone. `"\/api"` is `/api` to the
//!   engine, and re-writing the escaped bytes would be guessing at the string's
//!   value rather than reading it.
//! - A template literal with `${…}` is left alone: its value is assembled at
//!   run time, and a pass that rewrote the fixed part would be claiming a URL it
//!   does not know.
//! - Nothing is executed, evaluated, or resolved. A URL built by `+` from
//!   pieces, by `String.replace`, or from user input stays as the page wrote it
//!   — the corpus records that as a gap, not this pass as a fix.
//!
//! Regex literals are found with the lexical heuristic every tokenizer uses:
//! after a value (`)`, `]`, `}`, an identifier, a number, a string) a `/`
//! divides; after an operator or a keyword it opens a regex. The heuristic is
//! stated because it is the one place a scanner can be wrong, and being wrong
//! there means copying a regex through — never rewriting one.

use crate::url;

/// Where the scanner is, and what it is holding.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Code,
    LineComment,
    BlockComment,
    /// Inside a string, holding its content in `carry`.
    String(u8),
    /// Inside a template literal, holding its content in `carry`.
    Template,
    /// A literal longer than `limit`: copied through, not mapped.
    StringSkip(u8),
    TemplateSkip,
    Regex {
        class: bool,
    },
}

pub struct Scanner {
    origin: String,
    prefix: String,
    /// The largest literal this scanner holds. Past it the literal is copied
    /// through and counted, so a streaming caller has a memory bound.
    limit: usize,
    out: Vec<u8>,
    /// Bytes a token boundary needs the next chunk to decide.
    hold: Vec<u8>,
    /// The content of the literal being read.
    carry: Vec<u8>,
    mode: Mode,
    escaped: bool,
    /// The literal contains an escape, so its value is not its bytes.
    escaped_value: bool,
    /// The template contains `${`, so its value is assembled at run time.
    interpolated: bool,
    /// A `/` at the next non-comment position opens a regex.
    regex: bool,
    /// Bytes copied through rather than read, for the caller to report.
    skipped: usize,
    /// The current passthrough is over the memory bound rather than an
    /// interpolation, and therefore belongs in `skipped`.
    counted: bool,
}

/// Maps the JavaScript string literals in `input`, in one pass.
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
            mode: Mode::Code,
            escaped: false,
            escaped_value: false,
            interpolated: false,
            regex: true,
            skipped: 0,
            counted: false,
        }
    }

    /// Feeds one chunk. Output is accumulated in `out`; a streaming caller
    /// drains it with [`Scanner::take`] rather than holding a whole body.
    pub fn push(&mut self, input: &[u8]) {
        if self.hold.is_empty() {
            self.scan(input);
        } else {
            let mut joined = std::mem::take(&mut self.hold);
            joined.extend_from_slice(input);
            self.scan(&joined);
        }
    }

    /// Ends the body: an unterminated literal is copied through as the page
    /// sent it.
    pub fn finish(&mut self) {
        if !self.hold.is_empty() {
            let held = std::mem::take(&mut self.hold);
            self.out.extend_from_slice(&held);
        }
        let carry = std::mem::take(&mut self.carry);
        self.out.extend_from_slice(&carry);
        self.mode = Mode::Code;
    }

    /// Takes what has been written so far, leaving the scanner empty.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn into_output(self) -> Vec<u8> {
        self.out
    }

    pub fn skipped(&self) -> usize {
        self.skipped
    }

    /// The bytes held for an unfinished literal, for a host's own bound check.
    pub fn carried(&self) -> usize {
        self.carry.len() + self.hold.len()
    }

    fn scan(&mut self, data: &[u8]) {
        let mut at = 0;
        while at < data.len() {
            match self.mode {
                Mode::Code => self.code(data, &mut at),
                Mode::LineComment => match data[at..].iter().position(|b| *b == b'\n') {
                    Some(k) => {
                        self.out.extend_from_slice(&data[at..at + k + 1]);
                        at += k + 1;
                        self.mode = Mode::Code;
                    }
                    None => {
                        self.out.extend_from_slice(&data[at..]);
                        at = data.len();
                    }
                },
                Mode::BlockComment => {
                    let rest = &data[at..];
                    match crate::scan::find(rest, b"*/") {
                        Some(k) => {
                            self.out.extend_from_slice(&rest[..k + 2]);
                            at += k + 2;
                            self.mode = Mode::Code;
                            self.regex = true;
                        }
                        None => {
                            // Hold a trailing `*`: the `/` that closes it may
                            // begin the next chunk.
                            if rest.len() > 1 && rest[rest.len() - 1] == b'*' {
                                self.out.extend_from_slice(&rest[..rest.len() - 1]);
                                self.hold.push(b'*');
                            } else {
                                self.out.extend_from_slice(rest);
                            }
                            at = data.len();
                        }
                    }
                }
                Mode::String(quote) => self.literal(data, &mut at, quote),
                Mode::Template => self.literal(data, &mut at, b'`'),
                Mode::StringSkip(_) | Mode::TemplateSkip => {
                    let quote = match self.mode {
                        Mode::StringSkip(q) => q,
                        _ => b'`',
                    };
                    let b = data[at];
                    if self.escaped {
                        self.escaped = false;
                    } else if b == b'\\' {
                        self.escaped = true;
                    } else if b == quote {
                        self.mode = Mode::Code;
                        self.regex = false;
                        self.counted = false;
                    }
                    self.out.push(b);
                    if self.counted {
                        self.skipped += 1;
                    }
                    at += 1;
                }
                Mode::Regex { class } => {
                    let b = data[at];
                    if self.escaped {
                        self.escaped = false;
                    } else if b == b'\\' {
                        self.escaped = true;
                    } else if b == b'[' && !class {
                        self.mode = Mode::Regex { class: true };
                    } else if b == b']' && class {
                        self.mode = Mode::Regex { class: false };
                    } else if b == b'/' && !class {
                        self.mode = Mode::Code;
                        self.regex = false;
                    }
                    self.out.push(b);
                    at += 1;
                }
            }
        }
    }

    /// Inside a string or a template literal.
    fn literal(&mut self, data: &[u8], at: &mut usize, quote: u8) {
        let b = data[*at];
        if self.escaped {
            self.escaped = false;
            self.carry.push(b);
            *at += 1;
            return;
        }
        if b == b'\\' {
            self.escaped = true;
            self.escaped_value = true;
            self.carry.push(b);
            *at += 1;
            return;
        }
        if b == quote {
            self.close(quote);
            *at += 1;
            return;
        }
        if quote == b'`' && b == b'$' && data.get(*at + 1) == Some(&b'{') {
            // The rest of an interpolated template is code, not a string value:
            // what was read is copied through and the remainder is scanned for
            // the closing backtick without being held.
            self.interpolated = true;
            self.carry.push(b);
            *at += 1;
            self.overflow(quote, false);
            return;
        }
        self.carry.push(b);
        *at += 1;
        if self.carry.len() > self.limit {
            self.overflow(quote, true);
        }
    }

    fn code(&mut self, data: &[u8], at: &mut usize) {
        let b = data[*at];
        if b == b'/' {
            let Some(next) = data.get(*at + 1) else {
                // The next chunk decides whether this is a comment, a regex or
                // a division.
                self.hold.push(b);
                *at = data.len();
                return;
            };
            if *next == b'/' || *next == b'*' {
                self.out.extend_from_slice(&data[*at..*at + 2]);
                *at += 2;
                self.mode = if *next == b'/' {
                    Mode::LineComment
                } else {
                    Mode::BlockComment
                };
                return;
            }
            self.out.push(b);
            *at += 1;
            if self.regex {
                self.mode = Mode::Regex { class: false };
            } else {
                self.regex = true;
            }
            return;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            self.out.push(b);
            self.carry.clear();
            self.escaped = false;
            self.escaped_value = false;
            self.interpolated = false;
            self.mode = if b == b'`' {
                Mode::Template
            } else {
                Mode::String(b)
            };
            *at += 1;
            return;
        }
        if is_ident(b) {
            let start = *at;
            while *at < data.len() && is_ident(data[*at]) {
                *at += 1;
            }
            let word = &data[start..*at];
            // A keyword split across chunks is decided when it completes:
            // holding one identifier keeps `return` from being read as an
            // identifier and the regex after it from being read as a division.
            if *at == data.len() && word.len() <= 16 {
                self.hold.extend_from_slice(word);
                return;
            }
            self.regex = keyword_before_value(word);
            self.out.extend_from_slice(word);
            return;
        }
        if b.is_ascii_digit() {
            let start = *at;
            while *at < data.len()
                && (data[*at].is_ascii_alphanumeric() || matches!(data[*at], b'.' | b'_'))
            {
                *at += 1;
            }
            self.out.extend_from_slice(&data[start..*at]);
            self.regex = false;
            return;
        }
        if b == b'+' || b == b'-' {
            // `x++` is a postfix operator, so a `/` after it divides; `++x`
            // keeps whatever the position before it allowed. The second byte
            // may be in the next chunk, so it decides whether to hold.
            match data.get(*at + 1) {
                None => {
                    self.hold.push(b);
                    *at = data.len();
                    return;
                }
                Some(&next) if next == b => {
                    self.out.extend_from_slice(&data[*at..*at + 2]);
                    *at += 2;
                    return;
                }
                Some(_) => {
                    self.out.push(b);
                    *at += 1;
                    self.regex = true;
                    return;
                }
            }
        }
        self.out.push(b);
        *at += 1;
        if is_space(b) {
            // Whitespace separates tokens; it does not end a value.
            return;
        }
        match b {
            b')' | b']' | b'}' => self.regex = false,
            _ => self.regex = true,
        }
    }

    fn close(&mut self, quote: u8) {
        let mapped = if self.escaped_value || self.interpolated || self.carry.is_empty() {
            None
        } else {
            url::map_value(&self.carry, &self.origin, &self.prefix)
        };
        match mapped {
            Some(mapped) => self.out.extend_from_slice(&mapped),
            None => self.out.extend_from_slice(&self.carry),
        }
        self.carry.clear();
        self.out.push(quote);
        self.escaped = false;
        self.escaped_value = false;
        self.interpolated = false;
        self.mode = Mode::Code;
        self.regex = false;
    }

    /// The literal is past the memory bound: what was read is copied through,
    /// and the rest of it is copied without being held.
    fn overflow(&mut self, quote: u8, counted: bool) {
        let carry = std::mem::take(&mut self.carry);
        if counted {
            self.skipped += carry.len();
        }
        self.counted = counted;
        self.out.extend_from_slice(&carry);
        self.mode = if quote == b'`' {
            Mode::TemplateSkip
        } else {
            Mode::StringSkip(quote)
        };
    }
}

/// The keywords after which an expression — and therefore a regex — may start.
fn keyword_before_value(word: &[u8]) -> bool {
    const BEFORE_VALUE: [&[u8]; 13] = [
        b"return",
        b"typeof",
        b"instanceof",
        b"in",
        b"of",
        b"new",
        b"delete",
        b"void",
        b"throw",
        b"case",
        b"do",
        b"else",
        b"yield",
    ];
    BEFORE_VALUE.iter().any(|k| word.eq_ignore_ascii_case(k))
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}
