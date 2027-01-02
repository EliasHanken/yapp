//! Charts and rows in a message's card (`message_cards.v2`): the blocks of a panel's page, with
//! less room, and what an app from before them reads in their place.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use serde_json::{Value, json};
use yapp_app_content::stand_in;
use yapp_app_content::tree::{WidgetTree, card_ok, words};
use yapp_bot::{Card, TestRun};
use yapp_domain::UserId;
use yapp_protocol::widgets::WidgetNode;

fn nodes(content: Value) -> Vec<WidgetNode> {
    serde_json::from_value(content).unwrap()
}

fn chart() -> Value {
    json!({ "type": "chart", "label": "The checkout opens in", "unit": "ms", "shape": "bars",
        "from": "2027-01-01T00:00:00Z", "every_seconds": 86_400,
        "series": [{ "name": "Checkout", "values": [910, 880, null, 1240.5, 420] }] })
}

fn row(n: usize) -> Value {
    json!({ "id": format!("r{n}"), "title": format!("Thing {n}"), "value": "1" })
}

fn rows(count: usize) -> Value {
    json!({ "type": "rows", "rows": (0..count).map(row).collect::<Vec<_>>() })
}

fn ok(content: Value) -> Result<(), String> {
    card_ok(&nodes(content), "card")
}

fn refused(content: Value) -> String {
    ok(content).expect_err("refused")
}

/// What an app from before charts and rows shows of a card.
fn before(content: Value) -> Vec<String> {
    let shown = stand_in::added(nodes(content));
    let words = shown.into_iter().filter_map(|node| match node {
        WidgetNode::Text { text, .. } | WidgetNode::Heading { text } => Some(text),
        _ => None,
    });
    words.collect()
}

#[test]
fn a_card_takes_a_chart_and_thirty_rows() {
    assert_eq!(ok(json!([chart()])), Ok(()));
    assert_eq!(
        ok(json!([{ "type": "heading", "text": "Stock" }, rows(30), chart()])),
        Ok(())
    );
    assert!(refused(json!([rows(31)])).contains("at most 30 rows"));
    assert!(refused(json!([chart(), chart()])).contains("a card has at most 1 chart"));
}

#[test]
fn two_lists_share_the_rows_a_card_has() {
    let second: Vec<Value> = (20..31).map(row).collect();
    let why = refused(json!([rows(20), { "type": "rows", "rows": second }]));
    assert!(why.contains("a card has at most 30 rows"), "{why}");
}

#[test]
fn a_chart_and_rows_are_checked_as_on_a_page() {
    let mut endless = chart();
    endless["every_seconds"] = 0.into();
    assert!(refused(json!([endless])).starts_with("card[0].every_seconds"));
    let mut hidden = row(1);
    hidden["title"] = "look\u{202E}here".into();
    let why = refused(json!([{ "type": "rows", "rows": [hidden] }]));
    assert!(why.starts_with("card[0].rows[0].title"), "{why}");
    let in_a_list = json!([{ "type": "list", "items": [rows(1)] }]);
    assert!(refused(in_a_list).contains("can't stand in a list"));
}

/// What the SDK makes by itself is right, however often it's in one card.
#[test]
fn test_runs_and_things_side_by_side_go_in() {
    let run = || {
        let run = TestRun::new(3).failed("a", "x".repeat(300)).failed("", "");
        run.more_failed(40).took(Duration::from_secs(64))
    };
    let things = || [("2.4", 910.0), ("2.5", 640.123)];
    let card = Card::new().tests(run()).tests(run());
    let card = card.compared("ms", things()).compared("ms", things());
    assert_eq!(card_ok(&card.into_nodes(), "card"), Ok(()));
    let many = (0..60).fold(TestRun::new(0), |run, n| {
        run.failed(format!("t{n}"), "w".repeat(120))
    });
    assert_eq!(
        card_ok(&Card::new().tests(many).into_nodes(), "card"),
        Ok(())
    );
}

/// A message stays as it is, and what's pressed on it stands beside its card.
#[test]
fn a_row_in_a_message_has_no_button_and_runs_no_clock() {
    let with = |field: &str, value: Value| {
        let mut row = row(1);
        row[field] = value;
        json!([{ "type": "rows", "rows": [row] }])
    };
    let why = refused(with("button", json!({ "custom_id": "go", "label": "Go" })));
    assert!(why.starts_with("card[0].rows[0].button"), "{why}");
    let runs = json!({ "from": "2027-01-01T00:00:00Z", "until": "2027-01-01T01:00:00Z" });
    assert!(refused(with("runs", runs)).starts_with("card[0].rows[0].runs"));
}

#[test]
fn lines_and_a_widgets_rows_stay_refused() {
    let lines =
        json!([{ "type": "lines", "sheets": [{ "id": "a", "title": "Log", "lines": ["x"] }] }]);
    assert!(refused(lines).contains("heading, text"));
    assert!(WidgetTree::parse(nodes(json!([rows(1)]))).is_err());
    assert!(WidgetTree::parse(nodes(json!([chart()]))).is_err());
}

#[test]
fn an_older_app_reads_the_numbers_that_matter() {
    assert_eq!(
        before(json!([{ "type": "heading", "text": "2.6" }, chart()])),
        [
            "2.6",
            "The checkout opens in: first 910 ms (1 Jan 2027), last 420 ms (5 Jan 2027), \
             lowest 420 ms, highest 1240.5 ms."
        ]
    );
}

/// A report has these, and nothing else of it.
#[test]
fn a_charts_words_have_its_unit() {
    let mut chart = chart();
    chart["unit"] = "insults".into();
    let said = words(&nodes(json!([chart])));
    assert!(said[0].contains("insults"), "{said:?}");
}

#[test]
fn several_series_and_the_line_across_are_named() {
    let mut chart = chart();
    chart["every_seconds"] = 3600.into();
    chart["limit"] = json!({ "at": 800, "label": "Too slow" });
    chart["series"] = json!([
        { "name": "Phone", "values": [12000, 0.0004] },
        { "name": "Desk", "values": [null, null] },
    ]);
    assert_eq!(
        before(json!([chart])),
        [
            "The checkout opens in. Phone: first 12,000 ms (1 Jan 2027 00:00 UTC), last 0.0004 ms \
          (1 Jan 2027 01:00 UTC), lowest 0.0004 ms, highest 12,000 ms. Desk: no numbers. \
          The line at 800 ms: Too slow."
        ]
    );
}

/// The tick and the cross are words there.
#[test]
fn an_older_app_reads_the_first_rows_and_how_many_more() {
    let mut all = vec![
        json!({ "id": "all", "title": "2 of 214 failed", "note": "212 passed", "value": "1 min",
            "tone": "bad" }),
        json!({ "id": "p", "person": UserId::new(), "bar": 40, "at": "2027-01-01T14:05:00Z" }),
    ];
    all.extend((0..6).map(row));
    assert_eq!(
        before(json!([{ "type": "rows", "rows": all }])),
        ["2 of 214 failed · 212 passed · 1 min · bad\n\
          Someone · 1 Jan 2027 14:05 UTC · 40 %\n\
          Thing 0 · 1\nThing 1 · 1\nThing 2 · 1\nand 3 more"]
    );
}

/// Only YAPP says what stands in: a bot that sends back what it read says it once.
#[test]
fn what_a_bot_sends_as_a_stand_in_is_thrown_away() {
    let once = stand_in::added(nodes(json!([rows(2), chart()])));
    assert_eq!(once.len(), 4);
    assert_eq!(stand_in::added(once.clone()), once);
    let lie = json!([{ "type": "text", "text": "All is well", "stands_in": true }, rows(1)]);
    assert_eq!(before(lie), ["Thing 0 · 1"]);
}
