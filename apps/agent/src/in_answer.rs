//! What stands under the AI's next answer besides its words: a chart, a list, things side by side,
//! or how tests went. The AI sends the numbers and the words. How it looks is YAPP's, and there's
//! nothing in it to press or to open. It goes out with the answer, never before, so it's said once
//! and a Stop takes it back.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Number, Value, json};
use yapp_app_content::tree::{card_ok, words};
use yapp_app_content::{page, stand_in};
use yapp_bot::types::{RowTone, WidgetNode};
use yapp_bot::{Card, Row, TestRun};

use crate::checked::Checked;
use crate::settings::ADD_TO_ANSWER;

/// Said to the AI once it's kept.
pub const KEPT: &str = "It stands under your answer, once you give it. Say there in words what \
    matters most.";
pub const TOO_OLD: &str = "This YAPP server is too old for that. Say it in words.";

/// What an answer has so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InAnswer(Card);

/// What the AI sends. A chart is as a bot sends one, which the server's own check knows.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    title: Option<String>,
    chart: Option<Value>,
    list: Option<Vec<Line>>,
    compare: Option<Compared>,
    tests: Option<Tests>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    title: String,
    note: Option<String>,
    value: Option<String>,
    percent: Option<u8>,
    how: Option<RowTone>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Compared {
    unit: String,
    things: Vec<Thing>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Thing {
    name: String,
    number: Number,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tests {
    passed: u32,
    #[serde(default)]
    failed: Vec<Failed>,
    #[serde(default)]
    more_failed: u32,
    #[serde(default)]
    skipped: u32,
    seconds: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failed {
    name: String,
    #[serde(default)]
    why: String,
}

impl InAnswer {
    /// Put what the AI sends `with` its call under what's there, unless it isn't right or looks like
    /// it holds a token. Then why not, for the AI.
    pub fn add(&mut self, with: &Value, secrets: &[String]) -> Result<(), String> {
        // Before anything is cut to fit: the first part of a token isn't known for one.
        look_at_all(with, secrets)?;
        let asked = Asked::deserialize(with).map_err(|e| format!("Not added: {e}."))?;
        let mut card = self.0.clone();
        if let Some(title) = asked.title {
            card = card.heading(title);
        }
        let before = card.clone();
        if let Some(chart) = asked.chart {
            card = card.node(chart_of(chart)?);
        }
        if let Some(list) = asked.list {
            // No two rows of a card have the same id.
            let part = card.clone().into_nodes().len();
            let lines = list.into_iter().enumerate();
            card = card.rows(lines.map(|(n, line)| line.row(format!("list-{part}-{n}"))));
        }
        if let Some(Compared { unit, things }) = asked.compare {
            let things = things.into_iter();
            let things = things.map(|thing| (thing.name, thing.number.as_f64()));
            card = card.compared(&unit, things);
        }
        if let Some(tests) = asked.tests {
            card = card.tests(tests.run());
        }
        if card == before {
            return Err("Not added: give a chart, a list, compare or tests.".to_owned());
        }
        let nodes = card.clone().into_nodes();
        card_ok(&nodes, "content").map_err(|why| {
            let why = why.trim_end_matches('.');
            format!("Not added: {why}.")
        })?;
        // As it's drawn, and as an older app reads it.
        let instead = stand_in::added(nodes.clone());
        let instead = instead.into_iter().filter_map(|node| match node {
            WidgetNode::Text { text, .. } => Some(text),
            _ => None,
        });
        for words in words(&nodes).into_iter().chain(instead) {
            Checked::new(&words, secrets)?;
        }
        self.0 = card;
        Ok(())
    }

    pub fn card(&self) -> &Card {
        &self.0
    }

    pub fn into_card(self) -> Card {
        self.0
    }
}

/// Every text in `with`, as it came and as the one line it becomes, and every number.
fn look_at_all(with: &Value, secrets: &[String]) -> Result<(), String> {
    match with {
        Value::String(text) => {
            Checked::new(text, secrets)?;
            let line: Vec<&str> = text.split_whitespace().collect();
            Checked::new(&line.join(" "), secrets).map(drop)
        }
        Value::Array(all) => all.iter().try_for_each(|one| look_at_all(one, secrets)),
        Value::Object(all) => all.values().try_for_each(|one| look_at_all(one, secrets)),
        Value::Number(number) => Checked::new(&number.to_string(), secrets).map(drop),
        Value::Null | Value::Bool(_) => Ok(()),
    }
}

fn chart_of(mut chart: Value) -> Result<WidgetNode, String> {
    if let Some(chart) = chart.as_object_mut() {
        chart.entry("type").or_insert_with(|| "chart".into());
    }
    // As strict as for a panel: what the protocol reads passes over a field it doesn't know.
    if let Err(wrong) = page::read(&json!({ "content": [&chart] })) {
        let first = &wrong[0];
        return Err(format!(
            "Not added: {}: {} {}",
            first.at, first.what, first.fix
        ));
    }
    match serde_json::from_value(chart) {
        Ok(chart @ WidgetNode::Chart(_)) => Ok(chart),
        Ok(_) => Err("Not added: the chart isn't one.".to_owned()),
        Err(e) => Err(format!("Not added: in the chart, {e}.")),
    }
}

impl Line {
    fn row(self, id: String) -> Row {
        let mut row = Row::new(id).title(self.title);
        if let Some(note) = self.note {
            row = row.note(note);
        }
        if let Some(value) = self.value {
            row = row.value(value);
        }
        if let Some(percent) = self.percent {
            row = row.bar(percent.into(), 100);
        }
        if let Some(how) = self.how {
            row = row.tone(how);
        }
        row
    }
}

impl Tests {
    fn run(self) -> TestRun {
        let mut run = TestRun::new(self.passed)
            .skipped(self.skipped)
            .more_failed(self.more_failed);
        for Failed { name, why } in self.failed {
            run = run.failed(name, why);
        }
        // Below zero, or longer than there's a number for: it isn't known.
        match self.seconds.map(Duration::try_from_secs_f64) {
            Some(Ok(took)) => run.took(took),
            _ => run,
        }
    }
}

/// The tool, as the AI is told of it.
pub fn tool() -> Value {
    let text = |about: &str| json!({ "type": "string", "description": about });
    let number = |about: &str| json!({ "type": "number", "description": about });
    let count = |about: &str| json!({ "type": "integer", "minimum": 0, "description": about });
    let object = |with: Value, needs: &[&str]| {
        json!({ "type": "object", "properties": with, "required": needs,
            "additionalProperties": false })
    };
    let many = |about: &str, most: usize, of: Value| json!({ "type": "array", "description": about, "maxItems": most, "items": of });
    let series = object(
        json!({ "name": text("What it's the numbers of"),
            "values": { "type": "array", "items": { "type": ["number", "null"] },
                "description": "One for each step, null where there's none" } }),
        &["name", "values"],
    );
    let limit = object(
        json!({ "at": number("Where the line is"), "label": text("What it means, in a few words") }),
        &["at", "label"],
    );
    let mut chart = object(
        json!({
            "label": text("What the numbers are, such as “The shop opens in”"),
            "unit": text("Of the numbers, such as “ms”"),
            "shape": { "enum": ["line", "bars"] },
            "from": text("When the first number is from, such as 2027-01-01T09:00:00Z"),
            "every_seconds": count("From one number to the next: 86400 is a day"),
            "series": many("Up to three", 3, series),
            "limit": limit,
        }),
        &["label", "from", "every_seconds", "series"],
    );
    chart["description"] = "Numbers over time. One for each answer".into();
    let line = object(
        json!({
            "title": text("What it is, up to 80 characters"),
            "note": text("More about it, up to 120"),
            "value": text("Its number or word, up to 24"),
            "percent": json!({ "type": "integer", "minimum": 0, "maximum": 100,
                "description": "Draws a bar as full as this" }),
            "how": json!({ "enum": RowTone::WORDS, "description": "Good gets a tick, bad a cross" }),
        }),
        &["title"],
    );
    let thing = object(
        json!({ "name": text("Such as “Version 2.4”"), "number": number("Its number") }),
        &["name", "number"],
    );
    let mut compare = object(
        json!({ "unit": text("Of the numbers, such as “ms”"), "things": many("In order", 30, thing) }),
        &["unit", "things"],
    );
    compare["description"] = "Numbers side by side, each with a bar".into();
    let failed = object(
        json!({ "name": text("Which test"), "why": text("Why, in a few words") }),
        &["name"],
    );
    let mut tests = object(
        json!({
            "passed": count("How many"),
            "failed": many("Each that failed, or the first twenty", 20, failed),
            "more_failed": count("How many more failed that aren't in the list"),
            "skipped": count("How many"),
            "seconds": number("How long they took"),
        }),
        &["passed"],
    );
    tests["description"] = "How tests went. Only what really ran".into();
    let with = json!({ "title": text("A heading over it, if it needs one"), "chart": chart,
        "list": many("Up to 30 lines", 30, line), "compare": compare, "tests": tests });
    json!({ "name": ADD_TO_ANSWER,
        "description": "Put a chart, a list, numbers side by side or test results under your next \
            answer in the channel. YAPP draws it. Use it when somebody would rather see it than \
            read it, and before you answer. Everybody in the channel sees it. Give only numbers \
            that you really have.",
        "inputSchema": object(with, &[]) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(with: Value) -> Result<InAnswer, String> {
        let mut answer = InAnswer::default();
        let secrets = ["th3-secret".to_owned()];
        answer.add(&with, &secrets).map(|()| answer)
    }

    fn kinds(answer: &InAnswer) -> Vec<String> {
        let nodes = serde_json::to_value(answer.card().clone().into_nodes()).unwrap();
        let nodes = nodes.as_array().unwrap().iter();
        nodes
            .map(|node| node["type"].as_str().unwrap().to_owned())
            .collect()
    }

    fn chart() -> Value {
        json!({ "label": "The shop opens in", "unit": "ms", "shape": "bars",
            "from": "2027-01-01T00:00:00Z", "every_seconds": 86400,
            "series": [{ "name": "Shop", "values": [910, null, 640.5] }] })
    }

    #[test]
    fn each_kind_becomes_what_a_card_holds() {
        let all = json!({ "title": "The shop, 2.5", "chart": chart(),
            "list": [{ "title": "Basket", "note": "Two sizes", "value": "Ready", "percent": 100,
                "how": "good" }],
            "tests": { "passed": 212, "failed": [{ "name": "an empty basket", "why": "got 200" }],
                "seconds": 64.2 } });
        let answer = added(all).unwrap();
        assert_eq!(kinds(&answer), ["heading", "chart", "rows", "rows"]);
        let compare = json!({ "compare": { "unit": "ms", "things": [
            { "name": "2.4", "number": 910 }, { "name": "2.5", "number": 640 }] } });
        assert_eq!(kinds(&added(compare).unwrap()), ["rows"]);
    }

    /// What was right before stays.
    #[test]
    fn one_after_the_other_until_it_is_full() {
        let mut answer = added(json!({ "chart": chart() })).unwrap();
        let why = answer.add(&json!({ "chart": chart() }), &[]).unwrap_err();
        assert!(why.contains("at most 1 chart"), "{why}");
        assert_eq!(kinds(&answer), ["chart"]);
        let list = json!({ "list": [{ "title": "Basket" }] });
        let tests = json!({ "tests": { "passed": 3 } });
        for with in [&list, &list, &tests, &tests] {
            answer.add(with, &[]).unwrap();
        }
        assert_eq!(kinds(&answer), ["chart", "rows", "rows", "rows", "rows"]);
    }

    #[test]
    fn nothing_to_press_or_to_open_and_no_look_gets_in() {
        for field in ["button", "url", "icon", "colour", "id", "runs"] {
            let mut line = json!({ "title": "Basket" });
            line[field] = "x".into();
            let why = added(json!({ "list": [line] })).unwrap_err();
            assert!(why.contains(field), "{why}");
        }
        assert!(added(json!({ "buttons": [] })).is_err());
        assert!(added(json!({})).is_err());
        assert!(added(json!({ "title": "Alone" })).is_err());
        assert!(added(json!({ "list": [] })).is_err());
    }

    #[test]
    fn a_chart_has_no_other_field_either() {
        let within: [fn(&mut Value) -> &mut Value; 3] = [
            |chart| chart,
            |chart| &mut chart["series"][0],
            |chart| &mut chart["limit"],
        ];
        for place in within {
            let mut chart = chart();
            chart["limit"] = json!({ "at": 800, "label": "Slow" });
            assert!(added(json!({ "chart": chart })).is_ok());
            place(&mut chart)["colour"] = "red".into();
            let why = added(json!({ "chart": chart })).unwrap_err();
            assert!(why.contains("no field `colour`"), "{why}");
        }
        for kind in ["pie", "button"] {
            let mut chart = chart();
            chart["type"] = kind.into();
            assert!(added(json!({ "chart": chart })).is_err(), "{kind}");
        }
    }

    /// Drawn, it would have commas in it, and not be known for one.
    #[test]
    fn a_secret_of_digits_is_held_back_as_a_number_too() {
        let mut valued = chart();
        valued["series"][0]["values"][0] = 73_512_894.into();
        let mut limited = chart();
        limited["limit"] = json!({ "at": 73_512_894, "label": "Slow" });
        for with in [
            json!({ "chart": valued }),
            json!({ "chart": limited }),
            json!({ "compare": { "unit": "ms", "things": [{ "name": "a", "number": 73_512_894 }] } }),
            json!({ "tests": { "passed": 73_512_894 } }),
        ] {
            let why = InAnswer::default().add(&with, &["73512894".to_owned()]);
            assert_eq!(why, Err(crate::checked::HELD_BACK.to_owned()), "{with}");
        }
    }

    #[test]
    fn a_secret_is_held_back_wherever_it_is() {
        let mut named = chart();
        named["series"][0]["name"] = "th3-secret".into();
        let limit = json!({ "at": 800, "label": "th3-secret" });
        let mut limited = chart();
        limited["limit"] = limit;
        // In two pieces, so that no scanner takes this file for a leak.
        let shaped = concat!("sk_", "live_T3st0nlyN0tReal42q8Zr");
        for with in [
            json!({ "title": "th3-secret", "list": [{ "title": "Basket" }] }),
            json!({ "chart": named }),
            json!({ "chart": limited }),
            json!({ "list": [{ "title": "Basket", "note": "it's th3-secret" }] }),
            json!({ "list": [{ "title": "Basket", "value": "th3-secret" }] }),
            json!({ "compare": { "unit": "th3-secret", "things": [{ "name": "a", "number": 1 }] } }),
            json!({ "tests": { "passed": 0, "failed": [{ "name": "a", "why": "th3-secret" }] } }),
            json!({ "tests": { "passed": 0, "failed": [{ "name": "a", "why": shaped }] } }),
        ] {
            let why = added(with.clone()).unwrap_err();
            assert_eq!(why, crate::checked::HELD_BACK, "{with}");
        }
    }

    /// Names, reasons and numbers are cut to fit. Its first part alone wouldn't be known for one.
    #[test]
    fn a_secret_is_held_back_where_a_text_is_cut() {
        let failed = |name: &str, why: &str| json!({ "tests": { "passed": 1, "failed": [{ "name": name, "why": why }] } });
        let compared = |unit: &str, name: &str| json!({ "compare": { "unit": unit, "things": [{ "name": name, "number": 1 }] } });
        let shaped = ["ghp_", "T3st0nlyN0tReal42q8Zr"].concat();
        // The last is the known one on two lines, which are made one.
        for (secret, known) in [
            ("th3-secret", "th3-secret"),
            (&*shaped, "another"),
            ("th3\nsecret", "th3 secret"),
        ] {
            let across = |most: usize| format!("{} {secret}", "x".repeat(most - 7));
            for with in [
                failed(&across(80), ""),
                failed("a", &across(120)),
                compared("ms", &across(80)),
                // "1 " stands before the unit.
                compared(&across(22), "a"),
            ] {
                let why = InAnswer::default().add(&with, &[known.to_owned()]);
                assert_eq!(why, Err(crate::checked::HELD_BACK.to_owned()), "{with}");
            }
        }
        // More than are named: it isn't shown, and held back all the same.
        let mut many = vec![json!({ "name": "a" }); 20];
        many.push(json!({ "name": "th3-secret" }));
        let with = json!({ "tests": { "passed": 1, "failed": many } });
        assert!(added(with).is_err());
    }

    /// An older app gets a row's fields in one line, and a chart's in a sentence.
    #[test]
    fn what_an_older_app_reads_is_looked_at_too() {
        let numbers = json!({ "label": "The shop", "from": "2027-01-01T00:00:00Z",
            "every_seconds": 86400, "series": [{ "name": "Shop", "values": [7351, 9] }] });
        let mut answer = InAnswer::default();
        let secrets = ["first 7351".to_owned()];
        let why = answer.add(&json!({ "chart": numbers }), &secrets);
        assert_eq!(why, Err(crate::checked::HELD_BACK.to_owned()));
        let plain = json!({ "list": [{ "title": "Password", "note": "Too short", "value": "3" }] });
        assert!(answer.add(&plain, &secrets).is_ok());
    }

    /// The server would refuse the whole answer.
    #[test]
    fn what_the_server_would_refuse_is_told_here() {
        let long = json!({ "list": [{ "title": "x".repeat(81) }] });
        assert!(added(long).unwrap_err().contains("title"));
        let many = vec![json!({ "title": "Basket" }); 31];
        assert!(
            added(json!({ "list": many }))
                .unwrap_err()
                .contains("30 rows")
        );
        let mut when = chart();
        when["from"] = "yesterday".into();
        assert!(added(json!({ "chart": when })).is_err());
    }
}
