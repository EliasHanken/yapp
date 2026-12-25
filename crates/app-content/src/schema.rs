//! The JSON Schema of a panel's page, from the [table](crate::blocks): for editors and AIs that
//! take one. It's kept in `panel-page.schema.json`.
//!
//! It says what's worth writing, so it's stricter than [`crate::page`] about words that would be
//! mended, and knows less: totals over the whole page, and names used twice, only the check sees.

use serde_json::{Map, Value, json};

use yapp_protocol::lines::{Ink, LINE_CHARS, LINES, SHEETS};

use crate::blocks::{self, BLOCKS, Block, Field, Holds};
use crate::chart::{LARGEST, POINTS, SERIES};
use crate::text::{CUSTOM_ID_CHARS, TEXT_CHARS};
use crate::tree::{PEOPLE, ROWS};

/// The schema of `{"content": [...], "fresh_for": ...}`.
pub fn page() -> Value {
    let mut page = object(blocks::PAGE, None);
    page["$schema"] = "https://json-schema.org/draft/2020-12/schema".into();
    page["title"] = "A panel's page in YAPP".into();
    let all: Vec<Value> = BLOCKS.iter().map(|b| to(b.kind)).collect();
    let mut defs: Map<String, Value> = BLOCKS
        .iter()
        .map(|b| (b.kind.to_owned(), block(b)))
        .collect();
    let in_list = (BLOCKS.iter()).filter(|b| !ON_THE_PAGE_ONLY.contains(&b.kind));
    let in_list: Vec<Value> = in_list.map(|b| to(b.kind)).collect();
    defs.insert(ANY.into(), json!({ "oneOf": all }));
    defs.insert(IN_LIST.into(), json!({ "oneOf": in_list }));
    page["$defs"] = defs.into();
    page
}

/// Any block, and any that may stand in a list.
const ANY: &str = "block";
const IN_LIST: &str = "block_in_list";

/// Blocks that can't stand in a list.
const ON_THE_PAGE_ONLY: &[&str] = &["rows", "lines", "chart"];

fn to(def: &str) -> Value {
    json!({ "$ref": format!("#/$defs/{def}") })
}

fn block(block: &Block) -> Value {
    let mut said = object(block.fields, Some(block.kind));
    said["description"] = block.says.into();
    match block.kind {
        "rows" => {
            let rows = &mut said["properties"]["rows"];
            rows["maxItems"] = ROWS.into();
            rows["items"]["anyOf"] = json!([{ "required": ["title"] }, { "required": ["person"] }]);
        }
        "lines" => said["properties"]["sheets"]["maxItems"] = SHEETS.into(),
        "chart" => {
            let series = &mut said["properties"]["series"];
            (series["minItems"], series["maxItems"]) = (SERIES.0.into(), SERIES.1.into());
            let values = &mut series["items"]["properties"]["values"];
            (values["minItems"], values["maxItems"]) = (POINTS.0.into(), POINTS.1.into());
        }
        "list" => said["properties"]["items"]["items"] = to(IN_LIST),
        "people" => {
            said["properties"]["ids"]["minItems"] = 1.into();
            said["properties"]["ids"]["maxItems"] = PEOPLE.into();
        }
        _ => {}
    }
    said
}

/// Something with these `fields` and no others, and a `type` if it's a block.
fn object(fields: &[Field], kind: Option<&str>) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    if let Some(kind) = kind {
        properties.insert("type".into(), json!({ "const": kind }));
        required.push("type");
    }
    for field in fields.iter().filter(|field| !field.unsaid) {
        let mut said = holds(&field.holds);
        said["description"] = field.says.into();
        properties.insert(field.name.into(), said);
        if field.required {
            required.push(field.name);
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// A number as large as may be shown, `kind` being the types it may have.
fn amount(kind: impl Into<Value>) -> Value {
    let most = LARGEST as i64;
    json!({ "type": kind.into(), "minimum": -most, "maximum": most })
}

fn holds(holds: &Holds) -> Value {
    match holds {
        Holds::Line(most) => json!({ "type": "string", "minLength": 1, "maxLength": most }),
        Holds::Paragraph => json!({ "type": "string", "minLength": 1, "maxLength": TEXT_CHARS }),
        Holds::Name => {
            json!({ "type": "string", "pattern": format!("^[!-~]{{1,{CUSTOM_ID_CHARS}}}$") })
        }
        Holds::Number(least, most) => {
            json!({ "type": "integer", "minimum": least, "maximum": most })
        }
        Holds::YesOrNo => json!({ "type": "boolean" }),
        Holds::Amount => amount("number"),
        Holds::Amounts => json!({ "type": "array", "items": amount(["number", "null"]) }),
        Holds::Time => json!({ "type": "string", "format": "date-time" }),
        Holds::Person | Holds::Channel => json!({ "type": "string", "format": "uuid" }),
        Holds::People => json!({
            "type": "array",
            "items": { "type": "string", "format": "uuid" },
            "uniqueItems": true,
        }),
        Holds::Word(words) => json!({ "enum": words }),
        Holds::Blocks => json!({ "type": "array", "items": to(ANY) }),
        Holds::Each(fields) => {
            json!({ "type": "array", "minItems": 1, "items": object(fields, None) })
        }
        Holds::One(fields) => object(fields, None),
        Holds::Lines(fields) => json!({
            "type": "array",
            "maxItems": LINES,
            "items": { "oneOf": [words(), object(fields, None)] },
        }),
        Holds::Runs => json!({ "oneOf": [words(), {
            "type": "array",
            "items": { "oneOf": [words(), {
                "type": "array",
                "prefixItems": [words(), { "enum": Ink::WORDS }],
                "minItems": 2,
                "maxItems": 2,
            }] },
        }] }),
    }
}

/// Words in a line, which may be empty.
fn words() -> Value {
    json!({ "type": "string", "maxLength": LINE_CHARS })
}
