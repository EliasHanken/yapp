//! Leaves out the escape sequences that carry text: titles, the clipboard, links,
//! notifications, pictures (OSC, DCS, APC, PM and SOS). They change nothing on the grid,
//! so they never reach it. That is also what bounds them: the parser behind this keeps an
//! OSC in memory until it ends, and a program can make one that doesn't.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
/// Cancels a sequence.
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum At {
    #[default]
    Text,
    /// After an ESC that wasn't passed on yet.
    Escape,
    /// In a sequence that is left out. `bell`: a BEL ends it too.
    Inside { bell: bool },
}

/// The filter; it remembers where a piece of output stopped.
#[derive(Debug, Default)]
pub struct Strings(At);

impl Strings {
    /// Appends to `out` what of `bytes` is for the grid.
    pub fn pass(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        let mut rest = bytes;
        while let Some(&b) = rest.first() {
            match self.0 {
                At::Text => {
                    let text = rest.iter().position(|b| *b == ESC).unwrap_or(rest.len());
                    out.extend_from_slice(&rest[..text]);
                    rest = &rest[text..];
                    if !rest.is_empty() {
                        self.0 = At::Escape;
                        rest = &rest[1..];
                    }
                    continue;
                }
                At::Escape => match b {
                    b']' | b'P' | b'X' | b'^' | b'_' => {
                        // Ends a sequence this one broke off, as its ESC would have.
                        out.push(CAN);
                        self.0 = At::Inside { bell: b == b']' };
                    }
                    ESC => {}
                    CAN | SUB => {
                        out.push(CAN);
                        self.0 = At::Text;
                    }
                    // Acts at once, and the escape goes on after it.
                    0..0x20 => out.push(b),
                    _ => {
                        out.extend([ESC, b]);
                        self.0 = At::Text;
                    }
                },
                At::Inside { bell } => match b {
                    ESC => self.0 = At::Escape,
                    CAN | SUB => self.0 = At::Text,
                    BEL if bell => self.0 = At::Text,
                    _ => {}
                },
            }
            rest = &rest[1..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(bytes: &[u8]) -> String {
        let whole = {
            let mut out = Vec::new();
            Strings::default().pass(bytes, &mut out);
            out
        };
        // The same, whatever pieces the output comes in.
        let (mut filter, mut out) = (Strings::default(), Vec::new());
        for b in bytes {
            filter.pass(&[*b], &mut out);
        }
        assert_eq!(out, whole);
        String::from_utf8_lossy(&whole).replace('\u{18}', "")
    }

    #[test]
    fn what_carries_text_is_left_out_and_the_rest_stays() {
        for (from, to) in [
            (&b"a\x1b]0;title\x07b"[..], "ab"),
            (b"a\x1b]52;c;c2VjcmV0\x1b\\b", "a\x1b\\b"),
            (b"\x1b]8;;http://x.example\x07link\x1b]8;;\x07", "link"),
            (
                b"\x1bP+q544e\x1b\\x\x1b_picture\x07still\x1b\\y",
                "\x1b\\x\x1b\\y",
            ),
            (
                b"\x1b^private\x18text\x1bXsos\x1b[31mred",
                "text\x1b[31mred",
            ),
            (b"\x1b[1;31mbold\x1b(0q\x1b7", "\x1b[1;31mbold\x1b(0q\x1b7"),
            (b"\x1b\n]0;t\x07x", "\nx"),
            (b"\x1b\x1b]0;t\x07x", "x"),
            (
                "caf\u{e9} \u{4f60}\u{1f600}".as_bytes(),
                "caf\u{e9} \u{4f60}\u{1f600}",
            ),
        ] {
            assert_eq!(left(from), to, "{}", from.escape_ascii());
        }
    }

    #[test]
    fn one_that_never_ends_takes_no_memory() {
        let (mut filter, mut out) = (Strings::default(), Vec::new());
        filter.pass(b"\x1b]52;c;", &mut out);
        for _ in 0..1_000 {
            filter.pass(&[b'A'; 4096], &mut out);
        }
        assert!(out.len() <= 1);
    }
}
