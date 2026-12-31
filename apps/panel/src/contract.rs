//! What the maker's program and the helper say to each other: one line of JSON in, one out.
//! It's in the guide the maker's AI reads, so a change here is a change for programs that
//! already run.

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use yapp_app_content::page::{self, Page};
use yapp_domain::{ChannelId, MessageBody, UserId};
use yapp_protocol::panels::PageProblem;

/// How much of what a program wrote is told back, when it isn't an answer.
const SHOWN_CHARS: usize = 200;
/// An answer, to show how it's meant.
pub const EXAMPLE: &str =
    r#"{"page": {"content": [{"type": "text", "text": "Hello"}], "fresh_for": 180}}"#;

/// A bot's answer, likewise.
pub const BOT_EXAMPLE: &str = r#"{"say": "Hello"}"#;

/// What a program is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// It gives a page.
    #[default]
    Panel,
    /// It answers what people write to it, and has no page.
    Bot,
}

impl Kind {
    fn example(self) -> &'static str {
        match self {
            Kind::Panel => EXAMPLE,
            Kind::Bot => BOT_EXAMPLE,
        }
    }
}

/// Why a program is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It's time for a new page.
    Time,
    /// Someone pressed a button.
    Press,
    /// Someone added the panel to a channel.
    Added,
    /// Someone wrote to the bot.
    Write,
}

/// What a program gets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Asked {
    pub why: Why,
    /// Each channel the panel is in has a page of its own.
    pub channel: ChannelId,
    /// Who made the panel: what only they may do is for the program to say.
    pub maker: UserId,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub used: Option<Used>,
    /// Only a trial: the same page as ever, and nothing done to the world.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub check: bool,
}

impl Asked {
    /// The line itself. What's past ASCII is escaped: Python on Windows reads the system's
    /// old encoding from a pipe, and so may others.
    pub fn line(&self) -> serde_json::Result<String> {
        let mut line = String::new();
        for c in serde_json::to_string(self)?.chars() {
            if c.is_ascii() {
                line.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    line.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
        line.push('\n');
        Ok(line)
    }
}

/// What somebody did, who waits for the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Used {
    Press(Press),
    Written(Written),
}

impl Used {
    pub fn by(&self) -> &By {
        match self {
            Used::Press(press) => &press.by,
            Used::Written(written) => &written.by,
        }
    }

    pub fn why(&self) -> Why {
        match self {
            Used::Press(_) => Why::Press,
            Used::Written(_) => Why::Write,
        }
    }

    /// For the maker's window, which never shows what people write.
    pub fn what(&self) -> String {
        match self {
            Used::Press(press) => format!("press \"{}\"", press.button),
            Used::Written(_) => "a message".to_owned(),
        }
    }
}

/// Something written to the bot, after its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Written {
    pub text: String,
    pub by: By,
    #[serde(serialize_with = "rfc3339")]
    pub written_at: OffsetDateTime,
}

/// A press on the panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Press {
    /// The button's `custom_id`.
    pub button: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
    pub by: By,
    #[serde(serialize_with = "rfc3339")]
    pub pressed_at: OffsetDateTime,
}

/// Who pressed or wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct By {
    pub id: UserId,
    pub name: String,
}

fn rfc3339<S: Serializer>(at: &OffsetDateTime, s: S) -> Result<S::Ok, S::Error> {
    time::serde::rfc3339::serialize(at, s)
}

/// What a program gave. Each part may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub page: Option<Page>,
    /// For whoever pressed or wrote, alone.
    pub say: Option<String>,
    /// For everyone, in the chat.
    pub post: Option<String>,
    /// It wrote more than its answer, before it: that's left out.
    pub wrote_more: bool,
}

/// Read what a program of this `kind` wrote. If it can't be used: all that's wrong with it.
pub fn read(wrote: &[u8], kind: Kind) -> Result<Answer, Vec<PageProblem>> {
    let Ok(wrote) = std::str::from_utf8(wrote) else {
        return Err(vec![problem(
            "answer",
            "What the program wrote isn't UTF-8.",
            "Write UTF-8 text.",
        )]);
    };
    // Some programs on Windows begin with a mark for the encoding.
    let wrote = wrote.trim_start_matches('\u{feff}').trim();
    if wrote.is_empty() {
        return Ok(Answer::default());
    }
    let (json, wrote_more) = match serde_json::from_str::<Value>(wrote) {
        Ok(json) => (json, false),
        // Whatever a program prints for its maker comes before the answer.
        Err(_) => {
            let last = wrote.lines().next_back().unwrap_or_default();
            match serde_json::from_str::<Value>(last) {
                Ok(json @ Value::Object(_)) => (json, true),
                _ => return Err(vec![not_json(wrote, kind)]),
            }
        }
    };
    let Value::Object(mut parts) = json else {
        return Err(vec![problem(
            "answer",
            "The answer isn't an object.",
            &format!("Write it in braces: {}", kind.example()),
        )]);
    };
    let mut problems = Vec::new();
    let mut answer = Answer {
        wrote_more,
        ..Answer::default()
    };
    match parts.remove("page") {
        None | Some(Value::Null) => {}
        Some(_) if kind == Kind::Bot => problems.push(problem(
            "page",
            "A bot has no page.",
            &format!("Answer in words: {BOT_EXAMPLE}"),
        )),
        Some(page) => match page::read(&page) {
            Ok(page) => answer.page = Some(page),
            Err(wrong) => problems.extend(wrong),
        },
    }
    answer.say = words("say", &mut parts, &mut problems);
    answer.post = words("post", &mut parts, &mut problems);
    if kind == Kind::Bot && answer.say.is_some() && answer.post.is_some() {
        problems.push(problem(
            "post",
            "A bot gives one answer, and here are two.",
            "Leave out \"say\" or \"post\".",
        ));
    }
    problems.extend(parts.keys().map(|part| unknown(part, kind)));
    match problems.is_empty() {
        true => Ok(answer),
        false => Err(problems),
    }
}

/// The words under `part`, if there are any.
fn words(
    part: &str,
    parts: &mut Map<String, Value>,
    problems: &mut Vec<PageProblem>,
) -> Option<String> {
    let wrong = match parts.remove(part)? {
        Value::Null => return None,
        Value::String(words) => match MessageBody::parse(&words) {
            Ok(words) => return Some(words.into_string()),
            Err(e) => problem(
                part,
                &format!("These words can't be sent: {e}."),
                "Change them, or leave it out.",
            ),
        },
        _ => problem(
            part,
            "This isn't text.",
            "Write it in quotes, or leave it out.",
        ),
    };
    problems.push(wrong);
    None
}

fn unknown(part: &str, kind: Kind) -> PageProblem {
    if kind == Kind::Panel && matches!(part, "content" | "fresh_for") {
        let fix = format!("Put it inside \"page\": {EXAMPLE}");
        return problem(part, "This belongs to the page.", &fix);
    }
    let shown: String = part.chars().take(40).collect();
    problem(
        &shown,
        "An answer has no such part.",
        match kind {
            Kind::Panel => "There are \"page\", \"say\" and \"post\". Is it misspelt?",
            Kind::Bot => "There are \"say\" and \"post\". Is it misspelt?",
        },
    )
}

fn not_json(wrote: &str, kind: Kind) -> PageProblem {
    let mut shown: String = wrote.chars().take(SHOWN_CHARS).collect();
    if shown.len() < wrote.len() {
        shown.push('…');
    }
    problem(
        "answer",
        &format!("The program's last line isn't JSON. It wrote: {shown}"),
        &format!(
            "Write the answer last, on one line, like this: {}",
            kind.example()
        ),
    )
}

pub fn problem(at: &str, what: &str, fix: &str) -> PageProblem {
    PageProblem {
        at: at.to_owned(),
        what: what.to_owned(),
        fix: fix.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_program_gets_one_line_with_what_it_needs() {
        let (channel, maker) = (ChannelId::new(), UserId::new());
        let mut asked = Asked {
            why: Why::Time,
            channel,
            maker,
            used: None,
            check: false,
        };
        let line = |asked: &Asked| -> Value {
            let line = asked.line().unwrap();
            assert!(line.is_ascii() && line.trim_end().lines().count() == 1);
            serde_json::from_str(&line).unwrap()
        };
        assert_eq!(
            line(&asked),
            json!({ "why": "time", "channel": channel, "maker": maker })
        );
        asked.check = true;
        assert_eq!(line(&asked)["check"], true);
        let who = UserId::new();
        asked = Asked {
            why: Why::Press,
            channel,
            maker,
            used: Some(Used::Press(Press {
                button: "in".into(),
                row: Some("lift-2".into()),
                by: By {
                    id: who,
                    name: "Zoë \"🎲\"\n".into(),
                },
                pressed_at: OffsetDateTime::UNIX_EPOCH,
            })),
            check: false,
        };
        assert_eq!(
            line(&asked),
            json!({ "why": "press", "channel": channel, "maker": maker, "button": "in", "row": "lift-2",
                "by": { "id": who, "name": "Zoë \"🎲\"\n" },
                "pressed_at": "1970-01-01T00:00:00Z" })
        );
        asked.why = Why::Write;
        asked.used = Some(Used::Written(Written {
            text: "who needs\nwater? $(id)".into(),
            by: By {
                id: who,
                name: "Zoë".into(),
            },
            written_at: OffsetDateTime::UNIX_EPOCH,
        }));
        assert_eq!(
            line(&asked),
            json!({ "why": "write", "channel": channel, "maker": maker,
                "text": "who needs\nwater? $(id)", "by": { "id": who, "name": "Zoë" },
                "written_at": "1970-01-01T00:00:00Z" })
        );
    }

    #[test]
    fn a_bot_gives_one_answer_in_words() {
        let read = |wrote: &str| read(wrote.as_bytes(), Kind::Bot);
        assert_eq!(read(BOT_EXAMPLE).unwrap().say.as_deref(), Some("Hello"));
        assert_eq!(
            read(r#"{"post": "Hi"}"#).unwrap().post.as_deref(),
            Some("Hi")
        );
        for (wrote, at) in [
            (r#"{"say": "a", "post": "b"}"#, "post"),
            (EXAMPLE, "page"),
            (r#"{"content": []}"#, "content"),
        ] {
            let problems = read(wrote).unwrap_err();
            assert_eq!((problems.len(), problems[0].at.as_str()), (1, at));
        }
        assert!(read("Hello").unwrap_err()[0].fix.contains(BOT_EXAMPLE));
    }

    #[test]
    fn an_answer_is_read_with_what_else_a_program_prints() {
        let read = |wrote: &[u8]| read(wrote, Kind::Panel);
        assert_eq!(read(b" \r\n"), Ok(Answer::default()));
        let answer = read(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(answer.page.unwrap().fresh_for, Some(180));
        assert!(!answer.wrote_more);
        let more = format!("\u{feff}loading…\nok\n{EXAMPLE}\r\n");
        assert!(read(more.as_bytes()).unwrap().wrote_more);
        let over_lines = "{\n  \"say\": \"Hi\",\n  \"post\": null\n}\n";
        let answer = read(over_lines.as_bytes()).unwrap();
        assert_eq!((answer.say.as_deref(), answer.post), (Some("Hi"), None));
    }

    #[test]
    fn whats_wrong_with_an_answer_is_said_with_what_to_do() {
        let read = |wrote: &[u8]| read(wrote, Kind::Panel);
        let wrong = |wrote: &str| {
            let problems = read(wrote.as_bytes()).unwrap_err();
            let places: Vec<_> = problems.iter().map(|p| p.at.clone()).collect();
            (places.join(" "), problems[0].clone())
        };
        let (at, first) = wrong("Traceback…\nNo page today");
        assert_eq!(at, "answer");
        assert!(first.what.contains("No page today") && first.fix.contains(EXAMPLE));
        assert!(wrong(&"x".repeat(5_000)).1.what.len() < 300);
        assert_eq!(wrong("[1, 2]").0, "answer");
        let (at, first) = wrong(r#"{"content": [], "fresh_for": 60}"#);
        assert_eq!(at, "content fresh_for");
        assert!(first.fix.contains("inside \"page\""));
        let several =
            r#"{"page": {"content": [{"type": "txt"}]}, "say": 3, "post": " ", "pages": 1}"#;
        assert_eq!(wrong(several).0, "content[0].type say post pages");
        let problems = read(b"\xff\xfe").unwrap_err();
        assert!(problems[0].what.contains("UTF-8"));
    }
}
