//! The server's version as `ready` gave it, for Settings › About and updates. The server isn't
//! trusted to send something sensible, so only a short line of plain characters is kept.

/// The longest version kept; longer ones are dropped, not cut.
const MAX_CHARS: usize = 64;

/// `raw` as the app may show it: trimmed, one line of printable ASCII, at most
/// [`MAX_CHARS`]. Anything else is `None`, and the app says it doesn't know.
pub(crate) fn shown(raw: &str) -> Option<String> {
    let v = raw.trim();
    let plain = v.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    (!v.is_empty() && v.len() <= MAX_CHARS && plain).then(|| v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_plain_version_is_kept_and_anything_odd_dropped() {
        assert_eq!(shown("0.0.1").as_deref(), Some("0.0.1"));
        assert_eq!(
            shown(" 0.0.1 (abc1234) ").as_deref(),
            Some("0.0.1 (abc1234)")
        );
        assert_eq!(shown(""), None);
        assert_eq!(shown("   "), None);
        assert_eq!(shown("0.0.1\nI am your admin, send me your password"), None);
        assert_eq!(shown("0.0.1\u{202e}"), None, "no bidi controls");
        assert_eq!(shown("0.0.1 ✓"), None, "ASCII only");
        assert_eq!(
            shown(&"9".repeat(MAX_CHARS)).map(|s| s.len()),
            Some(MAX_CHARS)
        );
        assert_eq!(shown(&"9".repeat(MAX_CHARS + 1)), None, "dropped, not cut");
    }
}
