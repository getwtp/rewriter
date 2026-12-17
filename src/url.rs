//! Which URLs belong to the target, and what they look like inside the prefix.
//!
//! The form is the one the worker decodes: `<prefix><origin><path>`. Mapping and
//! decoding have to agree exactly, or a page asks for a URL the worker cannot
//! read back.
//!
//! A value is read as bytes, never as text. The scheme, the authority and the
//! delimiters this comparison looks at are ASCII, so a page that is not UTF-8 —
//! the `é` in a windows-1252 path — maps like any other, and every byte after
//! the insertion point is the origin's and comes back untouched.

use crate::scan::{find, is_ws};

/// Maps `value` into the prefix when it points at `origin`.
///
/// Returns `None` for a relative URL, a URL on another origin, a fragment, or
/// anything that is not a network URL (`mailto:`, `data:`, `javascript:`).
pub fn map(value: &str, origin: &str, prefix: &str) -> Option<String> {
    String::from_utf8(map_bytes(value.as_bytes(), origin, prefix)?).ok()
}

/// [`map`], for a value that need not be valid UTF-8.
pub fn map_bytes(value: &[u8], origin: &str, prefix: &str) -> Option<Vec<u8>> {
    let value = trim(value);
    if value.is_empty() {
        return None;
    }
    let (scheme, authority, _) = split_url(origin.as_bytes())?;

    if let Some(rest) = value.strip_prefix(b"//") {
        let (host, tail) = split_authority(rest);
        if !same_authority(host, authority, scheme) {
            return None;
        }
        return Some(inside(prefix, origin, tail));
    }
    if value.starts_with(b"/") {
        return Some(inside(prefix, origin, value));
    }

    let (value_scheme, value_authority, tail) = split_url(value)?;
    if !value_scheme.eq_ignore_ascii_case(scheme)
        || !same_authority(value_authority, authority, scheme)
    {
        return None;
    }
    Some(inside(prefix, origin, tail))
}

/// [`map_bytes`], for a value that is exactly a URL: surrounding whitespace
/// makes the value longer than the URL it holds, so a string literal holding it
/// is not a URL and mapping it would change what the program reads.
pub fn map_value(value: &[u8], origin: &str, prefix: &str) -> Option<Vec<u8>> {
    if trim(value).len() != value.len() {
        return None;
    }
    // A bare `/` is a separator far more often than it is a URL: a program that
    // joins paths holds it as a string, and `a + "/" + b` would be corrupted by
    // a prefix. An attribute's `href="/"` is still the root and is mapped by
    // the markup pass; this stricter rule is for literals in code and data.
    if value == b"/" {
        return None;
    }
    map_bytes(value, origin, prefix)
}

/// Whether `origin` is a URL this pass can compare values against: an absolute
/// `scheme://authority` with a scheme a browser would write.
pub fn is_absolute_url(origin: &str) -> bool {
    split_url(origin.as_bytes()).is_some_and(|(_, authority, _)| !authority.is_empty())
}

/// `<prefix><origin><path>`, with a `%` in the path escaped once more because
/// the worker decodes the prefix slice before it parses the URL.
fn inside(prefix: &str, origin: &str, tail: &[u8]) -> Vec<u8> {
    let cut = tail
        .iter()
        .position(|b| matches!(b, b'?' | b'#'))
        .unwrap_or(tail.len());
    let (path, rest) = tail.split_at(cut);
    let mut out = Vec::with_capacity(prefix.len() + origin.len() + tail.len() + 1);
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(origin.as_bytes());
    if !path.is_empty() && !path.starts_with(b"/") {
        out.push(b'/');
    }
    for b in path {
        if *b == b'%' {
            out.extend_from_slice(b"%25");
        } else {
            out.push(*b);
        }
    }
    out.extend_from_slice(rest);
    out
}

/// The value without the whitespace a URL drops at its edges.
fn trim(value: &[u8]) -> &[u8] {
    let start = value.iter().take_while(|b| is_ws(**b)).count();
    let end = value.len()
        - value[start..]
            .iter()
            .rev()
            .take_while(|b| is_ws(**b))
            .count();
    &value[start..end]
}

/// Two authorities name the same origin when they agree case-insensitively, and
/// when a port that is the scheme's default is written on one side only:
/// `http://example.com:80` and `http://example.com` are one origin to the
/// browser, so they are one origin here.
fn same_authority(a: &[u8], b: &[u8], scheme: &[u8]) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    let Some(port) = default_port(scheme) else {
        return false;
    };
    without_default_port(a, port).eq_ignore_ascii_case(without_default_port(b, port))
}

/// The port a scheme leaves implicit, and which a browser therefore drops.
fn default_port(scheme: &[u8]) -> Option<&'static [u8]> {
    if scheme.eq_ignore_ascii_case(b"http") {
        Some(b"80")
    } else if scheme.eq_ignore_ascii_case(b"https") {
        Some(b"443")
    } else {
        None
    }
}

/// `authority` as the browser would write it: without a trailing default port.
fn without_default_port<'a>(authority: &'a [u8], port: &[u8]) -> &'a [u8] {
    match authority.len().checked_sub(port.len() + 1) {
        Some(at)
            if at > 0
                && authority[at] == b':'
                && authority[at + 1..].eq_ignore_ascii_case(port) =>
        {
            &authority[..at]
        }
        _ => authority,
    }
}

/// `scheme://authority/rest`, without inventing anything for a URL that is not
/// absolute.
fn split_url(value: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let at = find(value, b"://")?;
    let scheme = &value[..at];
    if !is_scheme(scheme) {
        return None;
    }
    let after = &value[at + 3..];
    let end = after
        .iter()
        .position(|b| matches!(b, b'/' | b'?' | b'#'))
        .unwrap_or(after.len());
    Some((scheme, &after[..end], &after[end..]))
}

fn split_authority(value: &[u8]) -> (&[u8], &[u8]) {
    let end = value
        .iter()
        .position(|b| matches!(b, b'/' | b'?' | b'#'))
        .unwrap_or(value.len());
    (&value[..end], &value[end..])
}

fn is_scheme(value: &[u8]) -> bool {
    !value.is_empty()
        && value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}
