//! The guide for people's own AIs, the examples in examples/panels, and the JSON Schema, held against the
//! check the server uses.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use yapp_app_content::blocks::{BLOCKS, Field, Holds};
use yapp_app_content::{guide, page, schema};

const CHANNEL: &str = "0193f000-0000-7000-8000-00000000000a";
const MIRA: &str = "0193f000-0000-7000-8000-000000000001";

// ---- The guide ----

/// What stands between "```{language}" and "```" in the guide.
fn written_in<'a>(text: &'a str, language: &str) -> Vec<&'a str> {
    let opens = format!("```{language}\n");
    let blocks = text.split(&opens).skip(1);
    blocks.map(|b| b.split("\n```").next().unwrap()).collect()
}

#[test]
fn the_guide_has_every_block_field_and_word() {
    fn all_there(fields: &[Field], section: &str) {
        for field in fields.iter().filter(|field| !field.unsaid) {
            assert!(section.contains(&format!("- `{}`: ", field.name)));
            assert!(section.contains(field.says), "{}", field.name);
            match field.holds {
                Holds::Each(fields) | Holds::One(fields) | Holds::Lines(fields) => {
                    all_there(fields, section);
                }
                Holds::Word(words) => {
                    for word in words {
                        assert!(section.contains(&format!("`{word}`")), "{word}");
                    }
                }
                _ => {}
            }
        }
    }
    let text = guide::text();
    for block in BLOCKS {
        let (_, section) = text
            .split_once(&format!("**`{}`** {}", block.kind, block.says))
            .unwrap_or_else(|| panic!("{} isn't in the guide", block.kind));
        all_there(
            block.fields,
            section.split("\n**`").next().unwrap_or(section),
        );
    }
}

/// The limits are the ones the check goes by: a page of just that much passes, and one more
/// doesn't.
#[test]
fn the_guides_limits_are_the_checks() {
    let text = guide::text();
    let fits = |content: Vec<Value>| page::read(&json!({ "content": content })).is_ok();
    let number = |before: &str, after: &str| -> usize {
        let (_, rest) = text.split_once(before).expect(before);
        let (number, _) = rest.split_once(after).expect(after);
        number.replace(',', "").parse().expect("a number")
    };
    let divider = || json!({ "type": "divider" });
    let nodes = number("**One page holds** ", " blocks and rows");
    assert!(fits(vec![divider(); nodes]) && !fits(vec![divider(); nodes + 1]));

    let button = |n: usize| json!({ "type": "button", "custom_id": n.to_string(), "label": "x" });
    let buttons = number(" characters, ", " buttons that aren't on rows");
    assert!(fits((0..buttons).map(button).collect()));
    assert!(!fits((0..=buttons).map(button).collect()));

    let chars = number("blocks and rows together, ", " characters");
    let text_of = |n: usize| json!({ "type": "text", "text": "x".repeat(n) });
    let whole = vec![text_of(1_000); chars / 1_000];
    assert_eq!(chars % 1_000, 0);
    assert!(fits(whole.clone()) && !fits([whole, vec![text_of(1)]].concat()));

    let people = number("aren't on rows, ", " people, and ");
    let row = |n: usize| json!({ "id": n.to_string(), "person": MIRA });
    let rows = |n: usize| -> Vec<Value> {
        let all: Vec<Value> = (0..n).map(row).collect();
        let of = |some: &[Value]| json!({ "type": "rows", "rows": some });
        all.chunks(50).map(of).collect()
    };
    // Rows run out before people do, so the rest stand in lists of their own.
    let id = |n: usize| format!("0193f000-0000-7000-8000-{n:012}");
    let named = |n: usize| -> Vec<Value> {
        let all: Vec<String> = (0..n).map(id).collect();
        let of = |some: &[String]| json!({ "type": "people", "ids": some });
        all.chunks(50).map(of).collect()
    };
    assert!(fits(rows(50)));
    assert!(fits(named(people)) && !fits(named(people + 1)));
    assert_eq!(
        number(" people, and ", " KB."),
        page::PAGE_BYTES / 1024,
        "as heavy as a page may be"
    );
}

#[test]
fn what_the_guide_shows_is_true() {
    let text = guide::text();
    let marks = [
        "{every", "{line", "{blocks", "{example", "{problem", "{time",
    ];
    assert!(marks.iter().all(|mark| !text.contains(mark)));
    // Every block, the lines in and the line out.
    for shown in written_in(&text, "json") {
        let is_block = shown.starts_with(r#"{"type""#);
        for one in match is_block {
            true => vec![shown],
            false => shown.lines().collect(),
        } {
            let value: Value = serde_json::from_str(one).unwrap_or_else(|e| panic!("{one}: {e}"));
            let page = match is_block {
                true => json!({ "content": [value] }),
                false => value["page"].clone(),
            };
            if !page.is_null() {
                let read = page::read(&page).unwrap_or_else(|e| panic!("{one}: {e:?}"));
                assert_eq!(read.mended, [], "{one}");
            }
        }
    }
    assert!(text.contains("content[1].rows[0].value\n    This isn't text. Put it in quotes."));
}

/// An AI reads all of it, and a person may want to.
#[test]
fn the_guide_stays_short_and_plain() {
    let text = guide::text();
    let words = text.split_whitespace().count();
    // Every block is told with its fields and one written out, so each new kind adds some hundred
    // words. The rest of the text doesn't grow with them.
    assert!(words < 3_700, "{words} words");
    assert!(
        text.is_ascii(),
        "it goes through any clipboard and terminal"
    );
    assert!(text.lines().all(|line| line.trim_end() == line));
}

// ---- The examples ----

fn example(name: &str) -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.join("../../examples/panels").join(name)
}

/// A folder with an example's program in it, as someone would have it.
struct Copy(tempfile::TempDir);

impl Copy {
    fn of(name: &str, change: impl Fn(String) -> String) -> Copy {
        let there = tempfile::tempdir().unwrap();
        let program = std::fs::read_to_string(example(name).join("panel.py")).unwrap();
        std::fs::write(there.path().join("panel.py"), change(program)).unwrap();
        Copy(there)
    }

    /// Run it once with `asked`, as the helper does. Its page has passed the check, unmended.
    fn run(&self, asked: Value) -> Value {
        let mut program = Command::new(python())
            .arg("panel.py")
            .current_dir(self.0.path())
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = program.stdin.take().unwrap();
        writeln!(input, "{asked}").unwrap();
        drop(input);
        let done = program.wait_with_output().unwrap();
        assert!(done.status.success());
        let answer: Value = serde_json::from_slice(&done.stdout).unwrap();
        let read = page::read(&answer["page"]).unwrap_or_else(|e| panic!("{answer}: {e:?}"));
        assert_eq!(read.mended, []);
        assert_eq!(wrong(&answer["page"]), None);
        answer
    }
}

fn python() -> &'static str {
    let is_three = |name: &&str| {
        let asked = Command::new(name).arg("--version").output();
        asked.is_ok_and(|said| said.stdout.starts_with(b"Python 3"))
    };
    let names = ["python3", "python"];
    names.into_iter().find(is_three).expect("Python 3")
}

fn press(who: &str) -> Value {
    press_on(who, "in", Some("me"))
}

fn press_on(who: &str, button: &str, row: Option<&str>) -> Value {
    let mut asked = json!({ "why": "press", "channel": CHANNEL, "maker": MIRA, "button": button,
            "by": { "id": who, "name": "Mira" }, "pressed_at": "2026-12-25T18:02:11Z" });
    if let Some(row) = row {
        asked["row"] = row.into();
    }
    asked
}

/// The row called `id`, wherever it is on the page.
fn row(answer: &Value, id: &str) -> Value {
    let blocks = answer["page"]["content"].as_array().unwrap().iter();
    let mut rows = blocks
        .filter_map(|block| block["rows"].as_array())
        .flatten();
    let found = rows.find(|row| row["id"] == id);
    found
        .unwrap_or_else(|| panic!("no row {id}: {answer}"))
        .clone()
}

fn time() -> Value {
    json!({ "why": "time", "channel": CHANNEL, "maker": MIRA, "check": true })
}

#[test]
fn thursday_takes_people_in_and_out_until_its_full() {
    let thursday = Copy::of("thursday", |program| program);
    let coming = |answer: &Value| answer["page"]["content"][1]["value"].as_u64().unwrap();
    assert_eq!(coming(&thursday.run(time())), 0);
    let answer = thursday.run(press(MIRA));
    assert_eq!(coming(&answer), 1);
    assert_eq!(answer["say"], "You're in. See you on Thursday!");
    assert_eq!(coming(&thursday.run(press(MIRA))), 0, "and out");

    let id = |n: usize| format!("0193f000-0000-7000-8000-{n:012}");
    for n in 0..10 {
        thursday.run(press(&id(n)));
    }
    let answer = thursday.run(press(&id(11)));
    assert_eq!(
        (coming(&answer), &answer["say"]),
        (10, &json!("Sorry, it's full."))
    );

    let mut elsewhere = time();
    elsewhere["channel"] = "0193f000-0000-7000-8000-00000000000b".into();
    assert_eq!(
        coming(&thursday.run(elsewhere)),
        0,
        "each channel has its own"
    );
}

/// The game server answers, then it doesn't: the page says so, and keeps what was known.
#[test]
fn my_server_says_what_it_knows_and_since_when() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/status", server.local_addr().unwrap());
    let mine = Copy::of("my-server", |program| {
        let changed = program.replace("http://127.0.0.1:8080/status", &address);
        assert_ne!(changed, program);
        changed
    });
    let state = |answer: &Value| answer["page"]["content"][0]["rows"][0].clone();
    drop(server);
    let answer = mine.run(time());
    assert_eq!(state(&answer)["note"], "It hasn't answered yet.");

    let at = address
        .trim_start_matches("http://")
        .trim_end_matches("/status");
    let server = TcpListener::bind(at).unwrap();
    let answers = std::thread::spawn(move || {
        let (mut asked, _) = server.accept().unwrap();
        let _ = asked.read(&mut [0; 4_096]).unwrap();
        let said = r#"{"players": ["Mira", "Zoë"], "seats": 12, "memory_mb": 3900, "memory_most_mb": 4096}"#;
        let head = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", said.len());
        asked.write_all((head + said).as_bytes()).unwrap();
    });
    let answer = mine.run(time());
    answers.join().unwrap();
    assert_eq!(state(&answer)["value"], "Up");
    let content = &answer["page"]["content"];
    assert_eq!(content[0]["rows"][1]["tone"], "warning", "nearly full");
    assert_eq!(content[2]["rows"][1]["title"], "Zoë");

    let answer = mine.run(time());
    assert_eq!(state(&answer)["tone"], "unsure");
    assert!(state(&answer)["at"].is_string(), "since when");
    assert_eq!(answer["page"]["content"][2]["rows"][1]["title"], "Zoë");
}

#[test]
fn football_fills_the_cars_and_lets_people_go_again() {
    let football = Copy::of("football", |program| program);
    let id = |n: usize| format!("0193f000-0000-7000-8000-1{n:011}");
    let coming = |answer: &Value| answer["page"]["content"][2]["text"].clone();
    assert_eq!(coming(&football.run(time())), "Coming, 0 of 11");

    let station = Some("station");
    let answer = football.run(press_on(MIRA, "drive", station));
    assert_eq!(coming(&answer), "Coming, 1 of 11");
    let car = row(&answer, "station");
    assert_eq!(
        (&car["person"], &car["value"]),
        (&json!(MIRA), &json!("3 seats free"))
    );
    let answer = football.run(press_on(&id(1), "drive", station));
    assert_eq!(
        row(&answer, "station")["person"],
        MIRA,
        "somebody was quicker"
    );
    for n in 1..=3 {
        football.run(press_on(&id(n), "seat", station));
    }
    let answer = football.run(press_on(&id(4), "seat", station));
    assert_eq!(answer["say"], "Sorry, that car is full.");
    assert_eq!(coming(&answer), "Coming, 4 of 11");
    assert_eq!(row(&answer, "station")["value"], "Full");

    // The seat, the shirts and the place in the team are free again. Twice is once.
    let shirts = Some("shirts");
    let answer = football.run(press_on(&id(2), "will", shirts));
    let washes = row(&answer, "shirts");
    assert_eq!(
        (&washes["icon"], &washes["value"]),
        (&json!("tool"), &json!("Mira"))
    );
    for _ in 0..2 {
        let answer = football.run(press_on(&id(2), "not", None));
        assert_eq!(coming(&answer), "Coming, 3 of 11");
        assert_eq!(row(&answer, "station")["value"], "1 seat free");
        assert_eq!(row(&answer, "shirts")["value"], "Nobody yet");
    }
}

#[test]
fn printers_go_on_with_the_next_one_and_say_when_theyre_done() {
    let printers = Copy::of("printers", |program| program);
    let answer = printers.run(time());
    assert!(
        !printers.0.path().join("notes.json").exists(),
        "only tried out"
    );
    let runs = row(&answer, "printer-1");
    assert!(
        runs["runs"]["until"].is_string() && runs["bar"].is_u64(),
        "{runs}"
    );
    assert_eq!(runs["tone"], "busy");
    assert_eq!(row(&answer, "printer-3")["value"], "Done");

    let took = |n: usize| press_on(MIRA, "off", Some(["printer-3", "printer-1"][n]));
    let answer = printers.run(took(0));
    assert_eq!(answer["say"], "Thank you! Dragon, right wing starts now.");
    assert_eq!(row(&answer, "printer-3")["title"], "Dragon, right wing");
    assert_eq!(row(&answer, "waits-1")["title"], "Spare knob for the oven");
    // Pressed twice by mistake, or while it still prints: nothing.
    for n in 0..2 {
        let again = printers.run(took(n));
        assert_eq!(row(&again, "waits-1"), row(&answer, "waits-1"));
    }
    let filled = printers.run(press_on(MIRA, "filled", Some("printer-4")));
    assert_eq!(row(&filled, "printer-4")["bar"], 62);

    // All of them end while nobody looks.
    let notes = printers.0.path().join("notes.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    for printer in kept["printers"].as_array_mut().unwrap() {
        printer["from"] = (printer["from"].as_f64().unwrap() - 86_400.0).into();
    }
    std::fs::write(&notes, kept.to_string()).unwrap();
    let mut later = time();
    later["check"] = false.into();
    let answer = printers.run(later);
    for n in 1..=4 {
        assert_eq!(row(&answer, &format!("printer-{n}"))["value"], "Done");
    }
}

/// Each `panel.toml` is as the guide says to write one.
#[test]
fn the_examples_start_as_the_guide_says() {
    for name in ["thursday", "my-server", "football", "printers"] {
        let toml = std::fs::read_to_string(example(name).join("panel.toml")).unwrap();
        let mut lines = toml.lines();
        assert_eq!(lines.next(), Some(r#"run = ["python3", "panel.py"]"#));
        assert!(lines.next().unwrap().starts_with("every = \""));
        assert_eq!(lines.next(), None);
    }
}

// ---- The schema ----

#[test]
fn the_schemas_file_is_the_schema() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("panel-page.schema.json");
    let now = schema::page();
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    // As values: whether the text keeps the fields' order depends on what else is built along.
    if serde_json::from_str::<Value>(&kept).ok().as_ref() != Some(&now) {
        let new = std::env::temp_dir().join("panel-page.schema.json");
        let now = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(&new, now).unwrap();
        panic!(
            "The blocks changed. Copy {} over {}.",
            new.display(),
            path.display()
        );
    }
}

#[test]
fn the_schema_takes_every_block_and_refuses_what_the_check_does() {
    for block in BLOCKS {
        let one: Value = serde_json::from_str(block.example).unwrap();
        assert_eq!(wrong(&json!({ "content": [one] })), None, "{}", block.kind);
    }
    let list = |inside: Value| json!({ "type": "list", "items": [inside] });
    let rows = |row: Value| json!({ "type": "rows", "rows": [row] });
    let sheet = |lines: Value| json!({ "type": "lines", "sheets": [{ "id": "a", "title": "Log", "lines": lines }] });
    let chart = |every: u32, high: Value, values: Value| {
        json!({
            "type": "chart", "label": "Soil", "from": "2026-12-24T17:00:00Z",
            "every_seconds": every, "high": high,
            "series": [{ "name": "Bed 1", "values": values }],
        })
    };
    let good = chart(60, json!(-0.5), json!([-3, null]));
    assert_eq!(wrong(&json!({ "content": [good] })), None);
    for bad in [
        chart(0, json!(100), json!([1, 2])),
        chart(60, json!("100"), json!([1, 2])),
        chart(60, json!(2e12), json!([1, 2])),
        chart(60, json!(100), json!([1])),
        chart(60, json!(100), json!([1, "2"])),
        list(chart(60, json!(100), json!([1, 2]))),
        json!({ "type": "table", "rows": [] }),
        json!({ "type": "heading" }),
        json!({ "type": "heading", "text": 4 }),
        json!({ "type": "text", "text": "x", "colour": "red" }),
        json!({ "type": "progress", "value": 1.5, "max": 3 }),
        json!({ "type": "people", "ids": [] }),
        json!({ "type": "people", "ids": [MIRA, MIRA] }),
        json!({ "type": "button", "custom_id": "I am", "label": "I'm in" }),
        rows(json!({ "id": "a" })),
        rows(json!({ "id": "a", "title": "Cups", "tone": "great" })),
        rows(json!({ "id": "a", "title": "Cups", "bar": 101 })),
        json!({ "type": "rows", "rows": [] }),
        list(rows(json!({ "id": "a", "title": "Cups" }))),
        json!({ "type": "lines", "sheets": [] }),
        sheet(json!("one\ntwo")),
        sheet(json!([4])),
        sheet(json!([{ "text": "x", "mark": "great" }])),
        sheet(json!([{ "text": [["x", "pink"]] }])),
        sheet(json!([{ "text": [["x"]] }])),
        list(sheet(json!(["x"]))),
    ] {
        let page = json!({ "content": [bad] });
        assert!(wrong(&page).is_some(), "the schema takes {page}");
        assert!(page::read(&page).is_err(), "the check takes {page}");
    }
}

/// What the schema has against `page`, by the few words of JSON Schema that ours uses.
fn wrong(page: &Value) -> Option<String> {
    let schema = schema::page();
    against(&schema, &schema, page, "")
}

fn against(all: &Value, schema: &Value, value: &Value, at: &str) -> Option<String> {
    let no = |why: &str| Some(format!("{at}: {why}"));
    for (word, says) in schema.as_object().unwrap() {
        let long = |n: usize, most: bool| {
            let bound = usize::try_from(says.as_u64().unwrap()).unwrap();
            if most { n <= bound } else { n >= bound }
        };
        let chars = value.as_str().map(|s| s.chars().count());
        let items = value.as_array();
        let fine = match word.as_str() {
            "$schema" | "$defs" | "title" | "description" | "format" | "required" => true,
            "additionalProperties" => true, // with the properties
            "$ref" => {
                let def = &all["$defs"][says.as_str().unwrap().rsplit('/').next().unwrap()];
                if let Some(why) = against(all, def, value, at) {
                    return Some(why);
                }
                true
            }
            "oneOf" => {
                let fits = |one: &&Value| against(all, one, value, at).is_none();
                says.as_array().unwrap().iter().filter(fits).count() == 1
            }
            "anyOf" => (says.as_array().unwrap().iter()).any(|one| {
                let needed = one["required"].as_array().unwrap();
                needed
                    .iter()
                    .all(|name| !value[name.as_str().unwrap()].is_null())
            }),
            "type" => {
                let is = |kind: &Value| match kind.as_str().unwrap() {
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "integer" => value.is_u64(),
                    "number" => value.is_number(),
                    "null" => value.is_null(),
                    "boolean" => value.is_boolean(),
                    other => panic!("{other}"),
                };
                says.as_array()
                    .map_or_else(|| is(says), |any| any.iter().any(is))
            }
            "const" => value == says,
            "enum" => says.as_array().unwrap().contains(value),
            "minimum" => value.is_null() || value.as_f64() >= says.as_f64(),
            "maximum" => value.as_f64() <= says.as_f64(),
            "minLength" => chars.is_some_and(|n| long(n, false)),
            "maxLength" => chars.is_some_and(|n| long(n, true)),
            "minItems" => items.is_some_and(|all| long(all.len(), false)),
            "maxItems" => items.is_some_and(|all| long(all.len(), true)),
            "prefixItems" => (says.as_array().unwrap().iter().zip(items.unwrap()))
                .all(|(says, one)| against(all, says, one, at).is_none()),
            "uniqueItems" => {
                items.is_some_and(|all| (1..all.len()).all(|n| !all[..n].contains(&all[n])))
            }
            "pattern" => {
                assert_eq!(says, "^[!-~]{1,100}$");
                let text = value.as_str().unwrap_or_default();
                (1..=100).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
            }
            "items" => {
                for (n, one) in items.into_iter().flatten().enumerate() {
                    if let Some(why) = against(all, says, one, &format!("{at}[{n}]")) {
                        return Some(why);
                    }
                }
                true
            }
            "properties" => {
                let Some(there) = value.as_object() else {
                    return no("isn't in { }");
                };
                for (name, one) in there {
                    let Some(field) = says.get(name) else {
                        return no(&format!("no field {name}"));
                    };
                    if let Some(why) = against(all, field, one, &format!("{at}.{name}")) {
                        return Some(why);
                    }
                }
                let needed = schema["required"].as_array().unwrap();
                needed
                    .iter()
                    .all(|name| there.contains_key(name.as_str().unwrap()))
            }
            other => panic!("the schema has a new word: {other}"),
        };
        if !fine {
            return no(word);
        }
    }
    None
}
