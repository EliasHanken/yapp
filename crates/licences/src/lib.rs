//! What YAPP is built with, by whom and under which licence, for the system it's built for.
//!
//! `scripts/licences.py` keeps the list (`built-in.txt`) and the texts beside it, and
//! `build.rs` packs them into the program.

use std::io::Read as _;
use std::sync::Arc;

use flate2::read::DeflateDecoder;

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licences.bin"));

/// A program people get from us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// The app, with the programs beside it.
    App,
    Server,
    Agent,
}

impl Program {
    fn name(self) -> &'static str {
        match self {
            Program::App => "app",
            Program::Server => "server",
            Program::Agent => "agent",
        }
    }
}

/// One step of how to build YAPP with a changed one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub words: String,
    /// The address it's about, or empty.
    pub address: String,
}

impl Step {
    /// A step may end in an address.
    fn new(step: &str) -> Step {
        let (words, address) = match step.rsplit_once(' ') {
            Some((words, last)) if last.starts_with("https://") => (words, last),
            _ => (step, ""),
        };
        Step {
            words: words.into(),
            address: address.into(),
        }
    }
}

/// Something of somebody else's that a program is built with, or YAPP itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thing {
    pub name: String,
    /// Empty if it has none.
    pub version: String,
    /// Who made it. Empty if it doesn't say: then it's in the texts.
    pub by: String,
    /// As it names it itself, such as `MIT OR Apache-2.0`.
    pub licence: String,
    /// The address of its source, or empty.
    pub source: String,
    /// What to know besides, or empty.
    pub note: String,
    /// How to build YAPP with a changed one, where its licence asks that one can.
    pub steps: Vec<Step>,
    /// The licences' whole texts: one at least. Things with the same text share it.
    pub texts: Vec<Arc<str>>,
}

/// What `program` is built with on this system, by name. It unpacks them all, which takes a few
/// milliseconds: keep them for as long as they're shown, not longer.
///
/// # Panics
/// Never: what it reads is made by `build.rs`, and a test reads it all.
#[must_use]
pub fn built_into(program: Program) -> Vec<Thing> {
    let mut whole = String::new();
    DeflateDecoder::new(PACKED)
        .read_to_string(&mut whole)
        .expect("packed by build.rs");
    let (list, texts) = whole.split_once("\n\n").expect("packed by build.rs");
    let texts: Vec<Arc<str>> = texts.split_terminator('\0').map(Arc::from).collect();
    list.lines()
        .filter_map(|line| thing(line, program, &texts))
        .collect()
}

fn thing(line: &str, program: Program, all: &[Arc<str>]) -> Option<Thing> {
    let fields: Vec<&str> = line.split('|').collect();
    let [
        name,
        version,
        by,
        licence,
        places,
        source,
        note,
        steps,
        texts,
    ] = fields[..]
    else {
        return None;
    };
    places
        .split(' ')
        .any(|place| place == program.name())
        .then(|| Thing {
            name: name.into(),
            version: version.into(),
            by: by.into(),
            licence: licence.into(),
            source: source.into(),
            note: note.into(),
            steps: steps
                .split(" ¶ ")
                .filter(|step| !step.is_empty())
                .map(Step::new)
                .collect(),
            texts: texts
                .split(' ')
                .filter_map(|n| all.get(n.parse::<usize>().ok()?).cloned())
                .collect(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_a_text_to_read() {
        for program in [Program::App, Program::Agent] {
            let things = built_into(program);
            assert!(things.len() > 150, "{program:?}: only {}", things.len());
            for thing in things {
                assert!(!thing.licence.is_empty(), "{} says no licence", thing.name);
                assert!(!thing.texts.is_empty(), "{} has no text", thing.name);
                // Some bring a line that only names it, beside the texts.
                let whole = thing.texts.iter().any(|text| text.len() > 200);
                assert!(whole, "{}: no whole text", thing.name);
                for text in &thing.texts {
                    assert!(
                        !text.contains('\r'),
                        "{}: another system's line ends",
                        thing.name
                    );
                }
            }
        }
    }

    #[test]
    fn the_app_names_what_is_no_crate_too() {
        let things = built_into(Program::App);
        for (name, words) in [
            ("YAPP", "GNU AFFERO GENERAL PUBLIC LICENSE"),
            ("Lucide", "Cole Bemis"),
            ("Thinking Orbs", "Yogesh"),
            ("WebRTC", "The WebRTC project authors"),
            ("FFmpeg", "GNU LESSER GENERAL PUBLIC LICENSE"),
            ("gpui", "Apache License"),
        ] {
            let thing = things.iter().find(|thing| thing.name == name);
            let thing = thing.unwrap_or_else(|| panic!("{name} isn't there"));
            assert!(
                thing.texts.iter().any(|text| text.contains(words)),
                "{name}: not its text"
            );
        }
    }

    #[test]
    fn a_library_people_may_change_says_how() {
        let things = built_into(Program::App);
        let lesser = things.iter().filter(|t| t.licence.contains("LGPL"));
        let lesser: Vec<&Thing> = lesser.collect();
        let names: Vec<&str> = lesser.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"FFmpeg"), "{names:?}");
        assert_eq!(names.contains(&"libfuse"), cfg!(target_os = "linux"));
        for thing in lesser {
            assert!(!thing.version.is_empty(), "{}: which one?", thing.name);
            assert!(thing.source.starts_with("https://"), "{}", thing.name);
            assert!(thing.steps.len() > 1, "{}: no steps", thing.name);
            for step in &thing.steps {
                assert!(!step.words.contains("https://"), "{}", step.words);
            }
        }
    }

    #[test]
    fn a_program_has_only_its_own() {
        let has = |program, name| built_into(program).iter().any(|thing| thing.name == name);
        assert!(has(Program::App, "gpui"));
        assert!(!has(Program::Agent, "gpui"));
        // The server is released for Linux alone.
        assert_eq!(has(Program::Server, "axum"), cfg!(target_os = "linux"));
        assert_eq!(has(Program::App, "Twemoji"), cfg!(windows));
    }

    #[test]
    fn it_stays_small() {
        assert!(PACKED.len() < 200_000, "{} bytes packed", PACKED.len());
    }
}
