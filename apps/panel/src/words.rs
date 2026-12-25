//! What goes to a terminal.

use std::sync::Arc;

use url::Url;

/// Where a command's own lines go: the terminal, or a test's list.
pub type Output = Arc<dyn Fn(String) + Send + Sync>;

/// Make server-supplied text safe to print to a terminal: control characters and bidi
/// overrides are shown escaped, and continuation lines are indented so a message body
/// cannot forge another row.
pub fn terminal_safe(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\n    "),
            '\t' => out.push('\t'),
            '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{61c}' => {
                out.push_str(&c.escape_unicode().to_string());
            }
            c if c.is_control() => out.push_str(&c.escape_unicode().to_string()),
            c => out.push(c),
        }
    }
    out
}

/// `server` for people and logs: without a name, password or anything after its path.
pub fn shown(server: &Url) -> String {
    let path = server.path().trim_end_matches('/');
    server.origin().ascii_serialization() + path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_safe_neutralises_controls_and_forged_rows() {
        // OSC 52 clipboard write, CSI colour, bell, bidi override, forged next row.
        let hostile = "hi\u{1b}]52;c;ZXZpbA==\u{7}\u{1b}[31mred\u{202e}txt.exe\n21 alice: forged";
        let out = terminal_safe(hostile);
        assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
        assert!(!out.contains('\u{202e}'));
        assert!(out.contains("\\u{1b}]52"), "escapes stay visible: {out:?}");
        assert!(
            out.contains("\n    21 alice: forged"),
            "continuation lines are indented: {out:?}"
        );
        assert_eq!(
            terminal_safe("héllo 👋🏽 世界 مرحبا\ttab"),
            "héllo 👋🏽 世界 مرحبا\ttab"
        );
    }
}
