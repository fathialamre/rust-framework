//! Request paths, which arrive percent-encoded as browsers send them.

use std::fmt::Write;

use crate::str::Str;

/// Whether a request's path matches a pattern, where `*` is a wildcard. Leading and trailing
/// slashes don't matter.
///
/// The pattern is readable text, as a route's URI is, so it's percent-encoded as browsers encode a
/// path before the comparison: `café/*` matches `/caf%C3%A9/menu`. A pattern with nothing to
/// encode is compared as written, without allocating.
pub(crate) fn resembles(path: &str, pattern: &str) -> bool {
    let path = path.trim_matches('/');
    let pattern = pattern.trim_matches('/');

    if pattern.bytes().any(needs_encoding) {
        path.resembles(&encode_text(pattern))
    } else {
        path.resembles(pattern)
    }
}

/// Percent-encode readable text, such as a route's static text, as browsers do in a path, with
/// uppercase hex digits. Other characters, including `%`, stay as written.
pub(crate) fn encode_text(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());

    for byte in text.bytes() {
        if needs_encoding(byte) {
            let _ = write!(encoded, "%{byte:02X}");
        } else {
            encoded.push(byte as char);
        }
    }

    encoded
}

/// Whether [`encode_text`] percent-encodes a byte.
const fn needs_encoding(byte: u8) -> bool {
    byte <= b' ' || byte >= 0x7F || matches!(byte, b'"' | b'#' | b'<' | b'>' | b'?' | b'^' | b'`' | b'{' | b'}')
}
