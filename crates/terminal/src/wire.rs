//! Updates: JSON, in packets of at most [`PACKET`] bytes. A row is a list of runs, each a
//! piece of text in one look. Nothing here can carry an escape sequence, a title, a link's
//! target or the clipboard.

use serde::{Deserialize, Serialize};

/// The most one packet holds. LiveKit's reliable packets hold 15 KiB; a little is left for
/// its envelope.
pub const PACKET: usize = 15_000;
/// The most packets one update takes. The largest screen of the longest rows fits.
pub const PARTS: usize = 128;
/// The largest terminal that is shared, in columns and rows.
pub const COLS: u16 = 500;
/// See [`COLS`].
pub const ROWS: u16 = 200;
/// The most lines one update scrolls; the ones before them are [skipped](Update::Rows).
pub const SCROLL: usize = 200;
/// Combining marks kept on one cell.
pub const MARKS: usize = 4;

/// A row longer than this in JSON is sent without its colours.
const ROW: usize = 8_000;
/// An update longer than this is sent without colours, then without its past lines.
const UPDATE: usize = 200_000;
/// Left in each packet for everything around the rows.
const AROUND: usize = 400;

/// A colour a program chose; none means the viewer's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Color {
    /// One of the terminal's 256; the first 16 follow the viewer's theme.
    Index(u8),
    /// Red, green, blue.
    Rgb([u8; 3]),
}

/// How a run looks: a set of the constants here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Attrs(pub u8);

impl Attrs {
    /// Bold.
    pub const BOLD: Attrs = Attrs(1);
    /// Fainter than usual.
    pub const DIM: Attrs = Attrs(2);
    /// Italic.
    pub const ITALIC: Attrs = Attrs(4);
    /// Underlined, in whatever way.
    pub const UNDERLINE: Attrs = Attrs(8);
    /// Text and background colour swapped.
    pub const INVERSE: Attrs = Attrs(16);
    /// Struck through.
    pub const STRIKE: Attrs = Attrs(32);
    /// Each cell is two columns wide.
    pub const WIDE: Attrs = Attrs(64);
    /// The whole run is one cell: a character and its combining marks.
    pub const ONE_CELL: Attrs = Attrs(128);

    /// Whether all of `other` is in here.
    pub fn has(self, other: Attrs) -> bool {
        self.0 & other.0 == other.0
    }

    /// Both together.
    #[must_use]
    pub fn and(self, other: Attrs) -> Attrs {
        Attrs(self.0 | other.0)
    }

    /// The part that says how wide the cells are, which plain text needs too.
    fn layout(self) -> Attrs {
        Attrs(self.0 & (Self::WIDE.0 | Self::ONE_CELL.0))
    }
}

/// Colours and attributes of a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Look {
    /// The text's colour.
    pub fg: Option<Color>,
    /// The background's colour.
    pub bg: Option<Color>,
    /// Bold and the like, and how wide the cells are.
    pub attrs: Attrs,
}

/// Text in one look. On the wire `"text"`, or `["text", fg, bg, attrs]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "RunForm", into = "RunForm")]
pub struct Run {
    /// One character per cell, unless [`Attrs::ONE_CELL`] says otherwise. Fonts can join
    /// characters or draw past a cell, so whoever draws it places each cell by itself and
    /// cuts off what doesn't fit.
    pub text: String,
    /// How all of it looks.
    pub look: Look,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RunForm {
    Plain(String),
    Styled(String, Option<Color>, Option<Color>, Attrs),
}

impl From<RunForm> for Run {
    fn from(form: RunForm) -> Run {
        match form {
            RunForm::Plain(text) => Run {
                text,
                look: Look::default(),
            },
            RunForm::Styled(text, fg, bg, attrs) => Run {
                text,
                look: Look { fg, bg, attrs },
            },
        }
    }
}

impl From<Run> for RunForm {
    fn from(run: Run) -> RunForm {
        if run.look == Look::default() {
            RunForm::Plain(run.text)
        } else {
            RunForm::Styled(run.text, run.look.fg, run.look.bg, run.look.attrs)
        }
    }
}

impl Run {
    /// Columns it takes.
    pub fn width(&self) -> usize {
        let cells = if self.look.attrs.has(Attrs::ONE_CELL) {
            1
        } else {
            self.text.chars().count()
        };
        cells
            * if self.look.attrs.has(Attrs::WIDE) {
                2
            } else {
                1
            }
    }
}

/// One row, without the blank cells at its end.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Row {
    /// Its text, from the left.
    #[serde(rename = "r", default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
    /// The line goes on in the next row: a copy joins the two.
    #[serde(rename = "w", default, skip_serializing_if = "std::ops::Not::not")]
    pub wraps: bool,
}

impl Row {
    /// Its text alone.
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// The same text without colours and marks: a few bytes a cell at most.
    fn plain(&self) -> Row {
        let mut runs: Vec<Run> = Vec::new();
        for run in &self.runs {
            let one = run.look.attrs.has(Attrs::ONE_CELL);
            let text: String = run
                .text
                .chars()
                .take(if one { 1 } else { usize::MAX })
                .collect();
            let look = Look {
                attrs: Attrs(run.look.attrs.layout().0 & !Attrs::ONE_CELL.0),
                ..Look::default()
            };
            match runs.last_mut() {
                Some(last) if last.look == look => last.text.push_str(&text),
                _ => runs.push(Run { text, look }),
            }
        }
        Row {
            runs,
            wraps: self.wraps,
        }
    }
}

/// What a viewer is told. `epoch` is a new number whenever what came before no longer
/// counts (a resize, a pause, a cleared history); `n` counts updates. `part` is which
/// packet of how many, from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Update {
    /// All of it: for someone who begins to watch, or missed an update.
    Screen {
        /// See [`Update`].
        epoch: u32,
        /// See [`Update`].
        n: u64,
        /// See [`Update`].
        part: [u16; 2],
        /// Columns and rows.
        size: [u16; 2],
        /// The cursor's row and column; none while a program hides it.
        #[serde(default)]
        cursor: Option<[u16; 2]>,
        /// Rows by number; the ones left out are blank.
        #[serde(default)]
        lines: Vec<(u16, Row)>,
        /// Lines that scrolled off the top, the newest first.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        past: Vec<Row>,
    },
    /// What changed since `n - 1`. First the screen moves up by `shift` rows, the ones that
    /// leave go to the past, and `scrolled` puts right those that weren't on it like that.
    /// Then `lines` replaces rows.
    ///
    /// With `skipped`, more went by than anyone could read: the screen starts blank, and
    /// `scrolled` holds all of the last `shift` lines.
    Rows {
        /// See [`Update`].
        epoch: u32,
        /// See [`Update`].
        n: u64,
        /// See [`Update`].
        part: [u16; 2],
        /// The cursor's row and column; none while a program hides it.
        #[serde(default)]
        cursor: Option<[u16; 2]>,
        /// Rows the screen moves up, at most [`SCROLL`].
        #[serde(default)]
        shift: u16,
        /// Lines nobody gets.
        #[serde(default)]
        skipped: u64,
        /// Of the `shift` lines, by number from the oldest.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scrolled: Vec<(u16, Row)>,
        /// Rows by number.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lines: Vec<(u16, Row)>,
    },
    /// The sharer paused: the screen stays as it was, and what happens now isn't told.
    Paused,
    /// The share is over.
    Ended,
    /// Something a newer version says.
    #[serde(other)]
    Unknown,
}

/// Whether `c` would act on the text around it or can't be seen: a control or
/// direction-changing character, or an invisible one. Such a character is never drawn.
/// Private-use characters are fine: many prompts draw their icons with them.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(u32::from(c),
            0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
            | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x3164
            | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

fn len(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |v| v.len()) + 1
}

/// `rows` (or what holds them) in groups that each fit a packet.
fn groups<T: Serialize>(rows: Vec<T>) -> Vec<Vec<T>> {
    let mut out: Vec<Vec<T>> = Vec::new();
    let mut size = usize::MAX;
    for row in rows {
        let more = len(&row);
        if size.saturating_add(more) > PACKET - AROUND {
            out.push(Vec::new());
            size = 0;
        }
        size += more;
        if let Some(last) = out.last_mut() {
            last.push(row);
        }
    }
    out
}

/// Makes the rows small enough: one that is very long, or all of them when there is very
/// much, loses its colours. Returns whether all did.
fn slim(numbered: [&mut Vec<(u16, Row)>; 2], past: &mut Vec<Row>) {
    let [a, b] = numbered;
    let mut size = 0;
    for row in a.iter_mut().chain(b.iter_mut()).map(|(_, r)| r) {
        size += slim_row(row);
    }
    for row in past.iter_mut() {
        size += slim_row(row);
    }
    if size > UPDATE {
        size = 0;
        for row in a.iter_mut().chain(b.iter_mut()).map(|(_, r)| r) {
            *row = row.plain();
            size += len(row);
        }
        for row in past.iter_mut() {
            *row = row.plain();
            size += len(row);
        }
    }
    if size > UPDATE {
        past.clear();
    }
}

fn slim_row(row: &mut Row) -> usize {
    let size = len(row);
    if size <= ROW {
        return size;
    }
    *row = row.plain();
    len(row)
}

impl Update {
    /// As packets, each at most [`PACKET`] bytes, at most [`PARTS`] of them. Very colourful
    /// screens lose their colours to fit, and past lines go before the screen does.
    pub fn packets(self) -> Vec<Vec<u8>> {
        let mut parts = match self {
            Update::Screen {
                epoch,
                n,
                size,
                cursor,
                mut lines,
                mut past,
                ..
            } => {
                slim([&mut lines, &mut Vec::new()], &mut past);
                let screen = |lines, past| Update::Screen {
                    epoch,
                    n,
                    part: [1, 1],
                    size,
                    cursor,
                    lines,
                    past,
                };
                let mut parts: Vec<_> = groups(lines)
                    .into_iter()
                    .map(|g| screen(g, Vec::new()))
                    .collect();
                parts.extend(groups(past).into_iter().map(|g| screen(Vec::new(), g)));
                if parts.is_empty() {
                    parts.push(screen(Vec::new(), Vec::new()));
                }
                parts
            }
            Update::Rows {
                epoch,
                n,
                cursor,
                shift,
                skipped,
                mut scrolled,
                mut lines,
                ..
            } => {
                slim([&mut scrolled, &mut lines], &mut Vec::new());
                let rows = |scrolled, lines| Update::Rows {
                    epoch,
                    n,
                    part: [1, 1],
                    cursor,
                    shift,
                    skipped,
                    scrolled,
                    lines,
                };
                if len(&scrolled) + len(&lines) <= PACKET - AROUND {
                    vec![rows(scrolled, lines)]
                } else {
                    let mut parts: Vec<_> = groups(scrolled)
                        .into_iter()
                        .map(|g| rows(g, Vec::new()))
                        .collect();
                    parts.extend(groups(lines).into_iter().map(|g| rows(Vec::new(), g)));
                    parts
                }
            }
            other => vec![other],
        };
        let of = parts.len() as u16;
        for (i, update) in parts.iter_mut().enumerate() {
            if let Update::Screen { part, .. } | Update::Rows { part, .. } = update {
                *part = [i as u16 + 1, of];
            }
        }
        parts
            .iter()
            .filter_map(|p| serde_json::to_vec(p).ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn run(text: &str, look: Look) -> Run {
        Run {
            text: text.to_owned(),
            look,
        }
    }

    #[test]
    fn a_run_is_short_on_the_wire_and_reads_back() {
        let red = Look {
            fg: Some(Color::Index(1)),
            bg: Some(Color::Rgb([1, 2, 3])),
            attrs: Attrs::BOLD,
        };
        let row = Row {
            runs: vec![run("plain", Look::default()), run("red", red)],
            wraps: true,
        };
        let json = serde_json::to_string(&row).unwrap();
        assert_eq!(json, r#"{"r":["plain",["red",1,[1,2,3],1]],"w":true}"#);
        assert_eq!(serde_json::from_str::<Row>(&json).unwrap(), row);
        assert_eq!(serde_json::to_string(&Row::default()).unwrap(), "{}");
    }

    #[test]
    fn a_newer_kind_of_update_is_unknown_and_not_an_error() {
        let newer: Update = serde_json::from_str(r#"{"t":"sparkles","n":3}"#).unwrap();
        assert_eq!(newer, Update::Unknown);
    }

    #[test]
    fn the_worst_screen_still_fits_its_packets() {
        // Every cell another colour, wide, with as many marks as are kept.
        let rainbow = |i: u8| Row {
            runs: (0..COLS / 2)
                .map(|c| {
                    let look = Look {
                        fg: Some(Color::Rgb([i, c as u8, 200])),
                        bg: Some(Color::Rgb([c as u8, i, 200])),
                        attrs: Attrs::WIDE.and(Attrs::ONE_CELL),
                    };
                    run("\u{1f600}\u{1d165}\u{1d165}\u{1d165}\u{1d165}", look)
                })
                .collect(),
            wraps: true,
        };
        let screen = Update::Screen {
            epoch: u32::MAX,
            n: u64::MAX,
            part: [1, 1],
            size: [COLS, ROWS],
            cursor: Some([ROWS, COLS]),
            lines: (0..ROWS).map(|i| (i, rainbow(i as u8))).collect(),
            past: (0..SCROLL).map(|i| rainbow(i as u8)).collect(),
        };
        let packets = screen.packets();
        assert!(packets.len() <= PARTS, "{} packets", packets.len());
        for p in &packets {
            assert!(p.len() <= PACKET, "{} bytes", p.len());
        }
        let Update::Screen { lines, .. } = serde_json::from_slice(&packets[0]).unwrap() else {
            panic!("a screen stays a screen");
        };
        assert_eq!(lines[0].1.runs[0].width(), usize::from(COLS));
    }

    #[test]
    fn icons_in_prompts_are_fine_and_what_hides_or_turns_text_is_not() {
        for c in ['a', ' ', '\u{e0b0}', '\u{2800}', '\u{4f60}', '\u{301}'] {
            assert!(!hidden(c), "{c:?}");
        }
        for c in [
            '\u{1b}',
            '\n',
            '\u{9b}',
            '\u{200b}',
            '\u{202e}',
            '\u{2066}',
            '\u{feff}',
            '\u{e0041}',
        ] {
            assert!(hidden(c), "{c:?}");
        }
    }
}
