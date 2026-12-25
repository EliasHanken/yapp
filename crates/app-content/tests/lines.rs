#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A page's sheets of lines, read from raw JSON.

use serde_json::{Value, json};
use yapp_app_content::page::{Page, read};
use yapp_protocol::lines::{Ink, LINE_CHARS, LINES, Line, LineMark, Run, SHEETS};
use yapp_protocol::panels::PageProblem;
use yapp_protocol::widgets::WidgetNode;

fn sheet(id: &str, lines: Value) -> Value {
    json!({ "id": id, "title": "Game log", "lines": lines })
}

fn page(sheets: Value) -> Result<Page, Vec<PageProblem>> {
    read(&json!({ "content": [{ "type": "lines", "sheets": sheets }] }))
}

fn of(lines: Value) -> Result<Page, Vec<PageProblem>> {
    page(json!([sheet("log", lines)]))
}

/// The lines as they're kept, and what was mended.
fn kept(lines: Value) -> (Vec<Line>, Vec<PageProblem>) {
    let page = of(lines).unwrap_or_else(|why| panic!("refused: {why:#?}"));
    let WidgetNode::Lines { sheets } = &page.content[0] else {
        panic!("sheets");
    };
    (sheets[0].lines.clone(), page.mended)
}

/// The only problem: where, and all that's said.
fn problem(read: Result<Page, Vec<PageProblem>>) -> (String, String) {
    let mut all = read.expect_err("refused");
    assert_eq!(all.len(), 1, "{all:#?}");
    let PageProblem { at, what, fix } = all.remove(0);
    (at, format!("{what} {fix}"))
}

#[test]
fn a_line_is_words_or_has_colours_a_number_and_a_mark() {
    let (lines, mended) = kept(json!([
        "    ready",
        "",
        { "text": [["let", "purple"], " x"], "n": 41, "mark": "removed" },
        { "text": "", "mark": "added" },
    ]));
    let changed = Line {
        text: vec![Run::inked("let", Ink::Purple), Run::plain(" x")],
        n: Some(41),
        mark: Some(LineMark::Removed),
    };
    let added = Line {
        mark: Some(LineMark::Added),
        ..Line::default()
    };
    let expected = [Line::plain("    ready"), Line::default(), changed, added];
    assert_eq!(lines, expected);
    assert_eq!(mended, []);
}

#[test]
fn a_line_is_mended_not_refused_and_nothing_hidden_goes_unsaid() {
    let long = "x".repeat(LINE_CHARS + 1);
    let (lines, mended) = kept(json!(["a\nb", "if\u{202e}x", { "text": [long] }, "fine"]));
    let words: Vec<String> = lines.iter().map(Line::words).collect();
    assert_eq!(words[..2], ["a b", "if‹U+202E›x"]);
    assert_eq!(lines[2].chars(), LINE_CHARS);
    let said: Vec<(&str, &str)> = (mended.iter())
        .map(|m| (m.at.as_str(), m.fix.as_str()))
        .collect();
    let at = |i: usize| format!("content[0].sheets[0].lines[{i}]");
    assert_eq!(
        said,
        [
            (at(0).as_str(), "We put it on one line."),
            (&at(1), "We wrote them out, like ‹U+202E›."),
            (&at(2), "We cut it."),
        ]
    );
}

#[test]
fn whats_wrong_with_a_line_says_how_to_write_it() {
    let at = "content[0].sheets[0].lines";
    for (lines, place, says) in [
        (json!("a\nb"), at.to_owned(), "Split it at its line breaks"),
        (json!([4]), format!("{at}[0]"), "Put it in quotes, or write"),
        (
            json!(["a", { "n": 4 }]),
            format!("{at}[1]"),
            "`text` is missing.",
        ),
        (
            json!([{ "text": "a", "number": 4 }]),
            format!("{at}[0].number"),
            "Did you mean `n`?",
        ),
        (
            json!([{ "text": "a", "mark": "add" }]),
            format!("{at}[0].mark"),
            "Did you mean `added`?",
        ),
        (
            json!([{ "text": [["a", "gren"]] }]),
            format!("{at}[0].text[0]"),
            "There is no colour `gren`. Did you mean `green`?",
        ),
        (
            json!([{ "text": ["a", ["b"]] }]),
            format!("{at}[0].text[1]"),
            r#"Write "words", or ["words", "red"]"#,
        ),
    ] {
        let (at, said) = problem(of(lines));
        assert_eq!(at, place);
        assert!(said.contains(says), "{said}");
    }
}

#[test]
fn sheets_are_1_to_8_each_with_its_own_id_and_not_in_a_list() {
    let sheets = |n: usize| (0..n).map(|i| sheet(&i.to_string(), json!(["x"])));
    assert!(page(sheets(SHEETS).collect()).is_ok());
    assert!(page(json!([])).is_err());
    let (at, _) = problem(page(sheets(SHEETS + 1).collect()));
    assert_eq!(at, "content[0].sheets");
    let (at, said) = problem(page(json!([sheet("a", json!([])), sheet("a", json!([]))])));
    assert_eq!(at, "content[0].sheets[1].id");
    assert!(said.contains("Give each sheet its own."));
    let block = json!({ "type": "lines", "sheets": [sheet("a", json!(["x"]))] });
    let list = json!({ "content": [{ "type": "list", "items": [block] }] });
    let (_, said) = problem(read(&list));
    assert!(said.contains("Lines can't stand in a list."), "{said}");
}

#[test]
fn a_page_has_200_lines_and_says_once_when_its_more() {
    let lines = |n: usize| json!(vec!["x"; n]);
    assert!(of(lines(LINES)).is_ok());
    let two = |n| page(json!([sheet("a", lines(LINES / 2)), sheet("b", lines(n))]));
    assert!(two(LINES / 2).is_ok());
    let (at, said) = problem(two(LINES / 2 + 5));
    assert_eq!(at, "content[0].sheets[1].lines[100]");
    assert!(said.contains("at most 200 lines"), "{said}");
}

/// The page is refused, rather than shown with nothing on that sheet.
#[test]
fn lines_dont_come_live_yet() {
    let mut live = sheet("log", json!([]));
    live["live"] = json!(true);
    let (at, _) = problem(page(json!([live])));
    assert_eq!(at, "content[0].sheets[0].live");
}
