//! The guide for people's own AIs (docs/plans/2026-12-23-app-panels.md, section 7): what a
//! panel is and how to write the program behind one, on one page that's pasted into any AI.
//!
//! The words are in `guide.md`. The blocks, the limits and what the check says are put in from
//! what the check goes by, so they can't go out of date. The app copies it, and never takes such
//! a text from a server: people give it unread to an AI that may run commands.

use std::fmt::Write as _;

use serde_json::json;
use yapp_protocol::lines::{Ink, LINE_CHARS, LINES, SHEETS};
use yapp_protocol::panels::PageProblem;

use crate::blocks::{BLOCKS, Block, Field, Holds};
use crate::chart;
use crate::page::{self, PAGE_BYTES};
use crate::program::{EVERY, PRESS, TIME};
use crate::text::{CUSTOM_ID_CHARS, TEXT_CHARS, TEXT_LINES};
use crate::tree::{MAX_DEPTH, PAGE, PEOPLE, ROWS};

/// The program in the guide: `examples/panels/thursday`.
const EXAMPLE: &str = include_str!("../../../examples/panels/thursday/panel.py");

const LINE_TIME: &str = r#"{"why": "time", "channel": "0193f000-0000-7000-8000-00000000000a", "maker": "0193f000-0000-7000-8000-000000000002"}"#;
const LINE_ADDED: &str = r#"{"why": "added", "channel": "0193f000-0000-7000-8000-00000000000a", "maker": "0193f000-0000-7000-8000-000000000002"}"#;
const LINE_PRESS: &str = r#"{"why": "press", "channel": "0193f000-0000-7000-8000-00000000000a", "maker": "0193f000-0000-7000-8000-000000000002", "button": "in", "row": "lift-2", "by": {"id": "0193f000-0000-7000-8000-000000000001", "name": "Mira"}, "pressed_at": "2026-12-25T18:02:11Z"}"#;
const LINE_OUT: &str = r#"{"page": {"content": [{"type": "text", "text": "One seat left."}]}, "say": "See you on Thursday!", "post": "Mira takes the car."}"#;

/// The whole text. It knows nothing of who asks: the app adds what the panel is called, where it
/// goes and how it's checked.
pub fn text() -> String {
    let buttons = PAGE.buttons.unwrap_or(0);
    let [least, most] = EVERY.map(|(written, _)| written);
    let parts = [
        ("every_least", least.to_owned()),
        ("every_most", most.to_owned()),
        ("line_time", LINE_TIME.to_owned()),
        ("line_added", LINE_ADDED.to_owned()),
        ("line_press", LINE_PRESS.to_owned()),
        ("line_out", LINE_OUT.to_owned()),
        ("time_seconds", TIME.as_secs().to_string()),
        ("press_seconds", PRESS.as_secs().to_string()),
        ("blocks", blocks()),
        ("nodes", PAGE.nodes.to_string()),
        ("chars", thousands(PAGE.chars)),
        ("buttons", buttons.to_string()),
        ("people", PAGE.people.to_string()),
        ("kilobytes", (PAGE_BYTES / 1024).to_string()),
        ("example", EXAMPLE.trim_end().to_owned()),
        ("problem", refused()),
    ];
    let mut text = include_str!("guide.md").to_owned();
    for (name, part) in parts {
        text = text.replace(&format!("{{{name}}}"), &part);
    }
    // Where git writes files the Windows way.
    text.replace('\r', "")
}

/// Every block: what it's for, its fields, and one written out.
fn blocks() -> String {
    let mut out = String::new();
    for block in BLOCKS {
        let Block {
            kind, says, fields, ..
        } = block;
        let rules = rules(kind).map(|rules| format!(" {rules}"));
        let _ = writeln!(out, "**`{kind}`** {says}{}\n", rules.unwrap_or_default());
        list(&mut out, fields, 0);
        if !fields.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(out, "```json\n{}\n```\n", unindented(block.example));
    }
    out.trim_end().to_owned()
}

/// What holds for a block as a whole, beyond its fields.
fn rules(kind: &str) -> Option<String> {
    Some(match kind {
        "rows" => format!(
            "1 to {ROWS} of them. Not inside a `list`. This is the one to use for most things."
        ),
        "lines" => format!(
            "1 to {SHEETS} sheets, with {LINES} lines on a page together: show the last ones, or \
             the part that matters. A sheet opens at its top, or at the first line marked `here`. \
             Not inside a `list`. Send no secrets in it, and none of a terminal's colour codes."
        ),
        "chart" => format!(
            "At most {} on a page, each with at most {} series of {} to {} numbers. Not inside a \
             `list`. For a longer time take longer steps, each with its highest number.",
            chart::CHARTS,
            chart::SERIES.1,
            chart::POINTS.0,
            chart::POINTS.1,
        ),
        "list" => format!("Lists nest at most {} deep.", MAX_DEPTH - 1),
        "people" => format!("1 to {PEOPLE} of them: with nobody to show, leave the block out."),
        "button" => "Each needs a `custom_id` of its own. If it belongs to a thing on the page, \
                     use a row's button."
            .to_owned(),
        _ => return None,
    })
}

fn list(out: &mut String, fields: &[Field], depth: usize) {
    for field in fields.iter().filter(|field| !field.unsaid) {
        let set_in = "  ".repeat(depth);
        let _ = write!(out, "{set_in}- `{}`: ", field.name);
        if field.required {
            out.push_str("*needed*, ");
        }
        let _ = write!(out, "{}. {}", holds(&field.holds), field.says);
        let inside = match field.holds {
            Holds::Each(inside) => Some(("Each has:", inside)),
            Holds::One(inside) => Some(("It has:", inside)),
            Holds::Lines(inside) => Some(("Or, for more than words, in `{ }`:", inside)),
            _ => None,
        };
        if let Some((has, _)) = inside {
            let _ = write!(out, " {has}");
        }
        out.push('\n');
        if let Some((_, inside)) = inside {
            list(out, inside, depth + 1);
        }
    }
}

fn holds(holds: &Holds) -> String {
    match holds {
        Holds::Line(most) => format!("text ({most})"),
        Holds::Paragraph => {
            format!(
                "text ({}, on {TEXT_LINES} lines at most)",
                thousands(TEXT_CHARS)
            )
        }
        Holds::Name => {
            format!("plain letters, digits and signs without spaces ({CUSTOM_ID_CHARS})")
        }
        Holds::Number(least, most) => {
            format!(
                "a whole number from {least} to {}",
                thousands(*most as usize)
            )
        }
        Holds::YesOrNo => "`true` or `false`".to_owned(),
        Holds::Amount => "a number".to_owned(),
        Holds::Amounts => "a list of numbers".to_owned(),
        Holds::Time => "a moment with its zone, like `2026-12-24T18:00:00+01:00`".to_owned(),
        Holds::Person => "a person's id".to_owned(),
        Holds::People => "a list of people's ids, each once".to_owned(),
        Holds::Channel => "a channel's id".to_owned(),
        Holds::Word(words) => format!("one of `{}`", words.join("`, `")),
        Holds::Blocks => "a list of blocks".to_owned(),
        Holds::Each(_) => "a list".to_owned(),
        Holds::One(_) => "one thing in `{ }`".to_owned(),
        Holds::Lines(_) => format!("a list, each line a text ({LINE_CHARS})"),
        Holds::Runs => format!(
            "text, or a list of texts, where `[\"words\", \"red\"]` has a colour: `{}`",
            Ink::WORDS.join("`, `")
        ),
    }
}

/// What the check says of a page with something wrong: a number where words go.
fn refused() -> String {
    let page = json!({ "content": [
        { "type": "heading", "text": "What we need" },
        { "type": "rows", "rows": [{ "id": "cups", "title": "Cups", "value": 4 }] },
    ] });
    let mut said = "This page can't be shown yet (content[0] is its first block):".to_owned();
    for PageProblem { at, what, fix } in page::read(&page).err().into_iter().flatten() {
        let _ = write!(said, "\n  {at}\n    {what} {fix}");
    }
    said
}

/// `12,000`.
fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `example` without what its lines after the first are all set in by.
fn unindented(example: &str) -> String {
    let set_in = |line: &str| line.len() - line.trim_start().len();
    let by = example.lines().skip(1).map(set_in).min().unwrap_or(0);
    let mut lines = example.lines();
    let first = lines.next().unwrap_or_default().to_owned();
    lines.fold(first, |all, line| all + "\n" + &line[by..])
}
