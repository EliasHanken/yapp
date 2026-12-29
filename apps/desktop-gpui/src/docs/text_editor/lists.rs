//! Enter in a list goes on with the list, and on a point with nothing in it ends the list.
//! Shift and Enter is a new line and nothing else.

/// What Enter does on a line of a list.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    /// The next point begins with this.
    Point(String),
    /// Nothing was written in this one: its mark goes.
    Ends,
}

/// `None` where `line` isn't of a list, or the caret (`at`, a byte in it) is before the words.
pub(super) fn next(line: &str, at: usize) -> Option<Next> {
    let words = line.trim_start_matches([' ', '\t']);
    // A line across the page: three marks or more, and nothing else.
    let marks = words.replace([' ', '\t'], "");
    if marks.len() > 2 && (marks.bytes().all(|b| b == b'-') || marks.bytes().all(|b| b == b'*')) {
        return None;
    }
    let indent = &line[..line.len() - words.len()];
    let (mark, mut rest) = words.split_once(' ')?;
    let mark = match mark {
        "-" | "*" | "+" => mark.to_owned(),
        _ => {
            let number = mark.strip_suffix(['.', ')'])?;
            if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let after = number.parse::<u32>().ok()?.checked_add(1)?;
            format!("{after}{}", &mark[number.len()..])
        }
    };
    let mut start = format!("{indent}{mark} ");
    let boxed = ["[ ]", "[x]", "[X]"].iter().find_map(|b| {
        let after = rest.strip_prefix(b)?;
        after.strip_prefix(' ').or(after.is_empty().then_some(""))
    });
    if let Some(after) = boxed {
        rest = after;
        start.push_str("[ ] ");
    }
    if rest.trim().is_empty() {
        return Some(Next::Ends);
    }
    (at >= line.len() - rest.len()).then_some(Next::Point(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goes_on(line: &str) -> Option<String> {
        match next(line, line.len()) {
            Some(Next::Point(start)) => Some(start),
            Some(Next::Ends) => Some("ends".to_owned()),
            None => None,
        }
    }

    #[test]
    fn the_next_point_begins_as_this_one() {
        for (line, start) in [
            ("- milk", "- "),
            ("* milk", "* "),
            ("  - milk", "  - "),
            ("9. milk", "10. "),
            ("3) milk", "4) "),
            ("- [x] milk", "- [ ] "),
            ("\t- [ ] milk", "\t- [ ] "),
            ("- [x]milk", "- "),
        ] {
            assert_eq!(goes_on(line).as_deref(), Some(start), "{line}");
        }
    }

    #[test]
    fn a_point_with_nothing_in_it_ends_the_list() {
        for line in ["- ", "  - ", "2. ", "- [ ] ", "- [ ]", "-  "] {
            assert_eq!(goes_on(line).as_deref(), Some("ends"), "{line}");
        }
    }

    #[test]
    fn other_lines_are_no_list() {
        for line in [
            "",
            "milk",
            "-milk",
            "---",
            "- - -",
            " * * * *",
            "2026",
            "1.5 litres",
            ". a",
            "4294967295. a",
        ] {
            assert_eq!(goes_on(line), None, "{line}");
        }
    }

    #[test]
    fn before_its_words_enter_is_a_line_break() {
        assert_eq!(next("- [ ] milk", 0), None);
        assert_eq!(next("- [ ] milk", 5), None);
        assert_eq!(
            next("- [ ] milk", 6),
            Some(Next::Point("- [ ] ".to_owned()))
        );
    }
}
