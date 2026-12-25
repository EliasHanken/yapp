//! What a program prints for a terminal, as words and their inks. Only colours are read; a
//! page isn't a terminal, so what would move the cursor, name the window or ask something is
//! passed over whole.

use std::iter::Peekable;
use std::str::Chars;

use yapp_protocol::lines::{Ink, Run};

const ESCAPE: char = '\u{1b}';
const BELL: char = '\u{7}';

/// The words of one line and their inks.
pub(super) fn runs(printed: &str) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut pen = Pen::default();
    let mut chars = last_written(printed).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ESCAPE => escape(&mut chars, &mut pen),
            // The same as `ESC [`, as one character.
            '\u{9b}' => control(&mut chars, &mut pen),
            c if c.is_control() && c != '\t' => {}
            c => match out.last_mut() {
                Some(run) if run.ink == pen.ink() => run.text.push(c),
                _ => out.push(Run {
                    text: c.into(),
                    ink: pen.ink(),
                }),
            },
        }
    }
    out
}

/// A line that was written over, as a progress bar is, is what was written last.
fn last_written(printed: &str) -> &str {
    let line = printed.trim_end_matches(['\r', '\n']);
    line.rsplit('\r').next().unwrap_or_default()
}

/// What follows an escape: a control sequence, a string for the terminal, or a short one.
fn escape(chars: &mut Peekable<Chars>, pen: &mut Pen) {
    match chars.next() {
        Some('[') => control(chars, pen),
        // Up to a bell, or to `ESC \`.
        Some(']' | 'P' | 'X' | '^' | '_') => {
            while let Some(c) = chars.next() {
                if c == BELL || (c == ESCAPE && chars.next_if_eq(&'\\').is_some()) {
                    break;
                }
            }
        }
        Some(' '..='/') => {
            while chars.next_if(|c| matches!(c, ' '..='/')).is_some() {}
            chars.next();
        }
        _ => {}
    }
}

/// Up to its last letter. Only `m` is read: the colours.
fn control(chars: &mut Peekable<Chars>, pen: &mut Pen) {
    let mut says = String::new();
    while let Some(c) = chars.next_if(|c| matches!(c, ' '..='?')) {
        says.push(c);
    }
    if chars.next_if(|c| matches!(c, '@'..='~')) == Some('m') {
        pen.take(&says);
    }
}

/// How the words that come next look.
#[derive(Default)]
struct Pen {
    colour: Option<Ink>,
    bold: bool,
    faint: bool,
}

impl Pen {
    fn ink(&self) -> Option<Ink> {
        let weight = match (self.bold, self.faint) {
            (true, _) => Some(Ink::Strong),
            (false, true) => Some(Ink::Soft),
            (false, false) => None,
        };
        self.colour.or(weight)
    }

    /// `1;31` and the like. One it doesn't know changes nothing.
    fn take(&mut self, says: &str) {
        let mut parts = says.split(';');
        while let Some(part) = parts.next() {
            if let Some((what, rest)) = part.split_once(':') {
                if what == "38" {
                    self.colour = of_many(rest.split(':').filter(|n| !n.is_empty()));
                }
                continue;
            }
            match part {
                "" | "0" => *self = Pen::default(),
                "1" => self.bold = true,
                "2" => self.faint = true,
                "22" => (self.bold, self.faint) = (false, false),
                "38" => self.colour = of_many(&mut parts),
                // A ground or an underline: its numbers aren't colours of ours.
                "48" | "58" => drop(of_many(&mut parts)),
                "39" => self.colour = None,
                _ => match part.parse::<u8>() {
                    Ok(n @ 30..=37) => self.colour = of_sixteen(n - 30),
                    Ok(n @ 90..=97) => self.colour = of_sixteen(n - 90 + 8),
                    _ => {}
                },
            }
        }
    }
}

/// A terminal's own colours. Black and white are the page's: they'd be the ground or the words.
fn of_sixteen(n: u8) -> Option<Ink> {
    Some(match n {
        1 | 9 => Ink::Red,
        2 | 10 => Ink::Green,
        3 | 11 => Ink::Yellow,
        4 | 12 => Ink::Blue,
        5 | 13 => Ink::Purple,
        6 | 14 => Ink::Teal,
        8 => Ink::Soft,
        _ => return None,
    })
}

/// `5;n`, one of 256, or `2;r;g;b`.
fn of_many<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<Ink> {
    let kind = parts.next()?;
    let mut numbers = parts.map_while(|n| n.parse::<u8>().ok());
    match kind {
        "5" => match numbers.next()? {
            n @ 0..=15 => of_sixteen(n),
            n @ 16..=231 => {
                let step = |by: u8| match (n - 16) / by % 6 {
                    0 => 0,
                    part => 55 + part * 40,
                };
                by_hue(step(36), step(6), step(1))
            }
            // Greys: the darker half is paler on a dark ground, as it was meant.
            n => (n < 244).then_some(Ink::Soft),
        },
        "2" => by_hue(numbers.next()?, numbers.next()?, numbers.next()?),
        _ => None,
    }
}

/// The ink nearest to a colour; none for a grey.
fn by_hue(r: u8, g: u8, b: u8) -> Option<Ink> {
    let [r, g, b] = [r, g, b].map(i32::from);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let range = most - least;
    // A tint this weak reads as a grey.
    if range * 5 < most.max(1) {
        return None;
    }
    let sixth = |over: i32, from: i32| from + 60 * over / range;
    let hue = match most {
        _ if most == r => sixth(g - b, 360) % 360,
        _ if most == g => sixth(b - r, 120),
        _ => sixth(r - g, 240),
    };
    Some(match hue {
        20..=69 => Ink::Yellow,
        70..=159 => Ink::Green,
        160..=199 => Ink::Teal,
        200..=254 => Ink::Blue,
        255..=329 => Ink::Purple,
        _ => Ink::Red,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words with their inks, as `red(words)`.
    fn read(printed: &str) -> String {
        let run = |run: Run| match run.ink {
            Some(ink) => format!("{ink:?}({})", run.text).to_lowercase(),
            None => run.text,
        };
        runs(printed).into_iter().map(run).collect()
    }

    #[test]
    fn colours_and_bold_become_inks() {
        for (printed, becomes) in [
            ("plain", "plain"),
            ("\u{1b}[32mok\u{1b}[0m done", "green(ok) done"),
            ("\u{1b}[1;31merror\u{1b}[m: no", "red(error): no"),
            ("\u{1b}[1merror\u{1b}[22m no", "strong(error) no"),
            ("\u{1b}[2mold\u{1b}[39;22m", "soft(old)"),
            ("\u{1b}[90m12:04\u{1b}[0m up", "soft(12:04) up"),
            ("\u{1b}[96mcyan\u{1b}[37m white", "teal(cyan) white"),
            // One of 256, and one of all.
            ("\u{1b}[38;5;208morange", "yellow(orange)"),
            ("\u{1b}[38;5;141mviolet", "purple(violet)"),
            ("\u{1b}[38;2;255;80;80mpink", "red(pink)"),
            ("\u{1b}[38:2::80:120:255mblue", "blue(blue)"),
            ("\u{1b}[38;2;200;200;205mgrey", "grey"),
            // A ground's numbers are nobody's colour.
            ("\u{1b}[48;5;31;32mok", "green(ok)"),
            ("\u{1b}[48;2;31;31;31mok", "ok"),
        ] {
            assert_eq!(read(printed), becomes, "{printed:?}");
        }
    }

    #[test]
    fn whatever_else_a_terminal_is_told_leaves_nothing_behind() {
        for (printed, becomes) in [
            ("\u{1b}[2K\u{1b}[1Gready", "ready"),
            ("\u{1b}[?25lready\u{1b}[?25h", "ready"),
            ("\u{1b}]0;a title\u{7}ready", "ready"),
            (
                "\u{1b}]8;;https://example.org\u{1b}\\here\u{1b}]8;;\u{1b}\\",
                "here",
            ),
            ("\u{1b}(Bready\u{1b}7\u{1b}=", "ready"),
            ("\u{9b}31mred", "red(red)"),
            ("rea\u{8}dy\u{7}", "ready"),
            // Written over, as a progress bar is.
            (" 10 %\r 20 %\r100 %\r\n", "100 %"),
            // Cut off in the middle of one.
            ("ready\u{1b}", "ready"),
            ("ready\u{1b}[", "ready"),
            ("ready\u{1b}[31", "ready"),
            ("ready\u{1b}]0;a title", "ready"),
            ("ready\u{1b}[38;5", "ready"),
            ("\u{1b}[38;2;1mready", "ready"),
            ("\u{1b}[99999mready", "ready"),
        ] {
            assert_eq!(read(printed), becomes, "{printed:?}");
        }
    }

    #[test]
    fn a_tab_stays_for_who_lines_it_up() {
        assert_eq!(read("a\tb"), "a\tb");
    }
}
