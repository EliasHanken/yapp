#![allow(clippy::unwrap_used, clippy::expect_used)]

//! A panel's page, read from raw JSON: every limit at its edge, all that's wrong at once,
//! and words mended rather than refused.

use std::collections::BTreeSet;

use proptest::prelude::*;
use serde_json::{Value, json};
use yapp_app_content::blocks::{BLOCKS, Field, Holds, PAGE};
use yapp_app_content::page::{PAGE_BYTES, Page, read};
use yapp_app_content::tree::{
    MAX_PROBLEMS, PEOPLE, ROWS, SHORT_CHARS, TEXT_CHARS, WidgetTree, card_ok,
};
use yapp_protocol::panels::{PageProblem, PanelRow, RowIcon, RowTone};
use yapp_protocol::widgets::WidgetNode;

fn page(content: Value) -> Result<Page, Vec<PageProblem>> {
    read(&json!({ "content": content }))
}

fn fine(content: Value) -> Page {
    page(content).unwrap_or_else(|why| panic!("refused: {why:#?}"))
}

fn problems(content: Value) -> Vec<PageProblem> {
    page(content).expect_err("refused")
}

/// Where the problems are.
fn places(problems: &[PageProblem]) -> Vec<&str> {
    problems.iter().map(|p| p.at.as_str()).collect()
}

/// The only problem.
fn problem(content: Value) -> PageProblem {
    let mut all = problems(content);
    assert_eq!(all.len(), 1, "{all:#?}");
    all.remove(0)
}

fn person(n: usize) -> String {
    format!("0193f000-0000-7000-8000-{n:012}")
}

fn rows(rows: Vec<Value>) -> Value {
    json!([{ "type": "rows", "rows": rows }])
}

fn example(block: &yapp_app_content::blocks::Block) -> Value {
    serde_json::from_str(block.example).unwrap()
}

// ---- The table ----

#[test]
fn the_table_has_every_kind_of_block() {
    let table: BTreeSet<&str> = BLOCKS.iter().map(|b| b.kind).collect();
    let wire: BTreeSet<&str> = WidgetNode::KINDS.iter().copied().collect();
    assert_eq!(table, wire);
    assert_eq!(table.len(), BLOCKS.len(), "each once");
}

/// Each example passes, uses every field of the table, and comes out as the wire writes it:
/// so the table has no field the wire doesn't know.
#[test]
fn every_example_passes_and_uses_every_field() {
    for block in BLOCKS {
        let from = example(block);
        let page = fine(json!([from]));
        assert_eq!(page.mended, [], "{}", block.kind);
        assert_eq!(serde_json::to_value(&page.content).unwrap(), json!([from]));
        all_used(&from, block.fields, block.kind);
    }
}

/// `from` has each of `fields`, in one of its things at least where there are many.
fn all_used(from: &Value, fields: &[Field], at: &str) {
    // What nobody is told of yet isn't in an example either.
    for field in fields.iter().filter(|field| !field.unsaid) {
        let at = format!("{at}.{}", field.name);
        let value = &from[field.name];
        assert!(!value.is_null(), "{at} isn't in the example");
        match field.holds {
            Holds::Each(fields) | Holds::Lines(fields) => all_used(&value[0], fields, &at),
            Holds::One(fields) => all_used(value, fields, &at),
            _ => {}
        }
    }
}

/// A field that's new on the wire's row has to be in the table too.
#[test]
fn the_table_has_every_field_of_a_row() {
    let rows_block = BLOCKS.iter().find(|b| b.kind == "rows").unwrap();
    let full: PanelRow = serde_json::from_value(example(rows_block)["rows"][0].clone()).unwrap();
    // Names every field: a new one stops this from compiling until the example has it.
    let PanelRow {
        id: _,
        lead: Some(_),
        icon: Some(_),
        person: Some(_),
        title: Some(_),
        note: Some(_),
        value: Some(_),
        value_note: Some(_),
        at: Some(_),
        tone: Some(_),
        bar: Some(_),
        runs: Some(_),
        button: Some(_),
    } = full
    else {
        panic!("the example's first row has every field")
    };
}

#[test]
fn every_word_of_the_table_is_one_the_wire_knows() {
    for word in RowTone::WORDS {
        let tone: RowTone = serde_json::from_value(json!(word)).unwrap();
        assert_ne!(tone, RowTone::Unknown, "{word}");
    }
    for word in RowIcon::WORDS {
        let icon: RowIcon = serde_json::from_value(json!(word)).unwrap();
        assert_ne!(icon, RowIcon::Unknown, "{word}");
    }
}

/// What people call something elsewhere never points at two things, or away from a name we have.
#[test]
fn other_names_are_clear() {
    fn clear(names: Vec<(&str, &[&str])>, at: &str) {
        let ours: BTreeSet<&str> = names.iter().map(|(name, _)| *name).collect();
        let mut seen = BTreeSet::new();
        for (name, also) in names {
            for word in also {
                assert!(!ours.contains(word), "{at}.{name}: `{word}` is ours");
                assert!(seen.insert(*word), "{at}.{name}: `{word}` is there twice");
            }
        }
    }
    fn fields(all: &[Field], at: &str) {
        clear(all.iter().map(|f| (f.name, f.also)).collect(), at);
        for field in all {
            if let Holds::Each(inner) | Holds::One(inner) | Holds::Lines(inner) = field.holds {
                fields(inner, &format!("{at}.{}", field.name));
            }
        }
    }
    clear(BLOCKS.iter().map(|b| (b.kind, b.also)).collect(), "blocks");
    fields(PAGE, "page");
    for block in BLOCKS {
        fields(block.fields, block.kind);
    }
}

// ---- What runs by itself ----

fn running(from: &str, until: &str) -> Value {
    let runs = json!({ "from": from, "until": until });
    rows(vec![
        json!({ "id": "print", "title": "The wing", "bar": 40, "runs": runs }),
    ])
}

#[test]
fn what_runs_ends_after_it_began_and_within_a_year() {
    let from = "2026-12-24T14:00:00Z";
    for until in ["2026-12-24T14:00:01Z", "2027-12-24T14:00:00Z"] {
        fine(running(from, until));
    }
    // The same moment, in two zones.
    for until in ["2026-12-24T13:00:00Z", "2026-12-24T15:00:00+01:00"] {
        let told = problem(running(from, until));
        assert_eq!(told.at, "content[0].rows[0].runs.until", "{until}");
        assert_eq!(told.what, "This doesn't end after it begins.");
    }
    let told = problem(running(from, "2027-12-24T14:00:01Z"));
    assert_eq!(told.at, "content[0].rows[0].runs.until");
    assert_eq!(told.what, "This goes on for more than a year.");
    let told = problems(running("1999-01-01T00:00:00Z", "1999-01-02T00:00:00Z"));
    let runs = "content[0].rows[0].runs";
    assert_eq!(
        places(&told),
        [format!("{runs}.from"), format!("{runs}.until")]
    );
}

#[test]
fn half_of_what_runs_is_told_and_other_names_are_known() {
    let told = problem(rows(vec![json!({
        "id": "print", "title": "The wing", "runs": { "from": "2026-12-24T14:00:00Z" }
    })]));
    assert_eq!(told.what, "`until` is missing.");
    let told = problem(rows(vec![json!({
        "id": "print", "title": "The wing",
        "runs": { "from": "2026-12-24T14:00:00Z", "end": "2026-12-24T18:30:00Z" }
    })]));
    assert_eq!(told.fix, "Did you mean `until`?");
}

// ---- What to change ----

/// A good chart with `more` in it.
fn chart(more: Value) -> Value {
    let mut chart = json!({
        "type": "chart", "label": "Soil", "from": "2026-12-24T17:00:00Z", "every_seconds": 300,
        "series": [{ "name": "Bed 1", "values": [41, 44.5, null] }],
    });
    for (field, value) in more.as_object().unwrap() {
        chart[field] = value.clone();
    }
    json!([chart])
}

#[test]
fn a_charts_numbers_are_kept_as_they_came_and_a_gap_stays_a_gap() {
    let page = fine(chart(
        json!({ "limit": { "at": 30.25, "label": "Too dry" } }),
    ));
    let stored = serde_json::to_string(&page.content).unwrap();
    assert!(stored.contains("[41,44.5,null]"), "{stored}");
    assert!(stored.contains(r#""at":30.25"#), "{stored}");
}

#[test]
fn whats_wrong_with_a_chart_is_told_where_it_is() {
    let series = |values: Value| json!({ "series": [{ "name": "A", "values": values }] });
    let one = |values: Value| json!({ "name": "A", "values": values });
    for (more, at, fix) in [
        (
            series(json!([1, "2"])),
            "series[0].values[1]",
            "without quotes",
        ),
        (
            series(json!([1, true])),
            "series[0].values[1]",
            "like 3 or 4.5",
        ),
        (series(json!([1])), "series[0].values", "Send 2 at least"),
        (
            series(json!(vec![1; 121])),
            "series[0].values",
            "longer steps",
        ),
        (
            series(json!([1, 1e13])),
            "series[0].values[1]",
            "larger unit",
        ),
        (series(json!([1, 1e-301])), "series[0].values[1]", "Send 0"),
        (json!({ "low": -5e-324 }), "low", "Send 0"),
        (
            json!({ "limit": { "at": 5e-324, "label": "x" } }),
            "limit.at",
            "Send 0",
        ),
        (json!({ "series": [] }), "series", "Show 1 to 3"),
        (
            json!({ "series": vec![one(json!([1, 2])); 4] }),
            "series",
            "another chart",
        ),
        (
            json!({ "series": [one(json!([1, 2, 3])), one(json!([1, 2]))] }),
            "series[1].values",
            "null where there's none",
        ),
        (json!({ "low": 5, "high": 5 }), "high", "over `low`"),
        (json!({ "low": "0" }), "low", "without quotes"),
        (
            json!({ "limit": { "at": -1e13, "label": "x" } }),
            "limit.at",
            "larger unit",
        ),
        (
            json!({ "every_seconds": 0 }),
            "every_seconds",
            "one that is",
        ),
        (json!({ "shape": "bar" }), "shape", "`bars`"),
        (json!({ "min": 0 }), "min", "`low`"),
        (json!({ "colour": "red" }), "colour", "What fits here"),
        (
            json!({ "from": "2199-12-31T00:00:00Z", "every_seconds": 86_400 }),
            "every_seconds",
            "2000 to 2199",
        ),
    ] {
        let told = problem(chart(more.clone()));
        assert_eq!(told.at, format!("content[0].{at}"), "{more}");
        assert!(told.fix.contains(fix), "{more}: {}", told.fix);
    }
    let three = |values: Value| json!({ "series": vec![one(values); 3] });
    fine(chart(three(json!(vec![1; 120]))));
    fine(chart(three(json!([null, null]))));
    fine(chart(three(json!([0, -0.0, 1e-300, -1e-300]))));
}

#[test]
fn a_page_holds_eight_charts() {
    let charts = |n: usize| Value::Array(vec![chart(json!({}))[0].clone(); n]);
    fine(charts(8));
    // Told once, where it begins. One that can't stand where it is counts too.
    let list = json!({ "type": "list", "items": chart(json!({})) });
    for mut many in [charts(10), charts(9)] {
        many.as_array_mut().unwrap().insert(2, list.clone());
        let told = problems(many);
        assert_eq!(places(&told), ["content[2].items[0]", "content[8]"]);
        assert_eq!(
            told[1].what,
            "From here on it's too much: a page has at most 8 charts."
        );
        assert!(told[1].fix.contains("several series"), "{}", told[1].fix);
    }
}

#[test]
fn a_page_and_a_card_hold_a_chart_themselves_and_a_widget_none() {
    let list = json!([{ "type": "list", "items": chart(json!({})) }]);
    let told = problem(list);
    assert_eq!(
        (told.at.as_str(), told.what.as_str()),
        ("content[0].items[0]", "A chart can't stand in a list.")
    );
    let chart: Vec<WidgetNode> = serde_json::from_value(chart(json!({}))).unwrap();
    assert_eq!(card_ok(&chart, "card"), Ok(()));
    assert!(WidgetTree::parse(chart).is_err());
}

#[test]
fn an_unknown_field_says_which_was_meant() {
    let row = |field: &str| {
        let mut row = json!({ "id": "a", "title": "Pitch" });
        row[field] = json!("good");
        problem(
            json!([{ "type": "divider" }, { "type": "divider" }, { "type": "rows", "rows": [row] }]),
        )
    };
    let told = row("colour");
    assert_eq!(told.at, "content[2].rows[0].colour");
    assert_eq!(told.what, "There is no field `colour` here.");
    assert_eq!(told.fix, "Did you mean `tone`?");
    assert_eq!(row("tome").fix, "Did you mean `tone`?", "a typo");
    assert!(
        row("sparkline")
            .fix
            .starts_with("Take it out. What fits here: id, lead,")
    );
    let told = problem(json!([{ "type": "divider", "thick": true }]));
    assert_eq!(told.fix, "Take it out.");
}

#[test]
fn an_unknown_block_says_which_was_meant() {
    let told = problem(json!([{ "type": "table", "rows": [] }]));
    assert_eq!(
        (told.at.as_str(), told.fix.as_str()),
        ("content[0].type", "Did you mean `rows`?")
    );
    assert_eq!(told.what, "There is no block `table`.");
    assert!(
        problem(json!([{ "type": "hologram" }]))
            .fix
            .starts_with("Use one of these: heading,")
    );
    assert_eq!(
        problem(json!([{ "text": "Hi" }])).what,
        "This block doesn't say its `type`."
    );
    assert_eq!(problem(json!(["Hi"])).what, "This isn't a block.");
}

#[test]
fn a_missing_field_is_told_once_also_when_it_has_another_name() {
    let told = problem(json!([{ "type": "heading" }]));
    assert_eq!(
        (told.at.as_str(), told.what.as_str()),
        ("content[0]", "`text` is missing.")
    );
    assert_eq!(
        problem(json!([{ "type": "heading", "text": null }])).what,
        "`text` is missing."
    );
    let told = problem(json!([{ "type": "heading", "title": "Thursday" }]));
    assert_eq!(told.fix, "Did you mean `text`?");
    let told = problem(rows(vec![json!({ "id": "a", "name": "Pitch" })]));
    assert_eq!(told.fix, "Did you mean `title`?");
}

#[test]
fn a_wrong_type_says_how_to_write_it() {
    for (field, value, fix) in [
        ("value", json!(14), "Put it in quotes."),
        ("id", json!(3), "Put it in quotes."),
        ("bar", json!("75"), "Write a number, without quotes."),
        ("bar", json!(33.3), "Round it."),
        ("bar", json!(101), "Use one that is."),
        ("bar", json!(-1), "Use one that is."),
        ("tone", json!("Good!"), "Did you mean `good`?"),
        (
            "person",
            json!("ada"),
            "Use the id as you got it from us, not their name.",
        ),
    ] {
        let mut row = json!({ "id": "a", "title": "Pitch" });
        row[field] = value;
        let told = problem(rows(vec![row]));
        assert_eq!(
            (told.at, told.fix.as_str()),
            (format!("content[0].rows[0].{field}"), fix)
        );
    }
    let at = |at: Value| json!([{ "type": "time", "at": at }]);
    for bad in [
        json!("18:00"),
        json!("2026-12-24"),
        json!("2026-12-24T18:00:00"),
        json!(1),
    ] {
        assert!(problem(at(bad)).fix.contains("2026-12-24T18:00:00Z"));
    }
    fine(at(json!("2026-12-24T19:00:00+01:00")));
    let told = problem(json!([{ "type": "people", "ids": [person(1), "bo"] }]));
    assert_eq!(told.at, "content[0].ids[1]");
    assert_eq!(
        problem(json!([{ "type": "list", "items": {} }])).what,
        "This isn't a list."
    );
    assert_eq!(problem(rows(vec![json!("a")])).at, "content[0].rows[0]");
}

#[test]
fn all_thats_wrong_is_told_at_once_with_its_place() {
    let told = problems(json!([
        { "type": "heading", "text": 1 },
        { "type": "rows", "rows": [{ "id": "a b", "title": "A" }, { "id": "c" }] },
        { "type": "button", "custom_id": "in", "label": "In", "stile": "primary" },
        { "type": "list", "items": [{ "type": "hologram" }, { "type": "progress", "value": 3, "max": 2 }] },
        { "type": "time", "at": "1999-01-01T00:00:00Z" }
    ]));
    let places = places(&told);
    assert_eq!(
        places,
        [
            "content[0].text",
            "content[1].rows[0].id",
            "content[1].rows[1]",
            "content[2].stile",
            "content[3].items[0].type",
            "content[3].items[1]",
            "content[4].at",
        ]
    );
    assert!(told.iter().all(|p| !p.what.is_empty() && !p.fix.is_empty()));
}

/// What can't be read of one row or block says nothing about the others.
#[test]
fn a_bad_row_doesnt_hide_whats_wrong_with_the_others() {
    let told = problems(json!([
        { "type": "rows", "rows": [
            { "id": "a", "title": "A", "bar": "full" },
            { "id": "b" },
            "c",
            { "title": "D" },
            { "id": "e e", "title": "E" }
        ] },
        { "type": "key_value", "rows": [{ "key": 1, "value": "x" }, { "key": "K" }] },
        { "type": "progress", "value": 2, "max": 1 }
    ]));
    assert_eq!(
        places(&told),
        [
            "content[0].rows[0].bar",
            "content[0].rows[1]",
            "content[0].rows[2]",
            "content[0].rows[3]",
            "content[0].rows[4].id",
            "content[1].rows[0].key",
            "content[1].rows[1]",
            "content[2]",
        ]
    );
}

#[test]
fn at_most_twenty_problems_are_told() {
    let bad = vec![json!({ "type": "hologram" }); 60];
    assert_eq!(problems(json!(bad)).len(), MAX_PROBLEMS);
    let bad = vec![json!({ "type": "progress", "value": 2, "max": 1 }); 60];
    assert_eq!(problems(json!(bad)).len(), MAX_PROBLEMS);
}

#[test]
fn the_page_around_the_blocks_is_checked_too() {
    let fresh = |v: Value| read(&json!({ "content": [], "fresh_for": v }));
    assert_eq!(fresh(json!(60)).unwrap().fresh_for, Some(60));
    assert_eq!(fresh(json!(604_800)).unwrap().fresh_for, Some(604_800));
    assert_eq!(fresh(json!(null)).unwrap().fresh_for, None);
    for bad in [json!(59), json!(604_801), json!("180")] {
        assert_eq!(places(&fresh(bad).unwrap_err()), ["fresh_for"]);
    }
    let both = json!({ "content": [{ "type": "progress", "value": 2, "max": 1 }], "fresh_for": 1 });
    assert_eq!(
        places(&read(&both).unwrap_err()),
        ["fresh_for", "content[0]"]
    );
    let why = read(&json!({ "blocks": [] })).unwrap_err();
    assert_eq!(
        (why.len(), why[0].fix.as_str()),
        (1, "Did you mean `content`?")
    );
    assert_eq!(places(&read(&json!({})).unwrap_err()), ["content"]);
    assert_eq!(places(&read(&json!([])).unwrap_err()), ["content"]);
    assert_eq!(
        places(&read(&json!({ "content": "Hi" })).unwrap_err()),
        ["content"]
    );
}

/// A bot's own name for something comes back in the answer: short, and nothing hidden.
#[test]
fn names_told_back_are_short_and_hide_nothing() {
    let name = format!("a\u{202e}b\n`{}", "x".repeat(500));
    let told = problem(json!([{ "type": name }]));
    assert!(told.what.chars().count() < 70, "{}", told.what);
    assert!(!yapp_domain::has_hidden_characters(&told.what));
    let mut block = json!({ "type": "divider" });
    block[&name] = json!(1);
    let told = problem(json!([block]));
    assert!(told.at.chars().count() < 60, "{}", told.at);
    assert!(!yapp_domain::has_hidden_characters(&told.at));
}

// ---- Words are mended ----

#[test]
fn words_are_mended_and_told() {
    let long = "x".repeat(SHORT_CHARS + 1);
    let page = fine(json!([
        { "type": "heading", "text": "Thurs\u{200b}day" },
        { "type": "rows", "rows": [
            { "id": "a", "title": long, "note": "two\nlines", "value": "\u{feff}", "lead": "" }
        ] },
        { "type": "text", "text": "One\ntwo" }
    ]));
    let WidgetNode::Rows { rows } = &page.content[1] else {
        panic!("rows")
    };
    assert_eq!(
        rows[0].title.as_deref().unwrap().chars().count(),
        SHORT_CHARS
    );
    assert!(rows[0].title.as_deref().unwrap().ends_with('…'));
    assert_eq!(rows[0].note.as_deref(), Some("two lines"));
    assert_eq!(
        (rows[0].value.as_deref(), rows[0].lead.as_deref()),
        (None, None)
    );
    assert_eq!(
        places(&page.mended),
        [
            "content[0].text",
            "content[1].rows[0].title",
            "content[1].rows[0].note",
            "content[1].rows[0].value"
        ]
    );
    let heading = WidgetNode::Heading {
        text: "Thursday".into(),
    };
    assert_eq!(page.content[0], heading);
}

/// One empty name never turns off the page about everyone else.
#[test]
fn an_empty_heading_key_value_or_only_name_becomes_a_dash() {
    for empty in ["", "  ", "\u{200b}"] {
        let page = fine(json!([
            { "type": "heading", "text": empty },
            { "type": "key_value", "rows": [{ "key": empty, "value": empty }] },
            { "type": "rows", "rows": [
                { "id": "a", "title": empty },
                { "id": "b", "title": empty, "person": person(1) }
            ] }
        ]));
        let shown = serde_json::to_value(&page.content).unwrap();
        assert_eq!(
            shown,
            json!([
                { "type": "heading", "text": "–" },
                { "type": "key_value", "rows": [{ "key": "–", "value": "–" }] },
                { "type": "rows", "rows": [
                    { "id": "a", "title": "–" },
                    { "id": "b", "person": person(1) }
                ] }
            ])
        );
        let dashes: Vec<&str> = (page.mended.iter())
            .filter(|m| m.what == "This was empty.")
            .map(|m| m.at.as_str())
            .collect();
        assert_eq!(
            dashes,
            [
                "content[0].text",
                "content[1].rows[0].key",
                "content[1].rows[0].value",
                "content[2].rows[0].title"
            ]
        );
    }
}

/// A dash there would say less than nothing: a paragraph, or a button.
#[test]
fn other_needed_words_with_nothing_left_are_refused() {
    let told = problem(json!([{ "type": "text", "text": "\u{200b}" }]));
    assert_eq!(
        (told.at.as_str(), told.what.as_str()),
        ("content[0].text", "This is empty.")
    );
    let told = problem(json!([{ "type": "button", "custom_id": "in", "label": "" }]));
    assert_eq!(told.at, "content[0].label");
}

#[test]
fn the_bots_own_names_are_refused_not_mended() {
    for bad in ["", "a b", "é", "a\u{200b}", &"x".repeat(101)] {
        let told = problem(rows(vec![json!({ "id": bad, "title": "A" })]));
        assert_eq!(told.at, "content[0].rows[0].id", "{bad:?}");
        let button = json!([{ "type": "button", "custom_id": bad, "label": "In" }]);
        assert_eq!(problem(button).at, "content[0].custom_id", "{bad:?}");
    }
    fine(rows(vec![json!({ "id": "x".repeat(100), "title": "A" })]));
}

// ---- The page's limits ----

fn row(id: usize) -> Value {
    json!({ "id": format!("r{id}"), "title": "A" })
}

#[test]
fn rows_are_1_to_50_each_with_its_own_id() {
    fine(rows((0..ROWS).map(row).collect()));
    assert_eq!(
        problem(rows((0..=ROWS).map(row).collect())).at,
        "content[0].rows"
    );
    assert_eq!(problem(rows(Vec::new())).at, "content[0].rows");
    // Over the whole page, not only the block.
    let twice = json!([
        { "type": "rows", "rows": [row(1)] },
        { "type": "rows", "rows": [row(1)] }
    ]);
    assert_eq!(problem(twice).at, "content[1].rows[0].id");
}

#[test]
fn a_row_needs_a_title_or_a_person() {
    fine(rows(vec![json!({ "id": "a", "person": person(1) })]));
    fine(rows(vec![json!({ "id": "a", "title": "A" })]));
    let told = problem(rows(vec![json!({ "id": "a", "value": "14" })]));
    assert_eq!(told.fix, "Give it a `title` or a `person`.");
}

#[test]
fn a_page_has_150_nodes_and_says_so_once() {
    fine(json!(vec![json!({ "type": "divider" }); 150]));
    let told = problem(json!(vec![json!({ "type": "divider" }); 170]));
    assert_eq!(told.at, "content[150]");
    // Rows count one each, besides their block.
    let block = |b: usize| json!({ "type": "rows", "rows": (0..ROWS).map(|i| row(b * ROWS + i)).collect::<Vec<_>>() });
    let told = problem(json!([block(0), block(1), block(2)]));
    assert_eq!(told.at, "content[2].rows[47]");
}

#[test]
fn a_page_has_12000_characters() {
    let text = json!({ "type": "text", "text": "x".repeat(TEXT_CHARS) });
    fine(json!(vec![text.clone(); 12]));
    let mut much = vec![text; 12];
    much.push(json!({ "type": "text", "text": "x" }));
    assert_eq!(problem(json!(much)).at, "content[12]");
}

#[test]
fn a_page_has_15_buttons_besides_those_on_rows() {
    let button =
        |i: usize| json!({ "type": "button", "custom_id": format!("b{i}"), "label": "In" });
    let mut page: Vec<Value> = (0..15).map(button).collect();
    // Every row's may have the same name, one from outside too.
    let rows: Vec<Value> = (0..ROWS)
        .map(|i| {
            let mut row = row(i);
            row["button"] = json!({ "custom_id": "b0", "label": "In" });
            row
        })
        .collect();
    page.push(json!({ "type": "rows", "rows": rows }));
    fine(json!(page));
    page.insert(15, button(15));
    assert_eq!(problem(json!(page)).at, "content[15]");
    assert_eq!(
        problem(json!([button(1), button(1)])).at,
        "content[1].custom_id"
    );
}

#[test]
fn a_page_names_200_people_those_a_button_is_on_for_too() {
    let group = |from: usize| {
        let ids: Vec<String> = (from..from + PEOPLE).map(person).collect();
        json!({ "type": "people", "ids": ids })
    };
    let on: Vec<String> = (0..99).map(person).collect();
    let row = json!({
        "id": "a", "person": person(1), "button": { "custom_id": "in", "label": "In", "on": on }
    });
    let mut page = vec![
        group(0),
        group(50),
        json!({ "type": "rows", "rows": [row] }),
    ];
    fine(json!(page));
    page.push(json!({ "type": "people", "ids": [person(1)] }));
    assert_eq!(problem(json!(page)).at, "content[3]");
    let twice = json!({ "custom_id": "in", "label": "In", "on": [person(1), person(1)] });
    let told = problem(rows(vec![
        json!({ "id": "a", "title": "A", "button": twice }),
    ]));
    assert_eq!(told.at, "content[0].rows[0].button.on");
}

#[test]
fn a_page_weighs_24_kb_as_its_stored() {
    // Four bytes a character: under 12,000 characters, over 24 KB.
    let text = |chars: usize| json!({ "type": "text", "text": "🍕".repeat(chars) });
    let told = problem(json!(vec![text(1_000); 7]));
    assert_eq!(
        (told.at.as_str(), told.what.as_str()),
        ("content", "This page is 28 KB.")
    );
    let page = fine(json!(vec![text(1_000); 6]));
    assert!(serde_json::to_vec(&page.content).unwrap().len() <= PAGE_BYTES);
}

#[test]
fn lists_nest_two_deep_and_hold_no_rows() {
    let list = |inner: Value| json!({ "type": "list", "items": [inner] });
    let text = json!({ "type": "text", "text": "A" });
    fine(json!([list(list(text.clone()))]));
    assert_eq!(
        problem(json!([list(list(list(text)))])).at,
        "content[0].items[0].items[0].items"
    );
    let told = problem(json!([list(json!({ "type": "rows", "rows": [row(1)] }))]));
    assert_eq!(told.at, "content[0].items[0]");
}

// ---- Anything at all ----

fn any_json() -> impl Strategy<Value = Value> {
    let words = prop_oneof![
        any::<String>(),
        prop::sample::select(vec![
            "rows",
            "text",
            "list",
            "button",
            "good",
            "chart",
            "2026-12-24T18:00:00Z",
            "0193f000-0000-7000-8000-000000000001",
        ])
        .prop_map(str::to_owned),
    ];
    let names = prop::sample::select(vec![
        "type",
        "content",
        "rows",
        "items",
        "id",
        "text",
        "title",
        "button",
        "on",
        "at",
        "bar",
        "custom_id",
        "label",
        "fresh_for",
        "tone",
        "series",
        "values",
        "from",
        "every_seconds",
        "limit",
        "odd",
    ]);
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        words.prop_map(Value::from),
    ];
    leaf.prop_recursive(6, 64, 6, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
            prop::collection::btree_map(names.clone(), inner, 0..6).prop_map(|map| {
                Value::Object(map.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
            }),
        ]
    })
}

proptest! {
    /// Read or refused with a reason, never a panic; and what's read reads again as it is.
    #[test]
    fn any_json_is_read_or_refused_with_a_reason(body in any_json(), wrap in any::<bool>()) {
        let body = if wrap { json!({ "content": [body] }) } else { body };
        match read(&body) {
            Ok(page) => {
                let again = read(&json!({ "content": page.content })).expect("still fine");
                prop_assert_eq!(&again.content, &page.content);
                prop_assert_eq!(again.mended, vec![]);
            }
            Err(why) => prop_assert!((1..=MAX_PROBLEMS).contains(&why.len())),
        }
    }

    /// Whatever the words, a page is never refused for them unless nothing is left of a
    /// paragraph or a button.
    #[test]
    fn no_words_cost_a_page(words in any::<String>()) {
        let content = json!([
            { "type": "heading", "text": words },
            { "type": "key_value", "rows": [{ "key": words, "value": words }] },
            { "type": "rows", "rows": [{ "id": "b", "title": words }] },
            { "type": "text", "text": format!("a{words}") },
            { "type": "heading", "text": format!("a{words}") },
            { "type": "button", "custom_id": "in", "label": format!("a{words}") },
            { "type": "rows", "rows": [{ "id": "a", "title": "A", "note": words, "lead": words }] }
        ]);
        prop_assert!(page(content).is_ok());
    }
}
