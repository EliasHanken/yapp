//! Parts of a page that more than one bot has.

use yapp_bot::types::{Ink, RowIcon, RowTone, UserId};
use yapp_bot::{Line, PanelPage, Row};

use crate::keeper::View;
use crate::log;
use crate::state::{Condition, Doing, Program, What};
use crate::watch::{Happened, Trouble};

/// "3.6 GB", or "212 MB" of what's small.
pub fn size(mb: u64) -> String {
    match mb {
        ..1000 => format!("{mb} MB"),
        mb if mb.is_multiple_of(1024) => format!("{} GB", mb / 1024),
        mb => format!("{}.{} GB", mb / 1024, mb % 1024 * 10 / 1024),
    }
}

/// `part` of `all`, in percent.
pub fn percent(part: u64, all: u64) -> u64 {
    part * 100 / all.max(1)
}

/// How `program` is, on the right of its row.
pub fn condition(row: Row, program: &Program) -> Row {
    if let Some(doing) = &program.doing {
        return row.value(being_done(doing)).tone(RowTone::Busy);
    }
    let (value, tone) = match program.state {
        Condition::Starting => ("Starting", RowTone::Busy),
        Condition::Running => ("Running", RowTone::Good),
        Condition::Trouble => ("Not well", RowTone::Warning),
        Condition::Restarting => ("Starts over and over", RowTone::Warning),
        Condition::Stopped => ("Down", RowTone::Bad),
        Condition::Waiting => ("Off until then", RowTone::Off),
        Condition::Unknown => ("I don't know", RowTone::Unsure),
    };
    row.value(value).tone(tone)
}

fn being_done(doing: &Doing) -> &'static str {
    match doing.what {
        What::Restart => "Restarting",
        What::Backup => "Backing up",
        What::Memory => "Getting more memory",
        What::Deploy => "Deploying",
        What::Back => "Going back",
        What::Unknown => "Being worked on",
    }
}

/// The longest a log's line gets on a page before it's cut: a page holds 12,000 characters.
pub const LOG_LINE: usize = 96;

/// How a log's line begins on a page: when it was written, by the machine's own clock (in the
/// zone the machine says), in the pale ink. Nothing where the machine doesn't say when.
pub fn clock(line: &log::Line) -> Line {
    match line.at {
        Some(at) => {
            let (hour, minute, second) = at.to_hms();
            Line::default().ink(format!("{hour:02}:{minute:02}:{second:02} "), Ink::Soft)
        }
        None => Line::default(),
    }
}

/// `line` and then `words`, each word in the colour `ink` has for it. The spaces between them
/// stay, so columns still line up.
pub fn inked(line: Line, words: &str, ink: impl Fn(&str) -> Option<Ink>) -> Line {
    let plain = |line: Line, text: &mut String| match text.is_empty() {
        true => line,
        false => line.text(std::mem::take(text)),
    };
    let (mut line, mut text) = (line, String::new());
    for piece in words.split_inclusive(' ') {
        let word = piece.trim_end_matches(' ');
        match ink(word) {
            Some(ink) => {
                line = plain(line, &mut text).ink(word, ink);
                text.push_str(&piece[word.len()..]);
            }
            None => text.push_str(piece),
        }
    }
    plain(line, &mut text)
}

/// The colour of a word that says how bad a line is, as most programs write it.
pub fn level(word: &str) -> Option<Ink> {
    match word {
        "INFO" => Some(Ink::Green),
        "WARN" | "WARNING" => Some(Ink::Yellow),
        "ERROR" | "FATAL" => Some(Ink::Red),
        _ => None,
    }
}

/// The page while the machine can't be asked: no old numbers, which would look like new ones.
pub fn no_answer(view: &View) -> PanelPage {
    let row = Row::new("machine").icon(RowIcon::Computer);
    let row = row.title(&view.settings.name).value("No answer");
    PanelPage::new()
        .row(row.tone(RowTone::Unsure))
        .text("I can't ask the machine, so I don't know how it is. I keep trying.")
}

/// Who may press, said right under the buttons.
pub fn who_may_press(page: PanelPage, view: &View) -> PanelPage {
    match view.admins.is_empty() {
        true => page.text("Nobody here can press these: my settings name no admin who's here."),
        false => page.people("Can press these", view.admins.iter().copied()),
    }
}

/// The story of `trouble`, with who did what, once there's more to it than how it began.
pub fn what_happened(page: PanelPage, trouble: &Trouble<UserId>) -> PanelPage {
    if trouble.steps.len() < 2 {
        return page;
    }
    let page = page.heading("What happened");
    let steps = trouble.steps.iter().enumerate();
    page.rows(steps.map(|(n, step)| {
        let row = Row::new(format!("step-{n}")).at(step.at);
        let row = row.title(self::step(&step.what));
        match &step.what {
            Happened::Wrong(_) => row.icon(RowIcon::Clock),
            Happened::OnIt(who) | Happened::Did(who, ..) => row.person(*who),
            Happened::Well => row.icon(RowIcon::Star),
        }
    }))
}

/// One step of the story, in words.
pub(crate) fn step(what: &Happened<UserId>) -> String {
    match what {
        Happened::Wrong(why) => why.clone(),
        Happened::OnIt(_) => "On it".to_owned(),
        Happened::Did(_, what, to) => did(*what, to.as_deref()),
        Happened::Well => "Well again".to_owned(),
    }
}

fn did(what: What, to: Option<&str>) -> String {
    let to = to.unwrap_or("another one");
    match what {
        What::Restart => "Restarted it".to_owned(),
        What::Backup => "Backed it up".to_owned(),
        What::Memory => format!("Gave it {to} GB"),
        What::Deploy => format!("Deployed {to}"),
        What::Back => format!("Went back to {to}"),
        What::Unknown => "Did something about it".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logs_line_keeps_its_columns_and_gets_its_colours() {
        let written = |at| log::Line {
            at,
            raw: String::new(),
        };
        let at = written(Some(time::macros::datetime!(2026-12-25 21:04:08 UTC)));
        let time = Line::default().ink("21:04:08 ", Ink::Soft);
        assert_eq!(clock(&at), time);
        assert_eq!(clock(&written(None)), Line::default());

        let line = inked(time.clone(), "WARN  letter 4071  took 9 s", level);
        let drawn = time.clone().ink("WARN", Ink::Yellow);
        assert_eq!(line, drawn.text("  letter 4071  took 9 s"));
        let line = inked(time.clone(), "all is  well, no ERRORS", level);
        assert_eq!(line, time.text("all is  well, no ERRORS"));
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(212), "212 MB");
        assert_eq!(size(4096), "4 GB");
        assert_eq!(size(3700), "3.6 GB");
        assert_eq!(percent(3, 4), 75);
        assert_eq!(percent(3, 0), 300);
    }
}
