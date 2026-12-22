//! What a suggestion may contain (the plan's table). No crate: every character outside
//! printable ASCII is either refused or named.

pub const MAX: usize = 500;

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Empty,
    TooLong,
    Control(u32),
    /// Invisible, direction-changing, private or a space that isn't the ordinary one.
    Invisible(u32),
}

/// What the card marks before the text may be fetched.
#[derive(Debug, PartialEq, Eq)]
pub enum Mark {
    NotAscii(char),
    Spaces,
    Bang,
}

fn invisible(c: char) -> bool {
    let u = c as u32;
    (c.is_whitespace() && c != ' ')
        || matches!(u,
            0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
            | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164
            | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A | 0xE000..=0xF8FF | 0xE0000..=0xE0FFF | 0xF0000..=0x10FFFF)
}

pub fn check(text: &str) -> Result<Vec<Mark>, Refused> {
    if text.trim().is_empty() {
        return Err(Refused::Empty);
    }
    if text.chars().count() > MAX {
        return Err(Refused::TooLong);
    }
    let mut marks = Vec::new();
    for c in text.chars() {
        if c.is_control() {
            return Err(Refused::Control(c as u32));
        }
        if invisible(c) {
            return Err(Refused::Invisible(c as u32));
        }
        if !c.is_ascii() {
            marks.push(Mark::NotAscii(c));
        }
    }
    if text.contains("  ") || text != text.trim() {
        marks.push(Mark::Spaces);
    }
    if text.contains('!') {
        marks.push(Mark::Bang);
    }
    Ok(marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_could_act_or_hide() {
        for t in ["a\nb", "a\r", "a\tb", "a\x1b[201~", "a\u{9b}b", "a\0", "a\x7f"] {
            assert!(matches!(check(t), Err(Refused::Control(_))), "{t:?}");
        }
        for t in ["a\u{200b}", "a\u{202e}b", "a\u{2066}b", "a\u{feff}", "a\u{e0041}", "a\u{fe0f}", "a\u{2028}b", "a\u{a0}b", "a\u{3164}b", "a\u{e000}"] {
            assert!(matches!(check(t), Err(Refused::Invisible(_))), "{t:?}");
        }
        assert_eq!(check(&"a".repeat(501)), Err(Refused::TooLong));
    }

    #[test]
    fn marks_what_could_mislead() {
        assert_eq!(check("ls -la"), Ok(vec![]));
        // A Cyrillic "а" in "cat".
        assert_eq!(check("c\u{430}t x"), Ok(vec![Mark::NotAscii('\u{430}')]));
        assert_eq!(check("ls      ; rm x"), Ok(vec![Mark::Spaces]));
        assert_eq!(check("sudo !!"), Ok(vec![Mark::Bang]));
    }
}
