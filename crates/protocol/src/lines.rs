//! Lines ([`WidgetNode::Lines`](crate::widgets::WidgetNode::Lines),
//! docs/plans/2026-12-25-lines-and-charts.md): text in letters of one width on a panel, for
//! what lines up or comes line by line: a log, a change in code, the end of a build, chords
//! over a song. The bot gives colours and marks by their meaning, and the app draws them so
//! that they can be read on its own ground.
//!
//! The limits are here, and so is what becomes of a line that can't be shown as it came
//! ([`Line::mended`]): the server and `yapp-bot` go by the same.

use serde::{Deserialize, Serialize};
use yapp_domain::{
    has_hidden_characters, with_hidden_characters_written_out, without_hidden_characters,
};

/// Sheets in one block.
pub const SHEETS: usize = 8;
/// A sheet's title, in characters.
pub const SHEET_TITLE_CHARS: usize = 40;
/// Lines on one page, on all its sheets.
pub const LINES: usize = 200;
/// One line, in characters.
pub const LINE_CHARS: usize = 400;
/// The highest number a line may have.
pub const LINE_NUMBER: u32 = 9_999_999;
/// A tab goes on to the next multiple of this.
const TAB: usize = 4;

/// One text of a [`WidgetNode::Lines`](crate::widgets::WidgetNode::Lines): a file, a log.
/// Each reader turns to the one they want, and the bot doesn't hear which.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    /// The bot's own name for it, used once on the page: the app stays on a sheet by it.
    pub id: String,
    /// On its tab: "server.rs", "Game log".
    pub title: String,
    /// Its lines come apart from the page, while somebody looks ([`crate::live_lines`]), and
    /// aren't in `lines`. An app that can't follow them says so, and never shows it as a sheet
    /// with nothing on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<Line>,
}

/// One line. On the wire a line with nothing but words is a string, so that a page holds
/// many; else `{"text": …, "n": 41, "mark": "removed"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "LineOnWire", into = "LineOnWire")]
pub struct Line {
    /// From left to right; nothing for an empty line.
    pub text: Vec<Run>,
    /// Its number in a file, before it.
    pub n: Option<u32>,
    pub mark: Option<LineMark>,
}

/// Words of one colour in a line: `"text"`, or `["text", "red"]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RunOnWire", into = "RunOnWire")]
pub struct Run {
    pub text: String,
    pub ink: Option<Ink>,
}

/// What a line is, beside its words: the app gives it a sign, a ground and a word to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineMark {
    /// The one to look at.
    Here,
    /// New in a change.
    Added,
    /// Gone in a change.
    Removed,
    /// Something's wrong here.
    Bad,
    /// It went well.
    Fine,
    /// A mark a newer server knows: shown as none. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl LineMark {
    /// Every mark a bot may send, by its word.
    pub const WORDS: &[&str] = &["here", "added", "removed", "bad", "fine"];
}

/// A colour for words in a line. It only decorates: what matters is a [`LineMark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ink {
    /// Paler than the rest: a time, a comment.
    Soft,
    /// Bolder than the rest.
    Strong,
    Red,
    Green,
    Yellow,
    Blue,
    Purple,
    Teal,
    /// An ink a newer server knows: shown as none. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl Ink {
    /// Every ink a bot may send, by its word.
    pub const WORDS: &[&str] = &[
        "soft", "strong", "red", "green", "yellow", "blue", "purple", "teal",
    ];
}

impl Run {
    /// Words of no colour of their own.
    pub fn plain(text: impl Into<String>) -> Self {
        Run {
            text: text.into(),
            ink: None,
        }
    }

    pub fn inked(text: impl Into<String>, ink: Ink) -> Self {
        Run {
            text: text.into(),
            ink: Some(ink),
        }
    }
}

/// What [`Line::mended`] did, for whoever made the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMended {
    /// It held line breaks: each is a space now.
    OneLine,
    /// It held what nobody can see: it's written out now, like `‹U+202E›`.
    Hidden,
    /// It was longer than [`LINE_CHARS`]: it's cut.
    TooLong,
}

impl Line {
    /// Words and nothing else.
    pub fn plain(text: impl Into<String>) -> Self {
        Line {
            text: vec![Run::plain(text)],
            ..Line::default()
        }
    }

    /// Its words without their colours.
    pub fn words(&self) -> String {
        self.text.iter().map(|run| run.text.as_str()).collect()
    }

    pub fn chars(&self) -> usize {
        self.text.iter().map(|run| run.text.chars().count()).sum()
    }

    /// The line as it may be stored and shown, and what that took. Spaces at its end go, a
    /// tab becomes spaces, and nothing hidden is taken out unsaid: in code that would hide
    /// what it does.
    pub fn mended(self) -> (Line, Vec<LineMended>) {
        let mut done = Vec::new();
        let mut runs = joined(self.text);
        while let Some(last) = runs.last_mut() {
            last.text.truncate(last.text.trim_end().len());
            if !last.text.is_empty() {
                break;
            }
            runs.pop();
        }
        for run in &mut runs {
            if run.text.contains(breaks_a_line) {
                run.text = run.text.replace("\r\n", " ").replace(breaks_a_line, " ");
                note(&mut done, LineMended::OneLine);
            }
        }
        let mut at = 0;
        for run in &mut runs {
            let mut text = String::with_capacity(run.text.len());
            for (i, part) in run.text.split('\t').enumerate() {
                if i > 0 {
                    let spaces = TAB - at % TAB;
                    text.extend(std::iter::repeat_n(' ', spaces));
                    at += spaces;
                }
                let part = match has_hidden_characters(part) {
                    true => {
                        note(&mut done, LineMended::Hidden);
                        with_hidden_characters_written_out(part)
                    }
                    false => part.to_owned(),
                };
                at += part.chars().count();
                text.push_str(&part);
            }
            run.text = text;
        }
        if at > LINE_CHARS {
            note(&mut done, LineMended::TooLong);
            cut(&mut runs);
        }
        (Line { text: runs, ..self }, done)
    }
}

fn note(done: &mut Vec<LineMended>, one: LineMended) {
    if !done.contains(&one) {
        done.push(one);
    }
}

/// Whatever ends a line for whoever wrote it; a tab doesn't.
fn breaks_a_line(c: char) -> bool {
    c != '\t' && c.is_whitespace() && (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// `runs` without empty ones, and those of one colour after one another as one.
fn joined(runs: Vec<Run>) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        match out.last_mut() {
            _ if run.text.is_empty() => {}
            Some(last) if last.ink == run.ink => last.text.push_str(&run.text),
            _ => out.push(run),
        }
    }
    out
}

/// Keep [`LINE_CHARS`] of `runs`, which are more, with a `…` at the end.
fn cut(runs: &mut Vec<Run>) {
    let mut left = LINE_CHARS - 1;
    let mut kept = 0;
    for run in runs.iter_mut() {
        if left == 0 {
            break;
        }
        kept += 1;
        let chars = run.text.chars().count();
        if chars > left {
            let text: String = run.text.chars().take(left).collect();
            // Cut through an emoji made of several, its joiner would be left hanging.
            run.text = without_hidden_characters(&text);
        }
        left = left.saturating_sub(chars);
    }
    runs.truncate(kept);
    if let Some(last) = runs.last_mut() {
        last.text.push('…');
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum LineOnWire {
    Words(String),
    Line {
        text: TextOnWire,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark: Option<LineMark>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum TextOnWire {
    Words(String),
    Runs(Vec<Run>),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RunOnWire {
    Words(String),
    Inked(String, Ink),
}

impl From<LineOnWire> for Line {
    fn from(line: LineOnWire) -> Self {
        let (text, n, mark) = match line {
            LineOnWire::Words(text) => (TextOnWire::Words(text), None, None),
            LineOnWire::Line { text, n, mark } => (text, n, mark),
        };
        let text = match text {
            TextOnWire::Words(text) if text.is_empty() => Vec::new(),
            TextOnWire::Words(text) => vec![Run::plain(text)],
            TextOnWire::Runs(runs) => runs,
        };
        Line { text, n, mark }
    }
}

impl From<Line> for LineOnWire {
    fn from(Line { mut text, n, mark }: Line) -> Self {
        let text = match text.as_mut_slice() {
            [] => TextOnWire::Words(String::new()),
            [Run { text, ink: None }] => TextOnWire::Words(std::mem::take(text)),
            _ => TextOnWire::Runs(text),
        };
        match text {
            TextOnWire::Words(text) if n.is_none() && mark.is_none() => LineOnWire::Words(text),
            text => LineOnWire::Line { text, n, mark },
        }
    }
}

impl From<RunOnWire> for Run {
    fn from(run: RunOnWire) -> Self {
        match run {
            RunOnWire::Words(text) => Run::plain(text),
            RunOnWire::Inked(text, ink) => Run::inked(text, ink),
        }
    }
}

impl From<Run> for RunOnWire {
    fn from(run: Run) -> Self {
        match run.ink {
            None => RunOnWire::Words(run.text),
            Some(ink) => RunOnWire::Inked(run.text, ink),
        }
    }
}
