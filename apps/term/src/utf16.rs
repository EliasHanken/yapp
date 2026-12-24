//! Text between a Windows console, which has UTF-16, and everything else here, which has
//! UTF-8. Both come in pieces that can end in the middle of a character.

/// From a console.
#[derive(Debug, Default)]
pub struct FromUtf16 {
    /// The first half of a character whose second hasn't come yet.
    half: Option<u16>,
}

impl FromUtf16 {
    /// Adds `units` to `text`, but for half a character at the end, which waits.
    pub fn add(&mut self, units: &[u16], text: &mut Vec<u8>) {
        let mut units = units;
        let before = self.half.take();
        if let [rest @ .., last @ 0xd800..=0xdbff] = units {
            self.half = Some(*last);
            units = rest;
        }
        for c in char::decode_utf16(before.into_iter().chain(units.iter().copied())) {
            let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            text.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
}

/// To a console.
#[derive(Debug, Default)]
pub struct ToUtf16 {
    /// The beginning of a character.
    left: Vec<u8>,
}

impl ToUtf16 {
    /// `bytes` as a console takes them, but for a character that isn't complete at the end,
    /// which waits.
    pub fn of(&mut self, bytes: &[u8]) -> Vec<u16> {
        self.left.extend(bytes);
        let whole = self.left.len() - unfinished(&self.left);
        let units = String::from_utf8_lossy(&self.left[..whole])
            .encode_utf16()
            .collect();
        self.left.drain(..whole);
        units
    }
}

/// How many bytes at the end begin a character without ending it.
fn unfinished(bytes: &[u8]) -> usize {
    for (back, byte) in bytes.iter().rev().take(3).enumerate() {
        let takes = match byte {
            0x80..=0xbf => continue,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        return if takes > back + 1 { back + 1 } else { 0 };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\u{e9}\u{4f60}\u{1f600}\r\n\x1b[1m\u{10ffff}";

    #[test]
    fn text_is_whole_wherever_it_is_cut() {
        let units: Vec<u16> = TEXT.encode_utf16().collect();
        for cut in 0..=units.len() {
            let (mut from, mut text) = (FromUtf16::default(), Vec::new());
            from.add(&units[..cut], &mut text);
            from.add(&units[cut..], &mut text);
            assert_eq!(text, TEXT.as_bytes(), "cut at {cut}");
        }
        for size in 1..=TEXT.len() {
            let mut to = ToUtf16::default();
            let pieces = TEXT.as_bytes().chunks(size);
            let all: Vec<u16> = pieces.flat_map(|piece| to.of(piece)).collect();
            assert_eq!(all, units, "in pieces of {size}");
        }
    }

    #[test]
    fn what_isnt_text_is_a_box_and_holds_nothing_up() {
        let mut to = ToUtf16::default();
        assert_eq!(to.of(b"a\xffb"), [0x61, 0xfffd, 0x62]);
        assert!(to.of(b"\xf0\x9f").is_empty());
        assert_eq!(to.of(b"b"), [0xfffd, 0x62]);
        let (mut from, mut text) = (FromUtf16::default(), Vec::new());
        from.add(&[0xdc00, 0x61, 0xd83d], &mut text);
        from.add(&[0x62], &mut text);
        assert_eq!(String::from_utf8_lossy(&text), "\u{fffd}a\u{fffd}b");
    }
}
