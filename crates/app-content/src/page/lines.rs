//! Lines as a bot sent them, each a string or `{"text": …}`, and what's made of them.

use serde_json::Value;
use yapp_domain::closest;
use yapp_protocol::lines::{Ink, Line, LineMended};

use super::{Front, Read, shown};
use crate::blocks::Field;
use crate::text::Mended;

impl Front {
    /// A sheet's lines, mended.
    pub(super) fn lines(&mut self, value: &Value, fields: &'static [Field], at: &str) -> Read {
        if value.is_string() {
            let fix = "Split it at its line breaks: one string for each line, in [ ].";
            self.wrong(at, "This isn't a list of lines.", fix);
            return Read::Wrong;
        }
        self.each(value, at, |front, line, at| {
            // One that can't be read is an empty one, so that the others keep their numbers.
            let line = front.line(line, fields, at).unwrap_or_default();
            serde_json::to_value(line).ok()
        })
    }

    fn line(&mut self, value: &Value, fields: &'static [Field], at: &str) -> Option<Line> {
        let read = match value {
            Value::String(_) => value.clone(),
            // What can't be read is told of, and the rest still counts.
            Value::Object(from) => Value::Object(self.read_fields(from, fields, at).0),
            _ => {
                let fix =
                    r#"Put it in quotes, or write it like {"text": "ready", "mark": "fine"}."#;
                self.wrong(at, "This isn't a line.", fix);
                return None;
            }
        };
        let (line, done) = serde_json::from_value::<Line>(read).ok()?.mended();
        for mended in done {
            self.mended(at, mended.into());
        }
        Some(line)
    }

    /// The words of a line: a string, or a list of strings and `["words", "colour"]`.
    pub(super) fn runs(&mut self, value: &Value, at: &str) -> Read {
        match value {
            Value::String(_) => Read::Fine(value.clone()),
            Value::Array(_) => self.each(value, at, |front, run, at| {
                front.run(run, at).then(|| run.clone())
            }),
            _ => self.not_text(at),
        }
    }

    fn run(&mut self, run: &Value, at: &str) -> bool {
        let ink = match run {
            Value::String(_) => return true,
            Value::Array(two) => match two.as_slice() {
                [Value::String(_), Value::String(ink)] => ink,
                _ => return self.no_run(at),
            },
            _ => return self.no_run(at),
        };
        if Ink::WORDS.contains(&ink.as_str()) {
            return true;
        }
        let fix = match closest(ink, Ink::WORDS.iter().copied()) {
            Some(ink) => format!("Did you mean `{ink}`?"),
            None => format!("Use one of these: {}.", Ink::WORDS.join(", ")),
        };
        self.wrong(at, format!("There is no colour `{}`.", shown(ink)), fix);
        false
    }

    fn no_run(&mut self, at: &str) -> bool {
        let fix = r#"Write "words", or ["words", "red"] for words in a colour."#;
        self.wrong(at, "This isn't a piece of a line.", fix);
        false
    }
}

impl From<LineMended> for Mended {
    fn from(mended: LineMended) -> Self {
        match mended {
            LineMended::OneLine => Mended::OneLine,
            LineMended::Hidden => Mended::WrittenOut,
            LineMended::TooLong => Mended::TooLong,
        }
    }
}
