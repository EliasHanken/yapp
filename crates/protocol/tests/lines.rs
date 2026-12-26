#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Lines on a panel (docs/plans/2026-12-25-lines-and-charts.md, section 2): how they're
//! written, what an older app makes of a newer one's, and what becomes of a line that can't
//! be shown as it came. Regenerate the golden file with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde_json::{Value, json};
use yapp_protocol::lines::{Ink, LINE_CHARS, Line, LineMark, LineMended, Run, Sheet};
use yapp_protocol::panels::{PanelAnswer, SetPanelRequest};
use yapp_protocol::version::{FEATURES, LINES, app_features};
use yapp_protocol::widgets::WidgetNode;

/// A change in code, the end of a build and an empty log.
fn sheets() -> Vec<Sheet> {
    let numbered = |n, mark, text| Line {
        text,
        n: Some(n),
        mark,
    };
    vec![
        Sheet {
            id: "server".into(),
            title: "server.rs".into(),
            lines: vec![
                numbered(
                    40,
                    None,
                    vec![
                        Run::inked("pub fn", Ink::Purple),
                        Run::plain(" "),
                        Run::inked("stop", Ink::Blue),
                        Run::plain("(&mut self) {"),
                    ],
                ),
                numbered(
                    41,
                    Some(LineMark::Added),
                    vec![Run::plain("    self.world.save()?;")],
                ),
                Line::default(),
            ],
            ..Sheet::default()
        },
        Sheet {
            id: "build".into(),
            title: "What broke".into(),
            lines: vec![
                Line::plain("$ cargo test"),
                Line {
                    mark: Some(LineMark::Bad),
                    ..Line::plain("a_full_disk_is_told ... FAILED")
                },
            ],
            ..Sheet::default()
        },
        Sheet {
            id: "log".into(),
            title: "Game log".into(),
            ..Sheet::default()
        },
    ]
}

#[test]
fn golden_a_page_with_lines() {
    let page = SetPanelRequest {
        content: vec![WidgetNode::Lines { sheets: sheets() }],
        fresh_for: None,
    };
    let written = serde_json::to_value(&page).unwrap();
    let read: SetPanelRequest = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(read, page);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/panel_lines.json");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let text = serde_json::to_string_pretty(&written).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
    }
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(written, golden);
}

/// Two hundred short lines have to fit on a page.
#[test]
fn a_line_with_nothing_but_words_is_a_string() {
    let written = |line: Line| serde_json::to_value(line).unwrap();
    assert_eq!(written(Line::plain("Saved the world")), "Saved the world");
    assert_eq!(written(Line::default()), "");
    let red = Line {
        text: vec![Run::inked("ERROR", Ink::Red), Run::plain(" Stopped")],
        ..Line::default()
    };
    assert_eq!(
        written(red),
        json!({ "text": [["ERROR", "red"], " Stopped"] })
    );
}

fn shown(sheets: Value) -> Vec<WidgetNode> {
    let page = json!({
        "type": "page", "rev": 1, "content": [{ "type": "lines", "sheets": sheets }],
        "changed_at": "2026-12-25T20:40:00Z", "sent_at": "2026-12-25T20:41:00Z"
    });
    match serde_json::from_value(page).unwrap() {
        PanelAnswer::Page { content, .. } => content,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_newer_servers_ink_and_mark_leave_the_words() {
    let line = json!({ "text": [["gold", "gold"]], "n": 3, "mark": "moved", "fold": true });
    let content = shown(json!([{ "id": "a", "title": "A", "lines": [line, "next"] }]));
    let [WidgetNode::Lines { sheets }] = &content[..] else {
        panic!("still lines: {content:?}")
    };
    let line = &sheets[0].lines[0];
    assert_eq!((line.words(), line.n), ("gold".to_owned(), Some(3)));
    assert_eq!(line.mark, Some(LineMark::Unknown));
    assert_eq!(line.text[0].ink, Some(Ink::Unknown));
    assert_eq!(sheets[0].lines[1], Line::plain("next"));
}

/// An app has to know a sheet that comes live from one that's empty.
#[test]
fn a_live_sheet_says_so() {
    let content = shown(json!([{ "id": "a", "title": "A", "live": true }]));
    let [WidgetNode::Lines { sheets }] = &content[..] else {
        panic!("still lines: {content:?}")
    };
    assert!(sheets[0].live && sheets[0].lines.is_empty());
}

#[test]
fn lines_that_cant_be_read_cost_only_their_block() {
    let content = shown(json!([{ "id": "a", "title": "A", "lines": [7] }]));
    assert!(
        matches!(content[..], [WidgetNode::Unknown(_)]),
        "{content:?}"
    );
}

#[test]
fn both_sides_name_the_feature() {
    assert_eq!(LINES, "lines.v1");
    assert!(FEATURES.contains(&LINES));
    assert!(app_features().contains(&LINES));
}

fn mended(line: Line) -> (String, Vec<LineMended>) {
    let (line, done) = line.mended();
    assert_eq!(
        line.clone().mended(),
        (line.clone(), Vec::new()),
        "once is enough"
    );
    (line.words(), done)
}

#[test]
fn a_line_is_mended_into_one_that_can_be_shown() {
    let plain = |text: &str| mended(Line::plain(text));
    let fine = |text: &str| (text.to_owned(), Vec::new());
    assert_eq!(plain("  let a = 1;"), fine("  let a = 1;"));
    assert_eq!(plain("read from a file  \r\n"), fine("read from a file"));
    assert_eq!(plain("   \n"), fine(""));
    assert_eq!(plain("a\tb\n"), fine("a   b"), "to the next stop");
    assert_eq!(plain("\tfour\t|"), fine("    four    |"));
    assert_eq!(
        plain("10 %\r20 %\r\n30 %"),
        ("10 % 20 % 30 %".to_owned(), vec![LineMended::OneLine])
    );
}

/// In code, taking such a character out would hide what it does.
#[test]
fn what_nobody_can_see_is_written_out() {
    let hidden = |text: &str| mended(Line::plain(text));
    let said = vec![LineMended::Hidden];
    assert_eq!(
        hidden("if admin\u{202e} {"),
        ("if admin‹U+202E› {".to_owned(), said.clone())
    );
    assert_eq!(
        hidden("a\u{200b}b"),
        ("a‹U+200B›b".to_owned(), said.clone())
    );
    assert_eq!(
        hidden("\u{1b}[31mred"),
        ("‹U+001B›[31mred".to_owned(), said)
    );
    assert_eq!(
        hidden("👨\u{200d}👩"),
        ("👨\u{200d}👩".to_owned(), Vec::new())
    );
}

/// Marks that only change how their neighbour looks draw nothing by themselves, and a row of
/// them holds words that are copied with the line.
#[test]
fn marks_that_draw_nothing_are_written_out_too() {
    let hidden = |text: &str| mended(Line::plain(text));
    let said = vec![LineMended::Hidden];
    assert_eq!(
        hidden("ok\u{fe01}\u{fe0f}"),
        ("ok‹U+FE01›‹U+FE0F›".to_owned(), said.clone())
    );
    assert_eq!(
        hidden("a\u{e0101}b\u{34f}c\u{180b}"),
        ("a‹U+E0101›b‹U+034F›c‹U+180B›".to_owned(), said.clone())
    );
    assert_eq!(
        hidden("name\u{3164}\u{115f} = 1"),
        ("name‹U+3164›‹U+115F› = 1".to_owned(), said.clone())
    );
    assert_eq!(
        hidden("✔\u{fe0f}\u{fe0f} done"),
        ("✔\u{fe0f}‹U+FE0F› done".to_owned(), said),
        "one is the emoji's own, the next is nobody's"
    );
    assert_eq!(
        hidden("port = 1\u{fe0f}0"),
        ("port = 1‹U+FE0F›0".to_owned(), vec![LineMended::Hidden]),
        "a digit takes one only as a keycap"
    );
    assert_eq!(
        hidden("葛\u{e0100}\u{e0101}城"),
        (
            "葛\u{e0100}‹U+E0101›城".to_owned(),
            vec![LineMended::Hidden]
        )
    );
}

/// An emoji's selector right after it is how the emoji is spelled.
#[test]
fn an_emoji_keeps_its_own_selector() {
    let plain = |text: &str| mended(Line::plain(text));
    for line in [
        "✔\u{fe0f} 41 passed",
        "1\u{fe0f}\u{20e3} first",
        "☎\u{fe0e} call",
        "❤\u{fe0f}\u{200d}🔥",
        "🏳\u{fe0f}\u{200d}🌈 🕵🏽\u{200d}♂\u{fe0f} 👍🏽",
        "🇳🇴 🏴\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}",
    ] {
        assert_eq!(plain(line), (line.to_owned(), Vec::new()), "{line:?}");
    }
}

/// Marks and joiners that a script is written with are its spelling.
#[test]
fn words_in_any_script_stay_as_written() {
    let plain = |text: &str| mended(Line::plain(text));
    for line in [
        "blåbærsyltetøy e\u{301} ελληνικά кириллица",
        "می\u{200c}خواهم שָׁלוֹם العربية",
        "क्\u{200c}ष हिन्दी ไทย ខ្មែរ தமிழ்",
        "한국어 \u{1112}\u{1161}\u{11ab} ひらがな 中文",
        "葛\u{e0100}城市 辻\u{e0101}さん 今\u{fe00}",
        "ᠮᠣᠩᠭᠣᠯ ᠪ\u{1822}\u{180b}",
    ] {
        assert_eq!(plain(line), (line.to_owned(), Vec::new()), "{line:?}");
    }
}

#[test]
fn a_long_line_is_cut_wherever_its_colours_are() {
    let long = |text: Vec<Run>| {
        Line {
            text,
            ..Line::default()
        }
        .mended()
    };
    let (line, done) = long(vec![Run::plain("x".repeat(LINE_CHARS))]);
    assert_eq!((line.chars(), done), (LINE_CHARS, Vec::new()));
    for first in [1, 200, LINE_CHARS - 2, LINE_CHARS - 1, LINE_CHARS, 500] {
        let (line, done) = long(vec![
            Run::inked("x".repeat(first), Ink::Red),
            Run::plain("👨\u{200d}👩".repeat(200)),
        ]);
        assert!(line.chars() <= LINE_CHARS, "{first}");
        assert!(line.words().ends_with('…'), "{first}");
        assert_eq!(done, [LineMended::TooLong], "{first}");
        assert_eq!(line.clone().mended().1, [], "{first}");
    }
}

#[test]
fn runs_of_one_colour_are_one() {
    let line = Line {
        text: vec![
            Run::plain("a"),
            Run::plain(""),
            Run::plain("b"),
            Run::inked("c", Ink::Red),
            Run::inked(" ", Ink::Soft),
        ],
        ..Line::default()
    };
    let (line, _) = line.mended();
    assert_eq!(line.text, [Run::plain("ab"), Run::inked("c", Ink::Red)]);
}
