//! A command as one line, which is how Windows hands it to a program: the C runtime there
//! takes it apart again.

/// `parts` as one line that comes apart into the same. The first is a program's path, for
/// which other rules hold; no path has a quote in it.
pub fn line(parts: &[Vec<u16>]) -> Vec<u16> {
    let mut line = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        if at == 0 {
            line.push(QUOTE);
            line.extend(part);
            line.push(QUOTE);
        } else {
            line.push(SPACE);
            argument(part, &mut line);
        }
    }
    line
}

const QUOTE: u16 = b'"' as u16;
const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const BACKSLASH: u16 = b'\\' as u16;

fn argument(part: &[u16], line: &mut Vec<u16>) {
    if !part.is_empty() && !part.iter().any(|u| matches!(*u, SPACE | TAB | QUOTE)) {
        line.extend(part);
        return;
    }
    line.push(QUOTE);
    // Backslashes count for themselves, unless a quote follows them.
    let mut backslashes = 0;
    for unit in part {
        match *unit {
            BACKSLASH => backslashes += 1,
            QUOTE => {
                line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        line.push(*unit);
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    line.push(QUOTE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_comes_apart_as_it_was() {
        for (parts, one) in [
            (
                &[r"C:\Program Files\a.exe"][..],
                r#""C:\Program Files\a.exe""#,
            ),
            (&["a", "b", "/c"], r#""a" b /c"#),
            (&["a", "", "two words"], r#""a" "" "two words""#),
            (
                &["a", r"C:\dir\", r"C:\my dir\"],
                r#""a" C:\dir\ "C:\my dir\\""#,
            ),
            (&["a", r#"say "hi""#], r#""a" "say \"hi\"""#),
            (&["a", r#"\\"x"#], r#""a" "\\\\\"x""#),
            (&["a", "é %PATH% & del"], r#""a" "é %PATH% & del""#),
        ] {
            let parts: Vec<Vec<u16>> = parts.iter().map(|p| p.encode_utf16().collect()).collect();
            assert_eq!(String::from_utf16_lossy(&line(&parts)), one);
        }
    }
}
