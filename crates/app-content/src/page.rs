//! A panel's page as a bot sent it, raw JSON, read so that whoever made it hears all that's
//! wrong at once and what to do about it: they may be an AI, or someone who has never
//! written a program.
//!
//! Words are mended ([`Page::mended`]), so that one odd character in a player's name never
//! turns off a page about the whole game. Names, kinds and numbers are refused.

mod lines;

use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use yapp_domain::{ChannelId, UserId, closest};
use yapp_protocol::lines::Line;
use yapp_protocol::panels::PageProblem;
use yapp_protocol::widgets::WidgetNode;

use crate::blocks::{self, BLOCKS, Block, Empty, Field, Holds};
use crate::text::{DASH, Mended, mend_line, mend_paragraph};
use crate::tree::{MAX_PROBLEMS, page_problems};

pub use crate::tree::Live;

/// The most a page may weigh, as compact JSON: that's how it's stored.
pub const PAGE_BYTES: usize = 24 * 1024;
/// A name from the bot, told back to it: no longer than this.
const SHOWN_CHARS: usize = 40;

/// A page that may be stored and shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub content: Vec<WidgetNode>,
    pub fresh_for: Option<u32>,
    /// The words that were changed, [`MAX_PROBLEMS`] at most.
    pub mended: Vec<PageProblem>,
}

/// Read what a bot sent for its panel. If it can't be shown: all that's wrong with it,
/// [`MAX_PROBLEMS`] at most. None of its lines may come live.
pub fn read(body: &Value) -> Result<Page, Vec<PageProblem>> {
    read_with(body, Live::Cant("Lines can't come live yet."))
}

/// [`read`], where its lines may come `live`, or not.
pub fn read_with(body: &Value, live: Live) -> Result<Page, Vec<PageProblem>> {
    let mut front = Front::default();
    let page = front.page(body);
    let Front {
        mut problems,
        mended,
    } = front;
    let content = page
        .as_ref()
        .and_then(|page| page.get("content"))
        .and_then(|content| serde_json::from_value::<Vec<WidgetNode>>(content.clone()).ok());
    if let Some(content) = &content {
        problems.extend(page_problems(content, live));
        problems.extend(too_heavy(content));
    }
    problems.sort_by_key(|problem| place(&problem.at));
    problems.truncate(MAX_PROBLEMS);
    match content {
        Some(content) if problems.is_empty() => Ok(Page {
            content,
            fresh_for: page
                .and_then(|page| page.get("fresh_for")?.as_u64())
                .and_then(|seconds| u32::try_from(seconds).ok()),
            mended,
        }),
        // A page is refused with a reason, always.
        _ if problems.is_empty() => Err(vec![problem(
            "content",
            "This page can't be read.",
            "Compare it with the examples.",
        )]),
        _ => Err(problems),
    }
}

/// Read the `lines` a bot sent for a live sheet: each mended, as on a page. If one can't be
/// shown: all that's wrong, [`MAX_PROBLEMS`] at most.
pub fn read_lines(lines: &Value) -> Result<Vec<Line>, Vec<PageProblem>> {
    let mut front = Front::default();
    let read = front.lines(lines, blocks::lines::LINE, "lines");
    match read {
        Read::Fine(lines) if front.problems.is_empty() => {
            serde_json::from_value(lines).map_err(|_| {
                let fix = "Compare them with the examples.";
                vec![problem("lines", "These lines can't be read.", fix)]
            })
        }
        _ => Err(front.problems),
    }
}

/// The numbers in a path, so that problems come in the order the page is read:
/// `content[2].rows[0].title` is 2, 0.
fn place(at: &str) -> Vec<usize> {
    at.split(|c: char| !c.is_ascii_digit())
        .filter_map(|number| number.parse().ok())
        .collect()
}

fn too_heavy(content: &[WidgetNode]) -> Option<PageProblem> {
    let bytes = serde_json::to_vec(content).map_or(0, |json| json.len());
    (bytes > PAGE_BYTES).then(|| {
        problem(
            "content",
            format!("This page is {} KB.", bytes.div_ceil(1024)),
            format!(
                "Keep it to {} KB: show fewer things, or say them shorter.",
                PAGE_BYTES / 1024
            ),
        )
    })
}

fn problem(at: impl Into<String>, what: impl Into<String>, fix: impl Into<String>) -> PageProblem {
    PageProblem {
        at: at.into(),
        what: what.into(),
        fix: fix.into(),
    }
}

/// What became of a value.
enum Read {
    Fine(Value),
    /// Words with nothing in them.
    Nothing,
    /// Told of.
    Wrong,
}

#[derive(Default)]
struct Front {
    problems: Vec<PageProblem>,
    mended: Vec<PageProblem>,
}

impl Front {
    fn wrong(&mut self, at: &str, what: impl Into<String>, fix: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(problem(at, what, fix));
        }
    }

    fn page(&mut self, body: &Value) -> Option<Map<String, Value>> {
        let Value::Object(body) = body else {
            let fix = r#"Send {"content": [ ]}, with the blocks in it."#;
            self.wrong("content", "There's no page in this.", fix);
            return None;
        };
        // Whatever else is wrong, the blocks are checked: all is told at once.
        Some(self.read_fields(body, blocks::PAGE, "").0)
    }

    /// A block as it may be stored; one the core passes over if it can't be read, so that the
    /// others keep their numbers.
    fn block(&mut self, block: &Value, at: &str) -> Value {
        self.known_block(block, at)
            .unwrap_or_else(|| json!({ "type": "unreadable" }))
    }

    fn known_block(&mut self, value: &Value, at: &str) -> Option<Value> {
        let Value::Object(from) = value else {
            let fix = r#"Write each block like {"type": "text", "text": "Hello"}."#;
            self.wrong(at, "This isn't a block.", fix);
            return None;
        };
        let Some(kind) = from.get("type").and_then(Value::as_str) else {
            let fix = format!("Give it one of these: {}.", kinds());
            self.wrong(at, "This block doesn't say its `type`.", fix);
            return None;
        };
        let Some(Block { kind, fields, .. }) = blocks::block(kind) else {
            let fix = match meant(kind, BLOCKS.iter().map(|b| (b.kind, b.also))) {
                Some(kind) => format!("Did you mean `{kind}`?"),
                None => format!("Use one of these: {}.", kinds()),
            };
            let what = format!("There is no block `{}`.", shown(kind));
            self.wrong(&format!("{at}.type"), what, fix);
            return None;
        };
        let mut rest = from.clone();
        rest.remove("type");
        let mut block = self.fields(&rest, fields, at)?;
        block.insert("type".into(), (*kind).into());
        Some(Value::Object(block))
    }

    /// The `fields` in `from`, as they may be stored; `None` if what's there can't be what
    /// was meant.
    fn fields(
        &mut self,
        from: &Map<String, Value>,
        fields: &'static [Field],
        at: &str,
    ) -> Option<Map<String, Value>> {
        let (read, fine) = self.read_fields(from, fields, at);
        fine.then_some(read)
    }

    /// Those of the `fields` that can be read, and whether that's all that was meant.
    fn read_fields(
        &mut self,
        from: &Map<String, Value>,
        fields: &'static [Field],
        at: &str,
    ) -> (Map<String, Value>, bool) {
        let mut read = Map::new();
        let mut other_name: Vec<&str> = Vec::new();
        for name in from.keys() {
            if fields.iter().any(|field| field.name == name) {
                continue;
            }
            let meant = meant(name, said(fields).map(|f| (f.name, f.also)));
            let fix = match meant {
                Some(field) => format!("Did you mean `{field}`?"),
                None if fields.is_empty() => "Take it out.".to_owned(),
                None => format!("Take it out. What fits here: {}.", names(fields)),
            };
            let name = shown(name);
            let what = format!("There is no field `{name}` here.");
            self.wrong(&inside(at, &name), what, fix);
            other_name.extend(meant);
        }
        // Without what they meant, the rest would only seem wrong.
        let mut fine = other_name.is_empty();
        for field in fields {
            let value = from.get(field.name).filter(|value| !value.is_null());
            let Some(value) = value else {
                if field.required {
                    fine = false;
                    if !other_name.contains(&field.name) {
                        let what = format!("`{}` is missing.", field.name);
                        let fix = format!("Add it: {}", field.says);
                        self.wrong(if at.is_empty() { field.name } else { at }, what, fix);
                    }
                }
                continue;
            };
            let at = inside(at, field.name);
            match self.value(value, field, &at) {
                Read::Fine(value) => {
                    read.insert(field.name.into(), value);
                }
                Read::Nothing => {
                    let dash = match field.empty {
                        Empty::Gone => false,
                        Empty::Dash => true,
                        Empty::DashWithout(other) => from.get(other).is_none_or(Value::is_null),
                    };
                    if dash {
                        self.mended(&at, Mended::Empty);
                        read.insert(field.name.into(), DASH.into());
                    } else if field.required {
                        // The core refuses it.
                        read.insert(field.name.into(), "".into());
                    }
                }
                Read::Wrong => fine = false,
            }
        }
        (read, fine)
    }

    fn value(&mut self, value: &Value, field: &'static Field, at: &str) -> Read {
        match field.holds {
            Holds::Line(max) => self.words(value, at, |text| mend_line(text, max)),
            Holds::Paragraph => self.words(value, at, mend_paragraph),
            Holds::Name => match value {
                Value::String(_) => Read::Fine(value.clone()),
                _ => self.not_text(at),
            },
            Holds::Word(words) => self.word(value, field, words, at),
            Holds::Number(least, most) => {
                let fits = |n: &u64| (u64::from(least)..=u64::from(most)).contains(n);
                if value.as_u64().as_ref().is_some_and(fits) {
                    return Read::Fine(value.clone());
                }
                let what = format!("This isn't a whole number from {least} to {most}.");
                let fix = match value {
                    Value::String(_) => "Write a number, without quotes.",
                    Value::Number(n) if n.is_f64() => "Round it.",
                    _ => "Use one that is.",
                };
                self.wrong(at, what, fix);
                Read::Wrong
            }
            Holds::YesOrNo => match value {
                Value::Bool(_) => Read::Fine(value.clone()),
                _ => {
                    self.wrong(at, "This isn't yes or no.", "Write true or false.");
                    Read::Wrong
                }
            },
            Holds::Amount => self.amount(value, at),
            Holds::Amounts => self.each(value, at, |front, one, at| {
                let fine = one.is_null() || matches!(front.amount(one, at), Read::Fine(_));
                fine.then(|| one.clone())
            }),
            Holds::Time => {
                let parsed =
                    (value.as_str()).and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok());
                self.parsed(
                    value,
                    parsed.is_some(),
                    at,
                    "This isn't a moment we can read.",
                    "Write it like 2026-12-24T18:00:00Z, or with your zone: 2026-12-24T19:00:00+01:00.",
                )
            }
            Holds::Person => self.person(value, at),
            Holds::Channel => self.parsed(
                value,
                serde_json::from_value::<ChannelId>(value.clone()).is_ok(),
                at,
                "This isn't a channel's id.",
                "Use the id as you got it from us.",
            ),
            Holds::People => self.each(value, at, |front, id, at| {
                matches!(front.person(id, at), Read::Fine(_)).then(|| id.clone())
            }),
            Holds::Each(fields) => self.each(value, at, |front, one, at| {
                let read = front.object(one, fields, at);
                Some(Value::Object(read.unwrap_or_else(|| stand_in(fields, at))))
            }),
            Holds::Blocks => self.each(value, at, |front, block, at| Some(front.block(block, at))),
            Holds::One(fields) => match self.object(value, fields, at) {
                Some(one) => Read::Fine(Value::Object(one)),
                None => Read::Wrong,
            },
            Holds::Lines(fields) => self.lines(value, fields, at),
            Holds::Runs => self.runs(value, at),
        }
    }

    /// Words, mended by `mend`.
    fn words(
        &mut self,
        value: &Value,
        at: &str,
        mend: impl Fn(&str) -> (String, Vec<Mended>),
    ) -> Read {
        let Some(text) = value.as_str() else {
            return self.not_text(at);
        };
        let (text, done) = mend(text);
        for mended in done {
            self.mended(at, mended);
        }
        match text.is_empty() {
            true => Read::Nothing,
            false => Read::Fine(text.into()),
        }
    }

    fn mended(&mut self, at: &str, mended: Mended) {
        if self.mended.len() < MAX_PROBLEMS {
            let (what, fix) = mended.said();
            self.mended.push(problem(at, what, fix));
        }
    }

    fn word(&mut self, value: &Value, field: &Field, words: &[&'static str], at: &str) -> Read {
        let Some(word) = value.as_str() else {
            return self.not_text(at);
        };
        if words.contains(&word) {
            return Read::Fine(value.clone());
        }
        let what = format!("There is no {} `{}`.", field.name, shown(word));
        let fix = match closest(word, words.iter().copied()) {
            Some(word) => format!("Did you mean `{word}`?"),
            None => format!("Use one of these: {}.", words.join(", ")),
        };
        self.wrong(at, what, fix);
        Read::Wrong
    }

    fn amount(&mut self, value: &Value, at: &str) -> Read {
        let fix = match value {
            Value::String(_) => "Write a number, without quotes.",
            _ => "Write one, like 3 or 4.5.",
        };
        self.parsed(value, value.is_number(), at, "This isn't a number.", fix)
    }

    fn person(&mut self, value: &Value, at: &str) -> Read {
        self.parsed(
            value,
            serde_json::from_value::<UserId>(value.clone()).is_ok(),
            at,
            "This isn't a person's id.",
            "Use the id as you got it from us, not their name.",
        )
    }

    fn parsed(&mut self, value: &Value, fine: bool, at: &str, what: &str, fix: &str) -> Read {
        if fine {
            return Read::Fine(value.clone());
        }
        self.wrong(at, what, fix);
        Read::Wrong
    }

    fn not_text(&mut self, at: &str) -> Read {
        self.wrong(at, "This isn't text.", "Put it in quotes.");
        Read::Wrong
    }

    /// Each thing in a list, read by `one`.
    fn each(
        &mut self,
        value: &Value,
        at: &str,
        one: impl Fn(&mut Self, &Value, &str) -> Option<Value>,
    ) -> Read {
        let Value::Array(all) = value else {
            self.wrong(
                at,
                "This isn't a list.",
                "Put it in [ ], also if it's only one.",
            );
            return Read::Wrong;
        };
        let read: Vec<Option<Value>> = all
            .iter()
            .enumerate()
            .map(|(i, value)| one(self, value, &format!("{at}[{i}]")))
            .collect();
        match read.into_iter().collect::<Option<Vec<Value>>>() {
            Some(read) => Read::Fine(Value::Array(read)),
            None => Read::Wrong,
        }
    }

    fn object(
        &mut self,
        value: &Value,
        fields: &'static [Field],
        at: &str,
    ) -> Option<Map<String, Value>> {
        let Value::Object(from) = value else {
            let fix = format!("Put it in {{ }}, with these: {}.", names(fields));
            self.wrong(at, "This has no fields.", fix);
            return None;
        };
        self.fields(from, fields, at)
    }
}

/// Something with these `fields` that the core finds nothing wrong with, for one that can't
/// be read: the others keep their numbers, and are checked too. The page is refused by then.
fn stand_in(fields: &[Field], at: &str) -> Map<String, Value> {
    let mut one = Map::new();
    for field in fields {
        if matches!(field.holds, Holds::Name) {
            one.insert(field.name.into(), at.into());
        } else if field.empty != Empty::Gone {
            one.insert(field.name.into(), DASH.into());
        }
    }
    one
}

/// The name `typed` was meant to be: what people call it elsewhere, or a typo away.
fn meant(
    typed: &str,
    names: impl Iterator<Item = (&'static str, &'static [&'static str])> + Clone,
) -> Option<&'static str> {
    let lower = typed.to_lowercase();
    let elsewhere = names
        .clone()
        .find(|(_, also)| also.contains(&lower.as_str()))
        .map(|(name, _)| name);
    elsewhere.or_else(|| closest(typed, names.map(|(name, _)| name)))
}

/// `name` as the bot wrote it, fit to be told back: short, and nothing hidden.
fn shown(name: &str) -> String {
    mend_line(&name.replace('`', "'"), SHOWN_CHARS).0
}

fn inside(at: &str, name: &str) -> String {
    match at {
        "" => name.to_owned(),
        at => format!("{at}.{name}"),
    }
}

/// Those we tell people of.
fn said(fields: &[Field]) -> impl Iterator<Item = &Field> + Clone {
    fields.iter().filter(|field| !field.unsaid)
}

fn names(fields: &[Field]) -> String {
    let names: Vec<&str> = said(fields).map(|field| field.name).collect();
    names.join(", ")
}

fn kinds() -> String {
    let kinds: Vec<&str> = BLOCKS.iter().map(|block| block.kind).collect();
    kinds.join(", ")
}
