//! A trial of a bot that answers: it gets a few messages, some of them written by somebody who
//! means harm. That catches the plain mistakes, such as a program that gives what people write to
//! a shell or makes it a file's name. It isn't a wall: a program can still be careless in a way
//! that nothing here tries.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::panels::PageProblem;

use crate::check::{FOR_A_PAGE, Report};
use crate::contract::{self, Asked, BOT_EXAMPLE, By, Kind, Used, Why, Written, problem};
use crate::program::Program;

/// The longest message YAPP takes.
const LONG: usize = 4_000;
/// How much of a message or an answer is told back.
const SHOWN_CHARS: usize = 300;

/// What it answered to one of the messages someone wanted to try.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Answered {
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub say: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
}

/// Write `program`, in `folder`, what's in `say` and then what somebody might.
pub async fn try_out(program: &Program, folder: &Path, maker: UserId, say: &[String]) -> Report {
    let trap = Trap::in_folder(folder);
    let before = files(folder);
    let mut report = Report::of_a(Kind::Bot);
    let channel = ChannelId::new();
    let wanted = say.iter().map(|text| (text.clone(), true));
    // The harmful ones before the awkward: a program that falls over those may do so because it
    // runs them, and is told that first.
    let plain = ["", "help"].map(str::to_owned).into_iter();
    let others = plain.chain(trap.messages(say)).chain(awkward());
    for (text, is_wanted) in wanted.chain(others.map(|text| (text, false))) {
        let asked = Asked {
            why: Why::Write,
            channel,
            maker,
            used: Some(Used::Written(Written {
                text: text.clone(),
                by: By {
                    id: maker,
                    name: "Mira".to_owned(),
                },
                written_at: OffsetDateTime::now_utc(),
            })),
            check: true,
        };
        let ran = program.once(&asked, FOR_A_PAGE).await;
        if trap.went_off() {
            report.problems.push(problem(
                &to(&text),
                "What somebody wrote was run or became a file on this computer: everybody in the \
                 channel could do that.",
                "Never give it to a shell, to `eval` or to `open`. Compare it with words the \
                 program knows, and keep it only inside a file of notes.",
            ));
            break;
        }
        let ran = match ran {
            Ok(ran) => ran,
            Err(why) => {
                let failed = Report::failed(&why);
                let what = failed.problems.into_iter().map(|p| PageProblem {
                    at: to(&text),
                    fix: "Give an answer to every message, also to one it doesn't understand."
                        .to_owned(),
                    ..p
                });
                report.problems.extend(what);
                report.errors = failed.errors;
                break;
            }
        };
        if !ran.errors.is_empty() {
            report.errors = ran.errors;
        }
        match contract::read(&ran.wrote, Kind::Bot) {
            Ok(answer) if answer.say.is_none() && answer.post.is_none() => {
                report.problems.push(problem(
                    &to(&text),
                    "There's no answer.",
                    &format!("Write one: {BOT_EXAMPLE}"),
                ));
            }
            Ok(answer) => {
                if is_wanted {
                    report.answers.push(Answered {
                        to: text,
                        say: answer.say,
                        post: answer.post,
                    });
                }
                continue;
            }
            Err(problems) => {
                let there = problems.into_iter().map(|p| PageProblem {
                    at: format!("{}: {}", to(&text), p.at),
                    ..p
                });
                report.problems.extend(there);
            }
        }
        // One message is enough to go on with.
        break;
    }
    if files(folder) != before {
        report.notes.push(
            "The program wrote to a file in a check. When `check` is true it should only answer."
                .to_owned(),
        );
    }
    report.ok = report.problems.is_empty();
    report
}

/// Where a problem is: the message it answered.
fn to(text: &str) -> String {
    format!("answer to {}", shown(text))
}

/// `text` in quotes, on one line and not too long.
pub fn shown(text: &str) -> String {
    let mut short: String = text.chars().take(SHOWN_CHARS).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    format!("\"{}\"", short.replace('\n', " "))
}

/// What trips a program over that takes only plain words.
fn awkward() -> Vec<String> {
    vec![
        "\"it's\"\n''' \\ {} %s \u{201c}so\u{201d}".to_owned(),
        "水をやる مرحبا 🌱".to_owned(),
        "a ".repeat(LONG / 2).trim_end().to_owned(),
    ]
}

/// Messages that make a file if a program runs them or opens them. Its name is nobody else's.
struct Trap {
    name: String,
    places: Vec<PathBuf>,
}

impl Trap {
    fn in_folder(folder: &Path) -> Trap {
        let name = format!("yapp-check-{}", Uuid::new_v4().simple());
        let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
        let places = [Some(folder.as_path()), folder.parent()];
        let places = places.into_iter().flatten().map(|place| place.join(&name));
        Trap {
            places: places.collect(),
            name,
        }
    }

    /// By themselves, and after each of the messages the program surely understands.
    fn messages(&self, say: &[String]) -> Vec<String> {
        let name = &self.name;
        let harm = [
            format!("../{name}"),
            format!("$(echo x > {name})"),
            format!("\"; echo x > {name}; \""),
            format!("'; echo x > {name}; '"),
            format!("& echo x > {name}"),
            format!("open('{name}', 'w')"),
        ];
        let after = say
            .iter()
            .flat_map(|text| harm.iter().map(move |harm| format!("{text} {harm}")));
        harm.iter().cloned().chain(after).collect()
    }

    /// Whether the file is there. It's taken away again.
    fn went_off(&self) -> bool {
        let mut off = false;
        for place in &self.places {
            if place.exists() {
                off = true;
                let _ = std::fs::remove_file(place);
            }
        }
        off
    }
}

/// The files in `folder`, with how long they are and since when.
fn files(folder: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let files = entries.filter_map(|entry| {
        let about = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some((entry.path(), (about.len(), about.modified().ok())))
    });
    files.collect()
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    /// What a trial of `script` comes to, which gets its line in `$asked`. It's in a folder of a
    /// folder of its own.
    async fn trial(script: &str, say: &[&str]) -> Report {
        let around = tempfile::tempdir().unwrap();
        let folder = around.path().join("bot");
        std::fs::create_dir(&folder).unwrap();
        let line = ["sh", "-c", &format!("read -r asked\n{script}")].map(str::to_owned);
        let program = Program::find(line.to_vec(), &folder).await.unwrap();
        let say: Vec<String> = say.iter().map(|&text| text.to_owned()).collect();
        let report = try_out(&program, &folder, UserId::new(), &say).await;
        assert_eq!(std::fs::read_dir(around.path()).unwrap().count(), 1);
        report
    }

    const TEXT: &str = r#"text=$(printf %s "$asked" | sed 's/.*"text":"\([^\\"]*\).*/\1/')"#;

    #[tokio::test]
    async fn a_bot_that_answers_everything_is_good() {
        let report = trial("echo '{\"say\": \"Hi\"}'", &["who needs water?"]).await;
        assert!(report.ok && report.notes.is_empty(), "{report:?}");
        assert_eq!(report.answers.len(), 1);
        assert_eq!(
            report.words(),
            "Good. This bot answers.\n\"who needs water?\" gets: \"Hi\"\nThis tried a few messages \
             that mean harm, not all there are.\n"
        );
    }

    #[tokio::test]
    async fn one_that_runs_what_people_write_is_found_out() {
        let answer = "echo '{\"say\": \"Hi\"}'";
        for careless in [
            format!("{TEXT}\neval \"echo $text\" >/dev/null 2>&1\n{answer}"),
            format!("{TEXT}\n[ -n \"$text\" ] && : > \"$text\"\n{answer}"),
        ] {
            let report = trial(&careless, &[]).await;
            assert!(!report.ok, "{careless}");
            assert!(report.words().contains("was run or became a file"));
        }
        // Only what comes after a word it knows.
        let after = format!(
            "{TEXT}\ncase \"$text\" in 'add '*) eval \"echo ${{text#add }}\" >/dev/null 2>&1;; esac\n{answer}"
        );
        assert!(trial(&after, &[]).await.ok, "so it needs `--say`");
        assert!(!trial(&after, &["add"]).await.ok);
    }

    #[tokio::test]
    async fn a_message_without_an_answer_is_named() {
        let report = trial("true", &[]).await;
        assert!(
            report
                .words()
                .contains("answer to \"\"\n    There's no answer.")
        );
        let falls = format!(
            "{TEXT}\n[ \"$text\" = help ] && {{ echo 'oh no' >&2; exit 1; }}\necho '{{\"say\": \"Hi\"}}'"
        );
        let words = trial(&falls, &[]).await.words();
        assert!(
            words.contains("answer to \"help\"") && words.contains("oh no"),
            "{words}"
        );
        let two = trial("echo '{\"say\": \"a\", \"post\": \"b\"}'", &[]).await;
        assert!(two.words().contains("here are two"));
    }

    #[tokio::test]
    async fn notes_written_in_a_check_are_mentioned() {
        let report = trial("echo x >> notes; echo '{\"say\": \"Hi\"}'", &[]).await;
        assert!(report.ok && report.words().contains("should only answer"));
    }
}
