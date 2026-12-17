//! The streaming pass: the same grammar, run over a body that arrives in
//! chunks, with a bound on what is held.
//!
//! The buffered passes need the whole body: an attribute value, a `url()` or a
//! string literal can be split across any byte boundary, and the mapper only
//! decides once it has the whole value. That is why the worker used to hold
//! 2 MiB and stream anything larger unrewritten. This module replaces that
//! buffer with a window: a construct is held only until it completes, and a
//! construct larger than [`CARRY_MAX`] is copied through unchanged and counted.
//!
//! What the bound costs is stated rather than hidden: a single HTML tag, comment
//! or `url()` longer than [`CARRY_MAX`], or a single JS string literal longer
//! than it, is not mapped. Text, script bodies, stylesheets and whole documents
//! of any size stream through, because none of those is ever held whole.
//!
//! The forked passes are the same rules as the buffered ones — the streaming
//! HTML pass calls the buffered attribute pass on each complete tag, and the
//! CSS pass calls the buffered `url()` pass on each value — so a change to the
//! mapping cannot land in one and not the other. `tests/stream.rs` asserts the
//! two paths agree on chunked input.

use crate::css;
use crate::html::{self, ScriptType};
use crate::js::Scanner as JsScanner;
use crate::json::Scanner as JsonScanner;
use crate::scan::{find, find_end_tag, starts_ci};

/// The most a stream holds for one construct. A body of any size passes
/// through; only a construct bigger than this goes unrewritten.
pub const CARRY_MAX: usize = 64 * 1024;

/// Which grammar a stream reads.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Html,
    Css,
    Js,
    Json,
}

impl Kind {
    /// The number the `rwa_stream_*` boundary takes, so a host can name a
    /// grammar without depending on the crate's enum.
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Html),
            1 => Some(Self::Css),
            2 => Some(Self::Js),
            3 => Some(Self::Json),
            _ => None,
        }
    }
}

/// One streaming rewrite. Bytes go in, mapped bytes come out, and nothing about
/// the body's size is remembered.
pub struct Stream {
    engine: Engine,
}

enum Engine {
    Html(Html),
    Css(Css),
    Js(JsScanner),
    Json(JsonScanner),
}

impl Stream {
    pub fn new(kind: Kind, origin: &str, prefix: &str) -> Self {
        let engine = match kind {
            Kind::Html => Engine::Html(Html::new(origin, prefix)),
            Kind::Css => Engine::Css(Css::new(origin, prefix)),
            Kind::Js => Engine::Js(JsScanner::new(origin, prefix, CARRY_MAX)),
            Kind::Json => Engine::Json(JsonScanner::new(origin, prefix, CARRY_MAX)),
        };
        Self { engine }
    }

    /// Feeds one chunk and returns everything that can be written now.
    pub fn push(&mut self, input: &[u8]) -> Vec<u8> {
        match &mut self.engine {
            Engine::Html(scanner) => scanner.push(input),
            Engine::Css(scanner) => scanner.push(input),
            Engine::Js(scanner) => {
                scanner.push(input);
                scanner.take()
            }
            Engine::Json(scanner) => {
                scanner.push(input);
                scanner.take()
            }
        }
    }

    /// Ends the body and returns whatever the carry still held.
    pub fn end(&mut self) -> Vec<u8> {
        match &mut self.engine {
            Engine::Html(scanner) => scanner.end(),
            Engine::Css(scanner) => scanner.end(),
            Engine::Js(scanner) => {
                scanner.finish();
                scanner.take()
            }
            Engine::Json(scanner) => {
                scanner.finish();
                scanner.take()
            }
        }
    }

    /// The bytes this stream is holding for an unfinished construct. The bound
    /// is [`CARRY_MAX`]; a streaming host can assert it and a test measures it.
    pub fn held(&self) -> usize {
        match &self.engine {
            Engine::Html(scanner) => scanner.carry.len(),
            Engine::Css(scanner) => scanner.carry.len(),
            Engine::Js(scanner) => scanner.carried(),
            Engine::Json(scanner) => scanner.carried(),
        }
    }

    /// Bytes copied through rather than read, because a single construct was
    /// over [`CARRY_MAX`]. A host can report it; it is a gap, not a failure.
    pub fn skipped(&self) -> usize {
        match &self.engine {
            Engine::Html(scanner) => scanner.skipped(),
            Engine::Css(scanner) => scanner.skipped,
            Engine::Js(scanner) => scanner.skipped(),
            Engine::Json(scanner) => scanner.skipped(),
        }
    }
}

// --- HTML --------------------------------------------------------------------

/// A raw-text element's body: CSS, JavaScript, JSON, or text copied through.
enum Sub {
    None,
    Css(Css),
    Js(JsScanner),
    Json(JsonScanner),
}

impl Sub {
    fn push(&mut self, input: &[u8], out: &mut Vec<u8>) {
        match self {
            Sub::None => out.extend_from_slice(input),
            Sub::Css(scanner) => out.extend_from_slice(&scanner.push(input)),
            Sub::Js(scanner) => {
                scanner.push(input);
                out.extend_from_slice(&scanner.take());
            }
            Sub::Json(scanner) => {
                scanner.push(input);
                out.extend_from_slice(&scanner.take());
            }
        }
    }

    fn end(&mut self, out: &mut Vec<u8>) {
        match self {
            Sub::None => {}
            Sub::Css(scanner) => out.extend_from_slice(&scanner.end()),
            Sub::Js(scanner) => {
                scanner.finish();
                out.extend_from_slice(&scanner.take());
            }
            Sub::Json(scanner) => {
                scanner.finish();
                out.extend_from_slice(&scanner.take());
            }
        }
    }

    fn skipped(&self) -> usize {
        match self {
            Sub::None => 0,
            Sub::Css(scanner) => scanner.skipped,
            Sub::Js(scanner) => scanner.skipped(),
            Sub::Json(scanner) => scanner.skipped(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Text,
    Markup,
    Raw,
    /// A construct over the carry was copied through; this is where it ends.
    SkipTag,
    SkipComment,
}

struct Html {
    origin: String,
    prefix: String,
    state: State,
    carry: Vec<u8>,
    raw_name: Vec<u8>,
    sub: Sub,
    /// The quote the passthrough is inside, when `state` is `SkipTag`.
    skip_quote: Option<u8>,
    skipped: usize,
}

impl Html {
    fn new(origin: &str, prefix: &str) -> Self {
        Self {
            origin: origin.to_owned(),
            prefix: prefix.to_owned(),
            state: State::Text,
            carry: Vec::new(),
            raw_name: Vec::new(),
            sub: Sub::None,
            skip_quote: None,
            skipped: 0,
        }
    }

    fn skipped(&self) -> usize {
        self.skipped + self.sub.skipped()
    }

    fn push(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() + input.len() / 8 + 64);
        self.carry.extend_from_slice(input);
        self.drain(&mut out);
        out
    }

    /// Processes what the carry holds until a construct needs more bytes.
    fn drain(&mut self, out: &mut Vec<u8>) {
        loop {
            let more = match self.state {
                State::Text => self.text(out),
                State::Markup => self.markup(out),
                State::Raw => self.raw(out),
                State::SkipTag | State::SkipComment => {
                    self.skip(out);
                    false
                }
            };
            if !more || self.carry.is_empty() {
                break;
            }
        }
    }

    /// Copies one run of text, leaving the `<` that may open a construct.
    fn text(&mut self, out: &mut Vec<u8>) -> bool {
        match find(&self.carry, b"<") {
            None => {
                out.extend_from_slice(&self.carry);
                self.carry.clear();
                false
            }
            Some(0) => {
                self.state = State::Markup;
                true
            }
            Some(at) => {
                out.extend_from_slice(&self.carry[..at]);
                self.carry.drain(..at);
                true
            }
        }
    }

    /// One complete construct from the front of the carry, or `false` when the
    /// construct needs more bytes.
    fn markup(&mut self, out: &mut Vec<u8>) -> bool {
        debug_assert!(self.carry.first() == Some(&b'<'));
        match self.carry.get(1).copied() {
            None => false,
            Some(b'!') => {
                // `<!-->` and `<!--->` close immediately, the same as the
                // buffered pass reads them: a scanner waiting for `-->` would
                // drop every URL after one.
                if self.carry.starts_with(b"<!-->") || self.carry.starts_with(b"<!--->") {
                    let end = if self.carry.starts_with(b"<!--->") {
                        6
                    } else {
                        5
                    };
                    out.extend_from_slice(&self.carry[..end]);
                    self.carry.drain(..end);
                    true
                } else if self.carry.starts_with(b"<!--") {
                    match find(&self.carry[4..], b"-->") {
                        Some(at) => {
                            let end = at + 7;
                            out.extend_from_slice(&self.carry[..end]);
                            self.carry.drain(..end);
                            true
                        }
                        None => self.over_cap(State::SkipComment, out),
                    }
                } else {
                    self.through_gt(out)
                }
            }
            Some(b'/') | Some(b'?') => self.through_gt(out),
            Some(b) if b.is_ascii_alphabetic() => {
                let Some(end) = tag_end(&self.carry) else {
                    return self.over_cap(State::SkipTag, out);
                };
                let tag = self.carry[..end].to_vec();
                out.extend_from_slice(&html::rewrite(&tag, &self.origin, &self.prefix));
                let name = tag_name(&tag);
                if html::RAW_TEXT.contains(&name.as_slice()) {
                    self.raw_name = name;
                    self.sub = self.sub_for(&tag);
                    self.state = State::Raw;
                } else {
                    self.state = State::Text;
                }
                self.carry.drain(..end);
                true
            }
            Some(_) => {
                out.push(b'<');
                self.carry.drain(..1);
                self.state = State::Text;
                true
            }
        }
    }

    /// A declaration, an end tag or a processing instruction: everything through
    /// its `>`.
    fn through_gt(&mut self, out: &mut Vec<u8>) -> bool {
        match self.carry.iter().position(|b| *b == b'>') {
            Some(at) => {
                out.extend_from_slice(&self.carry[..at + 1]);
                self.carry.drain(..at + 1);
                self.state = State::Text;
                true
            }
            None => self.over_cap(State::SkipTag, out),
        }
    }

    /// A construct that has not ended within [`CARRY_MAX`]: it is copied
    /// through, and the scanner waits for its terminator without holding it.
    fn over_cap(&mut self, next: State, out: &mut Vec<u8>) -> bool {
        if self.carry.len() <= CARRY_MAX {
            return false;
        }
        self.skipped += self.carry.len();
        // The passthrough starts mid-construct, so the quote it is inside has
        // to survive the switch; otherwise the next value's quotes are read as
        // delimiters and the tag after this one is swallowed.
        if next == State::SkipTag {
            self.skip_quote = open_quote(&self.carry);
        }
        out.extend_from_slice(&self.carry);
        self.carry.clear();
        self.state = next;
        true
    }

    fn sub_for(&self, tag: &[u8]) -> Sub {
        if tag_name(tag) == b"style" {
            return Sub::Css(Css::new(&self.origin, &self.prefix));
        }
        match html::script_type(tag) {
            Some(ScriptType::Json) => {
                Sub::Json(JsonScanner::new(&self.origin, &self.prefix, CARRY_MAX))
            }
            Some(ScriptType::Opaque) | None => Sub::None,
            _ => Sub::Js(JsScanner::new(&self.origin, &self.prefix, CARRY_MAX)),
        }
    }

    /// Inside a raw-text element. Everything up to the element's end tag is the
    /// sub-pass's, and the end tag itself is copied through.
    fn raw(&mut self, out: &mut Vec<u8>) -> bool {
        let keep = self.raw_name.len() + 4;
        match find_end_tag(&self.carry, &self.raw_name) {
            Some(at) => {
                let body = self.carry[..at].to_vec();
                self.sub.push(&body, out);
                self.sub.end(out);
                self.sub = Sub::None;
                match self.carry[at..].iter().position(|b| *b == b'>') {
                    Some(k) => {
                        let end = at + k + 1;
                        out.extend_from_slice(&self.carry[at..end]);
                        self.carry.drain(..end);
                        self.state = State::Text;
                        true
                    }
                    None => {
                        // The end tag's `>` has not arrived; keep the rest of
                        // the tag for the next chunk and leave the body done.
                        self.carry.drain(..at);
                        false
                    }
                }
            }
            None => {
                if self.carry.len() <= keep {
                    return false;
                }
                let upto = self.carry.len() - keep;
                let body = self.carry[..upto].to_vec();
                self.sub.push(&body, out);
                self.carry.drain(..upto);
                true
            }
        }
    }

    /// Copies a passthrough construct until its terminator, holding nothing but
    /// the quote it is inside.
    fn skip(&mut self, out: &mut Vec<u8>) {
        if self.state == State::SkipComment {
            match find(&self.carry, b"-->") {
                Some(at) => {
                    out.extend_from_slice(&self.carry[..at + 3]);
                    self.carry.drain(..at + 3);
                    self.state = State::Text;
                }
                None => {
                    // Keep the last two bytes: `-->` may straddle the boundary.
                    if self.carry.len() > 2 {
                        let upto = self.carry.len() - 2;
                        out.extend_from_slice(&self.carry[..upto]);
                        self.carry.drain(..upto);
                    }
                }
            }
            return;
        }
        let mut at = 0;
        while at < self.carry.len() {
            let b = self.carry[at];
            at += 1;
            if let Some(q) = self.skip_quote {
                if b == q {
                    self.skip_quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                self.skip_quote = Some(b);
            } else if b == b'>' {
                self.state = State::Text;
                break;
            }
        }
        out.extend_from_slice(&self.carry[..at]);
        self.skipped += at;
        self.carry.drain(..at);
    }

    fn end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        self.drain(&mut out);
        match self.state {
            State::Markup => {
                out.extend_from_slice(&self.carry);
                self.carry.clear();
            }
            State::Raw => {
                // An element left open at the end of the body: the rest of the
                // document is its text, as the tokenizer would have it.
                let body = std::mem::take(&mut self.carry);
                self.sub.push(&body, &mut out);
                self.sub.end(&mut out);
                self.sub = Sub::None;
            }
            State::SkipTag | State::SkipComment => {
                out.extend_from_slice(&self.carry);
                self.carry.clear();
            }
            State::Text => {}
        }
        self.state = State::Text;
        out
    }
}

/// The offset just past the `>` of a tag, ignoring `>` inside a quoted value.
fn tag_end(tag: &[u8]) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut at = 0;
    while at < tag.len() {
        let b = tag[at];
        at += 1;
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(at);
                }
            }
        }
    }
    None
}

fn tag_name(tag: &[u8]) -> Vec<u8> {
    let mut at = 1;
    while at < tag.len()
        && (tag[at].is_ascii_alphanumeric() || matches!(tag[at], b'-' | b':' | b'_'))
    {
        at += 1;
    }
    tag[1..at].to_ascii_lowercase()
}

/// The quote a partial tag is still inside, from its first byte. HTML attribute
/// values do not escape their quote, so an odd count is an open one.
fn open_quote(tag: &[u8]) -> Option<u8> {
    let mut quote: Option<u8> = None;
    for b in tag {
        match quote {
            Some(q) if *b == q => quote = None,
            Some(_) => {}
            None if *b == b'"' || *b == b'\'' => quote = Some(*b),
            None => {}
        }
    }
    quote
}

// --- CSS ---------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum CssState {
    Code,
    Comment,
    String(u8),
    /// A `url(…)` being held so it can be mapped whole.
    Url,
}

struct Css {
    origin: String,
    prefix: String,
    state: CssState,
    carry: Vec<u8>,
    /// The last byte written, so `url(` is not read as the tail of an identifier
    /// split across chunks.
    prev_ident: bool,
    /// An escape in a string that straddles a chunk boundary.
    escaped: bool,
    skipped: usize,
}

impl Css {
    fn new(origin: &str, prefix: &str) -> Self {
        Self {
            origin: origin.to_owned(),
            prefix: prefix.to_owned(),
            state: CssState::Code,
            carry: Vec::new(),
            prev_ident: false,
            escaped: false,
            skipped: 0,
        }
    }

    fn push(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() + 64);
        self.carry.extend_from_slice(input);
        loop {
            let more = match self.state {
                CssState::Code => self.code(&mut out),
                CssState::Comment => self.comment(&mut out),
                CssState::String(quote) => self.string(quote, &mut out),
                CssState::Url => self.url(&mut out),
            };
            if !more || self.carry.is_empty() {
                break;
            }
        }
        out
    }

    fn code(&mut self, out: &mut Vec<u8>) -> bool {
        let Some(at) = construct_start(&self.carry, self.prev_ident) else {
            self.emit_all(out);
            return false;
        };
        if at > 0 {
            self.emit_prefix(at, out);
            return true;
        }
        if self.carry.len() < 2 {
            return false;
        }
        if self.carry.len() < 4 && b"url(".starts_with(&self.carry) {
            // A partial `url(`: the `(` may be in the next chunk.
            return false;
        }
        match self.carry[..2] {
            [b'/', b'*'] => {
                out.extend_from_slice(b"/*");
                self.carry.drain(..2);
                self.prev_ident = false;
                self.state = CssState::Comment;
            }
            [q, _] if q == b'"' || q == b'\'' => {
                out.push(q);
                self.carry.drain(..1);
                self.prev_ident = false;
                self.escaped = false;
                self.state = CssState::String(q);
            }
            _ if starts_ci(&self.carry, b"url(") => self.state = CssState::Url,
            // A lone `/` that is not a comment start: ordinary bytes.
            _ => self.emit_prefix(1, out),
        }
        true
    }

    fn comment(&mut self, out: &mut Vec<u8>) -> bool {
        match find(&self.carry, b"*/") {
            Some(at) => {
                out.extend_from_slice(&self.carry[..at + 2]);
                self.carry.drain(..at + 2);
                self.prev_ident = false;
                self.state = CssState::Code;
                true
            }
            None => {
                // Keep a trailing `*`: the `/` that closes the comment may begin
                // the next chunk.
                let keep = usize::from(self.carry.last() == Some(&b'*'));
                if self.carry.len() > keep {
                    let upto = self.carry.len() - keep;
                    out.extend_from_slice(&self.carry[..upto]);
                    self.carry.drain(..upto);
                }
                false
            }
        }
    }

    /// A CSS string is never mapped, so it is copied through as it is scanned;
    /// only the state and an escape carry across chunks.
    fn string(&mut self, quote: u8, out: &mut Vec<u8>) -> bool {
        let mut at = 0;
        let mut closed = false;
        while at < self.carry.len() {
            let b = self.carry[at];
            at += 1;
            if self.escaped {
                self.escaped = false;
            } else if b == b'\\' {
                self.escaped = true;
            } else if b == quote {
                closed = true;
                break;
            }
        }
        out.extend_from_slice(&self.carry[..at]);
        self.carry.drain(..at);
        if closed {
            self.prev_ident = false;
            self.state = CssState::Code;
        }
        closed
    }

    fn url(&mut self, out: &mut Vec<u8>) -> bool {
        match url_end(&self.carry) {
            Some(end) => {
                out.extend_from_slice(&css::rewrite(
                    &self.carry[..end],
                    &self.origin,
                    &self.prefix,
                ));
                self.carry.drain(..end);
                self.prev_ident = false;
                self.state = CssState::Code;
                true
            }
            None => {
                if self.carry.len() > CARRY_MAX {
                    // An unclosed `url(` past the bound is copied through; the
                    // CSS after it is scanned as ordinary bytes.
                    self.skipped += self.carry.len();
                    out.extend_from_slice(&self.carry);
                    self.carry.clear();
                    self.state = CssState::Code;
                    self.prev_ident = false;
                    return true;
                }
                false
            }
        }
    }

    fn emit_all(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.carry);
        self.prev_ident = self.carry.last().is_some_and(|b| is_ident(*b));
        self.carry.clear();
    }

    fn emit_prefix(&mut self, at: usize, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.carry[..at]);
        self.prev_ident = is_ident(self.carry[at - 1]);
        self.carry.drain(..at);
    }

    fn end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.carry);
        self.carry.clear();
        out
    }
}

/// The start of the next CSS construct — a comment, a string or `url(` — or
/// `None` when the carry holds only ordinary bytes. A start in the last few
/// bytes is returned so the caller can wait for the next chunk.
fn construct_start(carry: &[u8], prev_ident: bool) -> Option<usize> {
    let mut ident = prev_ident;
    let mut at = 0;
    while at < carry.len() {
        let b = carry[at];
        if b == b'/' {
            match carry.get(at + 1) {
                None => return Some(at),
                Some(b'*') => return Some(at),
                Some(_) => {}
            }
        } else if b == b'"' || b == b'\'' {
            return Some(at);
        } else if (b == b'u' || b == b'U') && !ident {
            let rest = &carry[at..];
            if b"url(".starts_with(rest) || starts_ci(rest, b"url(") {
                return Some(at);
            }
        }
        ident = is_ident(b);
        at += 1;
    }
    None
}

/// The offset just past the `)` that closes a `url(` starting at zero.
fn url_end(carry: &[u8]) -> Option<usize> {
    let mut at = 4;
    while at < carry.len() && crate::scan::is_ws(carry[at]) {
        at += 1;
    }
    if at < carry.len() && (carry[at] == b'"' || carry[at] == b'\'') {
        let quote = carry[at];
        at += 1;
        while at < carry.len() && carry[at] != quote {
            at += 1;
        }
        if at >= carry.len() {
            return None;
        }
        at += 1;
    } else {
        while at < carry.len() && carry[at] != b')' {
            at += 1;
        }
        if at >= carry.len() {
            return None;
        }
    }
    while at < carry.len() && crate::scan::is_ws(carry[at]) {
        at += 1;
    }
    if at >= carry.len() {
        return None;
    }
    if carry[at] == b')' {
        Some(at + 1)
    } else {
        // Something else inside `url(`: the buffered pass declines to map it,
        // so the span is copied through and scanning resumes after it.
        Some(at.max(4))
    }
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}
