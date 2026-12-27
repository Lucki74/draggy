//! String helpers that follow JavaScript's rules. Electron-era builds wrote log lines with them, so the output matches byte for byte.

use sha2::{Digest, Sha256};

/// JavaScript counts a string in UTF-16 code units, so an emoji is two.
pub(crate) fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first `max` UTF-16 units. TS quirk: a cut through a pair leaves a lone surrogate, which Node writes as U+FFFD.
/// Divergence: JSON.stringify escapes that lone surrogate as `\ud83d`; a Rust string cannot hold it, so U+FFFD stays.
pub(crate) fn cut16(text: &str, max: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(max).collect();
    String::from_utf16_lossy(&units)
}

/// The first four bytes of the SHA-256 as hex. Enough to match two lines to one value, not enough to recover it.
pub(crate) fn sha8(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{cut16, js_len, sha8};

    #[test]
    fn counts_and_cuts_in_utf16_units() {
        assert_eq!(js_len("😀"), 2);
        assert_eq!(js_len("café"), 4);
        assert_eq!(cut16("ab😀cd", 3), "ab\u{FFFD}");
        assert_eq!(cut16("ab😀cd", 4), "ab😀");
    }

    #[test]
    fn hashes_the_empty_string_to_the_known_prefix() {
        assert_eq!(sha8(""), "e3b0c442");
    }
}
