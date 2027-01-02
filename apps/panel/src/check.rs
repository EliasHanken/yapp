//! `yapp-panel check`: run the maker's program once, without a server, and say all that's
//! wrong with its page and what to do. It presses no button. A bot gets a few messages
//! ([`crate::check_bot`]).

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde::Serialize;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::panels::PageProblem;

use super::contract::{self, Asked, EXAMPLE, Kind, Why, problem};
use super::folder::Panel;
use super::link;
use super::program::{Failure, Program, Stop};
use crate::check_bot::{self, Answered};
use crate::process::Interrupts;
use crate::terminal_safe;

/// How long a program may take for a page.
pub const FOR_A_PAGE: Duration = yapp_app_content::program::TIME;

/// What a trial run showed.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    #[serde(skip)]
    pub kind: Kind,
    pub ok: bool,
    pub problems: Vec<PageProblem>,
    /// Words YAPP changes so that the page can be shown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<PageProblem>,
    /// What a bot said to the messages it was to be tried with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answered>,
    /// What's fine but good to know.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// What the program wrote as errors.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub errors: String,
    #[serde(skip)]
    fresh_for: Option<u32>,
    /// It didn't come to an answer at all.
    #[serde(skip)]
    pub no_answer: bool,
}

/// `yapp-panel check`.
pub async fn run(folder: &Path, say: &[String], json: bool) -> anyhow::Result<ExitCode> {
    let mut interrupts = Interrupts::new()?;
    let stop = Stop::default();
    let check = check(folder, say, &stop);
    let Some(report) = stop.or(check, async || interrupts.next().await).await else {
        return Ok(ExitCode::FAILURE);
    };
    match json {
        true => println!("{}", serde_json::json!(report)),
        false => {
            for line in report.words().lines() {
                println!("{}", terminal_safe(line));
            }
        }
    }
    Ok(report.exit_code())
}

async fn check(folder: &Path, say: &[String], stop: &Stop) -> Report {
    match Panel::in_folder(folder) {
        Ok(panel) => {
            let maker = link::of(folder).ok().flatten().map(|link| link.maker);
            if panel.kind == Kind::Panel && !say.is_empty() {
                return Report::none("--say", "Nobody writes to a panel: leave out --say.", "");
            }
            let mut report = try_out(&panel, folder, maker, say, stop).await.1;
            if panel.kind == Kind::Bot && say.is_empty() {
                let how =
                    "Add --say \"who needs water?\", with your own words, to see what it answers.";
                report.notes.push(how.to_owned());
            }
            report
        }
        Err(e) => Report::none("panel.toml", &format!("{e:#}"), ""),
    }
}

/// Run the program of `panel` by `maker` once, as a trial, or a bot once for each of `say` and
/// some more. The program too, if there is one.
pub async fn try_out(
    panel: &Panel,
    folder: &Path,
    maker: Option<UserId>,
    say: &[String],
    stop: &Stop,
) -> (Option<Program>, Report) {
    let program = match Program::find(panel.run.clone(), folder).await {
        Ok(program) => program.stopped_by(stop),
        Err(e) => return (None, Report::failed(&e)),
    };
    // Made up for a folder that isn't linked yet.
    let maker = maker.unwrap_or_else(UserId::new);
    let mut report = match panel.kind {
        Kind::Panel => try_page(&program, maker).await,
        Kind::Bot => check_bot::try_out(&program, folder, maker, say).await,
    };
    if let (Some(fresh_for), Some(every)) = (report.fresh_for, panel.every)
        && u64::from(fresh_for) <= every.as_secs()
    {
        report.notes.push(
            "The page looks old before the next one comes: make `fresh_for` longer than `every`."
                .to_owned(),
        );
    }
    if panel.game.is_some() {
        let note = "The game's program wasn't tried: it only makes sense at a table.";
        report.notes.push(note.to_owned());
    }
    let meant = panel.run.join(" ");
    if !report.no_answer && is_other(&meant, &program.line()) {
        let line = program.line();
        let first = &panel.run[0];
        report.notes.push(format!(
            "There's no \"{first}\" here, so this was started: {line}"
        ));
    }
    (Some(program), report)
}

/// A trial of a panel's page.
async fn try_page(program: &Program, maker: UserId) -> Report {
    let asked = Asked {
        why: Why::Time,
        // Made up too.
        channel: ChannelId::new(),
        maker,
        used: None,
        check: true,
    };
    match program.once(&asked, FOR_A_PAGE).await {
        Ok(ran) => Report {
            errors: ran.errors,
            ..Report::of(&ran.wrote)
        },
        Err(e) => Report::failed(&e),
    }
}

/// Whether it's started otherwise than `panel.toml` says, but for where it is.
fn is_other(meant: &str, line: &str) -> bool {
    !line.ends_with(meant.trim_start_matches("./"))
}

/// Each problem with where it is and what to do.
pub fn list(problems: &[PageProblem]) -> String {
    let told = problems
        .iter()
        .map(|PageProblem { at, what, fix }| format!("  {at}\n    {what} {fix}\n"));
    told.collect()
}

/// What a program wrote as errors.
pub fn as_errors(errors: &str) -> String {
    let lines: String = errors.lines().map(|line| format!("  {line}\n")).collect();
    format!("The program wrote this as errors:\n{lines}")
}

impl Report {
    /// 0 if the page is good, 1 if it isn't, 2 if there's none to judge.
    pub fn exit_code(&self) -> ExitCode {
        match (self.ok, self.no_answer) {
            (true, _) => ExitCode::SUCCESS,
            (false, false) => ExitCode::from(1),
            (false, true) => ExitCode::from(2),
        }
    }

    fn of(wrote: &[u8]) -> Report {
        let answer = match contract::read(wrote, Kind::Panel) {
            Ok(answer) => answer,
            Err(problems) => {
                return Report {
                    problems,
                    ..Report::default()
                };
            }
        };
        let mut report = Report::default();
        match answer.page {
            Some(page) => (report.changed, report.fresh_for) = (page.mended, page.fresh_for),
            None => report.problems.push(problem(
                "page",
                "There's no page in the answer.",
                &format!("Write one: {EXAMPLE}"),
            )),
        }
        if answer.wrote_more {
            let note = "The program wrote more than its answer. Only the last line counts.";
            report.notes.push(note.to_owned());
        }
        report.ok = report.problems.is_empty();
        report
    }

    pub fn failed(why: &Failure) -> Report {
        let errors = match why {
            Failure::Ended { errors, .. } => errors.clone(),
            _ => String::new(),
        };
        Report {
            errors,
            ..Report::none("run", &why.to_string(), "")
        }
    }

    /// An empty one.
    pub fn of_a(kind: Kind) -> Report {
        Report {
            kind,
            ..Report::default()
        }
    }

    fn none(at: &str, what: &str, fix: &str) -> Report {
        Report {
            problems: vec![problem(at, what, fix)],
            no_answer: true,
            ..Report::default()
        }
    }

    /// For someone who reads it.
    pub fn words(&self) -> String {
        let mut said = String::new();
        if self.ok {
            said.push_str(match self.kind {
                Kind::Panel => "Good. This page can be shown.\n",
                Kind::Bot => "Good. This bot answers.\n",
            });
        } else if self.no_answer {
            for PageProblem { what, .. } in &self.problems {
                let _ = writeln!(said, "{what}");
            }
        } else {
            said.push_str(match self.kind {
                Kind::Panel => "This page can't be shown yet (content[0] is its first block):\n",
                Kind::Bot => "This bot isn't ready yet:\n",
            });
            said.push_str(&list(&self.problems));
        }
        if !self.changed.is_empty() {
            said.push_str("YAPP changes these words:\n");
            said.push_str(&list(&self.changed));
        }
        for Answered { to, say, post } in &self.answers {
            for words in [say, post].into_iter().flatten() {
                let (to, words) = (check_bot::shown(to), check_bot::shown(words));
                let _ = writeln!(said, "{to} gets: {words}");
            }
        }
        if self.ok && self.kind == Kind::Bot {
            said.push_str("This tried a few messages that mean harm, not all there are.\n");
        }
        for note in &self.notes {
            let _ = writeln!(said, "{note}");
        }
        if !self.errors.is_empty() {
            said.push_str(&as_errors(&self.errors));
        }
        said
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    /// What a trial run of `script` shows.
    async fn trial(script: &str) -> Report {
        let folder = tempfile::tempdir().unwrap();
        let panel = Panel {
            kind: Kind::Panel,
            run: ["sh", "-c", script].map(str::to_owned).to_vec(),
            every: Some(Duration::from_secs(60)),
            game: None,
        };
        let stop = Stop::default();
        try_out(&panel, folder.path(), None, &[], &stop).await.1
    }

    #[tokio::test]
    async fn a_good_page_is_said_to_be_good() {
        let report = trial(&format!("echo '{EXAMPLE}'")).await;
        assert_eq!(report.words(), "Good. This page can be shown.\n");
        assert_eq!(serde_json::json!(report)["ok"], true);
        let report = trial(&format!("echo hm >&2; echo hi; echo '{EXAMPLE}'")).await;
        let words = report.words();
        assert!(report.ok && words.contains("Only the last line counts"));
        assert!(words.ends_with("errors:\n  hm\n"), "{words}");
    }

    #[tokio::test]
    async fn a_page_that_would_look_old_between_two_runs_is_noted() {
        let short = r#"{"page": {"content": [], "fresh_for": 60}}"#;
        let report = trial(&format!("echo '{short}'")).await;
        assert!(
            report.ok && report.words().contains("looks old"),
            "{report:?}"
        );
    }

    #[tokio::test]
    async fn whats_wrong_is_said_with_where_and_what_to_do() {
        let wrong = r#"{"page": {"content": [{"type": "txt"}]}}"#;
        let report = trial(&format!("echo '{wrong}'")).await;
        let words = report.words();
        assert!(
            words.contains("\n  content[0].type\n    There is no block `txt`."),
            "{words}"
        );
        let json = serde_json::json!(report);
        assert_eq!(
            (&json["ok"], json["changed"].is_null()),
            (&false.into(), true)
        );
        assert_eq!(json["problems"][0]["at"], "content[0].type");
        assert!(!report.no_answer);

        let report = trial("echo '{\"say\": \"Hi\"}'").await;
        assert!(report.words().contains("There's no page"));
        let report = trial("echo 'line 3: oh no' >&2; exit 1").await;
        let words = report.words();
        assert!(report.no_answer && words.contains("ended with an error"));
        assert!(words.contains("  line 3: oh no"), "{words}");
    }
}
