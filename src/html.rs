//! The HTML pass.
//!
//! A scanner, not a parser: it walks the bytes once, copies everything it reads,
//! and only at an attribute value whose name it recognizes does it look at the
//! text instead of copying it. Comments, doctypes, end tags, bogus markup and
//! attribute order all fall through as bytes.

use crate::css;
use crate::js;
use crate::json;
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

/// Elements whose content is not markup. `style` is CSS, `script` is
/// JavaScript or JSON depending on its `type`, and the rest is text.
pub(crate) const RAW_TEXT: [&[u8]; 4] = [b"script", b"style", b"textarea", b"title"];

/// What a `<script>` body is. A browser runs the first, hands the second to
/// whoever reads it as data, and does nothing with the third.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ScriptType {
    Js,
    Json,
    Opaque,
}

impl ScriptType {
    /// The element's `type`, read the way the HTML spec splits it: absent or a
    /// JavaScript MIME type is JavaScript, `module` is a module, a data type is
    /// data, and anything else is not executed.
    pub(crate) fn of(value: &[u8]) -> Self {
        let value = value.trim_ascii();
        if value.is_empty() {
            return Self::Js;
        }
        let lower = value.to_ascii_lowercase();
        match lower.as_slice() {
            b"module"
            | b"text/javascript"
            | b"application/javascript"
            | b"application/x-javascript"
            | b"text/ecmascript"
            | b"application/ecmascript"
            | b"text/jscript"
            | b"text/livescript" => Self::Js,
            b"application/json" | b"application/ld+json" | b"importmap" | b"speculationrules" => {
                Self::Json
            }
            _ => Self::Opaque,
        }
    }
}

/// What a complete `<script …>` tag span says its body is. `None` when the span
/// is not a script tag at all.
pub(crate) fn script_type(tag: &[u8]) -> Option<ScriptType> {
    if !tag.starts_with(b"<") {
        return None;
    }
    let mut at = 1;
    let start = at;
    while at < tag.len() && is_name(tag[at]) {
        at += 1;
    }
    if !tag[start..at].eq_ignore_ascii_case(b"script") {
        return None;
    }
    let mut kind = None;
    while let Some((name, value, next)) = attribute_at(tag, at) {
        at = next;
        if name.eq_ignore_ascii_case(b"type") {
            kind = Some(ScriptType::of(value));
        }
        if at >= tag.len() {
            break;
        }
    }
    Some(kind.unwrap_or(ScriptType::Js))
}

pub fn rewrite(input: &[u8], origin: &str, prefix: &str) -> Vec<u8> {
    let mut scanner = Scanner {
        input,
        pos: 0,
        out: Vec::with_capacity(input.len() + input.len() / 8 + 64),
        origin,
        prefix,
        refresh: false,
        script: false,
        script_type: ScriptType::Js,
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
    /// The tag being scanned is a `meta` that declares a refresh, so its
    /// `content` is a navigation rather than text.
    refresh: bool,
    /// The tag being scanned is a `script`, and the `type` its body declares.
    script: bool,
    script_type: ScriptType,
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
        // `<!-->` and `<!--->` are complete (empty) comments to a browser: a
        // parser that waits for `-->` swallows the rest of the document and maps
        // nothing after it.
        if self.at(b"<!-->") {
            self.copy(5);
        } else if self.at(b"<!--->") {
            self.copy(6);
        } else if self.at(b"<!--") {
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

    fn copy(&mut self, len: usize) {
        let end = (self.pos + len).min(self.input.len());
        self.out.extend_from_slice(&self.input[self.pos..end]);
        self.pos = end;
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
        self.refresh = is(&name, b"meta") && declares_refresh(self.input, self.pos);
        self.script = is(&name, b"script");
        self.script_type = ScriptType::Js;
        self.attributes();
        self.refresh = false;
        if RAW_TEXT.contains(&name.as_slice()) {
            self.raw(&name);
        }
        self.script = false;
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
        if self.script && is(name, b"type") {
            self.script_type = ScriptType::of(value);
        }
        if is(name, b"content") && self.refresh {
            if let Some(out) = refresh(value, self.origin, self.prefix) {
                self.out.extend_from_slice(&out);
                return;
            }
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
        let body = &self.input[self.pos..end];
        match name {
            b"style" => {
                let out = css::rewrite(body, self.origin, self.prefix);
                self.out.extend_from_slice(&out);
            }
            b"script" => match self.script_type {
                ScriptType::Js => {
                    let out = js::rewrite(body, self.origin, self.prefix);
                    self.out.extend_from_slice(&out);
                }
                ScriptType::Json => {
                    let out = json::rewrite(body, self.origin, self.prefix);
                    self.out.extend_from_slice(&out);
                }
                ScriptType::Opaque => self.out.extend_from_slice(body),
            },
            _ => self.out.extend_from_slice(body),
        }
        self.pos = end;
    }
}

/// One attribute of a tag whose name ends at `at`: its lower-cased name, its
/// value, and where the next attribute starts. `None` at the end of the tag.
fn attribute_at(tag: &[u8], mut at: usize) -> Option<(&[u8], &[u8], usize)> {
    while let Some(&b) = tag.get(at) {
        if b == b'>' {
            return None;
        }
        if is_ws(b) || b == b'/' {
            at += 1;
            continue;
        }
        let start = at;
        while at < tag.len() && !is_ws(tag[at]) && !matches!(tag[at], b'=' | b'>' | b'/') {
            at += 1;
        }
        let name = &tag[start..at];
        while at < tag.len() && is_ws(tag[at]) {
            at += 1;
        }
        if tag.get(at) != Some(&b'=') {
            return Some((name, &[], at));
        }
        at += 1;
        while at < tag.len() && is_ws(tag[at]) {
            at += 1;
        }
        let quote = tag.get(at).copied().filter(|b| is_quote(*b));
        if quote.is_some() {
            at += 1;
        }
        let start = at;
        match quote {
            Some(q) => {
                while at < tag.len() && tag[at] != q {
                    at += 1;
                }
            }
            None => {
                while at < tag.len() && !is_ws(tag[at]) && tag[at] != b'>' {
                    at += 1;
                }
            }
        }
        let value = &tag[start..at];
        if quote.is_some() && at < tag.len() {
            at += 1;
        }
        return Some((name, value, at));
    }
    None
}

/// Whether a `meta` element whose attributes start at `at` declares
/// `http-equiv="refresh"`. Read before the attributes are emitted, because
/// `http-equiv` comes after `content` as often as before it.
fn declares_refresh(input: &[u8], mut at: usize) -> bool {
    while let Some((name, value, next)) = attribute_at(input, at) {
        at = next;
        if name.eq_ignore_ascii_case(b"http-equiv")
            && value.trim_ascii().eq_ignore_ascii_case(b"refresh")
        {
            return true;
        }
    }
    false
}

/// The `url=` value of a refresh `content`, mapped the way the worker maps a
/// `Refresh:` header: the delay and the spacing belong to the origin and are
/// copied through, and only the URL is re-expressed. `None` for a `content`
/// this cannot read — no `url=`, trailing junk, whitespace inside the value —
/// which leaves the attribute alone.
fn refresh(value: &[u8], origin: &str, prefix: &str) -> Option<Vec<u8>> {
    let mut at = value.iter().take_while(|b| is_ws(**b)).count();
    let delay = at;
    while at < value.len() && !matches!(value[at], b';' | b',') {
        at += 1;
    }
    if at == delay {
        return None;
    }
    while at < value.len() && is_ws(value[at]) {
        at += 1;
    }
    if value.get(at) != Some(&b';') {
        return None;
    }
    at += 1;
    while at < value.len() && is_ws(value[at]) {
        at += 1;
    }
    let word = at;
    while at < value.len() && value[at].is_ascii_alphabetic() {
        at += 1;
    }
    if !value[word..at].eq_ignore_ascii_case(b"url") {
        return None;
    }
    while at < value.len() && is_ws(value[at]) {
        at += 1;
    }
    if value.get(at) != Some(&b'=') {
        return None;
    }
    at += 1;
    while at < value.len() && is_ws(value[at]) {
        at += 1;
    }
    let start = at;
    let mut end = value.len();
    while end > start && is_ws(value[end - 1]) {
        end -= 1;
    }
    let (quote, token) = match &value[start..end] {
        [q, inner @ .., last] if is_quote(*q) && q == last => (Some(*q), inner),
        token => (None, token),
    };
    if token.is_empty() || token.iter().any(|b| is_ws(*b)) {
        return None;
    }
    let mapped = url::map_bytes(token, origin, prefix)?;
    let mut out = Vec::with_capacity(value.len() + mapped.len());
    out.extend_from_slice(&value[..start]);
    out.extend(quote);
    out.extend_from_slice(&mapped);
    out.extend(quote);
    out.extend_from_slice(&value[end..]);
    Some(out)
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
