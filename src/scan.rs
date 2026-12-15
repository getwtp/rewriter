//! Byte helpers shared by the passes. No allocation, no regular expressions, no
//! dependence on UTF-8: a body is bytes and is copied as bytes.

pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&i| haystack[i..].starts_with(needle))
}

/// ASCII case-insensitive, because HTML tag names and CSS functions are.
pub fn find_ci(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&i| starts_ci(&haystack[i..], needle))
}

/// The offset of the `</name` that closes a raw-text element.
///
/// HTML ends one only where the tag name is followed by whitespace, `/` or `>`,
/// so `</styled` inside a `<style>` block is text and the block goes on. A name
/// that runs into the end of the body has no delimiter either, and the tokenizer
/// leaves its element open: `None` there is the same span as `through`.
pub fn find_end_tag(haystack: &[u8], name: &[u8]) -> Option<usize> {
    let mut needle = Vec::with_capacity(name.len() + 2);
    needle.extend_from_slice(b"</");
    needle.extend_from_slice(name);
    let mut from = 0;
    while let Some(at) = find_ci(&haystack[from..], &needle) {
        let start = from + at;
        let after = start + needle.len();
        if haystack
            .get(after)
            .is_some_and(|b| is_ws(*b) || matches!(b, b'/' | b'>'))
        {
            return Some(start);
        }
        from = after;
    }
    None
}

pub fn starts_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len() && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

pub fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}
