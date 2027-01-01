//! The questions of a Builder ([`crate::level::Level`]). Each says at the computer what a yes lets out,
//! whole, and whatever can't be shown like that is a no. There's no end to how long one waits: the next
//! ones stand in line behind it.

use std::path::Path;

use super::{Now, Setup};
use crate::acp::{Kind, Question};
use crate::command::Does;
use crate::folder;
use crate::job::asks::{self, Away, How};
use crate::job::shown::{self, Marked};
use crate::outside::{self, GoesBy};
use crate::tool;
use crate::wants::{Replaces, Wants};

/// So many questions may stand in line. The one after them is a no.
pub(super) const IN_LINE: usize = 32;

/// What becomes of a question.
pub(super) enum Becomes {
    Yes,
    /// With what the channel reads of it once the job is over, if it should.
    No(Option<&'static str>),
    Asks {
        here: String,
        /// The command, if it was only told what it does.
        behind: Option<String>,
        is_command: bool,
        /// What has to be the same when the yes comes.
        goes_by: Option<GoesBy>,
    },
}

impl Becomes {
    fn asks(here: String) -> Becomes {
        Becomes::Asks {
            here,
            behind: None,
            is_command: false,
            goes_by: None,
        }
    }
}

pub(super) fn becomes(question: &Question, now: &Now, setup: &Setup) -> Becomes {
    let Ok(tool) = tool::by_id(&setup.config.tool) else {
        return Becomes::No(None);
    };
    let name = &setup.name;
    match tool.wants(&question.tool, &question.with) {
        Wants::Command {
            command,
            outside,
            in_background,
            runs_for,
        } => {
            let runs = Runs {
                outside,
                in_background,
                runs_for,
            };
            // What's shown and what runs has to be one and the same, whichever part says it.
            let is_it = question.kind == Kind::Run && question.command.as_ref() == Some(&command);
            match is_it {
                true => a_command(question, &command, runs, now, setup),
                false => Becomes::No(None),
            }
        }
        Wants::Site(host) => Becomes::asks(asks::site(name, &host)),
        Wants::Page(address) => match Marked::new(&address) {
            Some(address) => Becomes::asks(asks::page(name, &address)),
            None => Becomes::No(Some(asks::TOO_LONG)),
        },
        Wants::Change {
            file,
            text,
            replaces,
        } => {
            let Some(file) = its_name(&file, &setup.folder) else {
                return Becomes::No(None);
            };
            let away = match replaces {
                Replaces::All => Some(Away::All),
                Replaces::Once(old) => Marked::new(&old).map(Away::Once),
                Replaces::Everywhere(old) => Marked::new(&old).map(Away::Everywhere),
            };
            match away.zip(Marked::new(&text)) {
                Some((away, text)) => Becomes::asks(asks::change(name, &file, &away, &text)),
                None => Becomes::No(Some(asks::TOO_LONG)),
            }
        }
        Wants::Else => Becomes::No(None),
    }
}

/// How a command would run.
#[derive(Clone, Copy)]
struct Runs {
    outside: bool,
    in_background: bool,
    runs_for: Option<u64>,
}

fn a_command(question: &Question, command: &str, runs: Runs, now: &Now, setup: &Setup) -> Becomes {
    let name = &setup.name;
    let mut heard = now.commands.iter().rev();
    let heard = heard.find(|heard| heard.step == question.step);
    // Our hook hears of each command before its question. If it heard another one, or none, then
    // somebody isn't telling the truth.
    let Some(heard) = heard.filter(|heard| heard.command == command) else {
        return Becomes::No(None);
    };
    let what_for = question.what_for.as_deref();
    // Where the check didn't prove that our hook is told it, it's only a word.
    let at = heard
        .at
        .as_deref()
        .filter(|_| setup.follows && !now.has_moved);
    let at = at.and_then(|at| at.strip_prefix(&setup.folder).ok());
    let at = at.map(|at| at.display().to_string());
    let how = How {
        at: at.as_deref(),
        in_background: runs.in_background,
        runs_for: runs.runs_for,
    };
    if !runs.outside && !heard.outside {
        let does = now.knows(&question.step, command, setup);
        if does == Does::OnlyLooks {
            return Becomes::Yes;
        }
        let Some(command) = Marked::new(command) else {
            return Becomes::No(Some(shown::TOO_LONG_TO_ASK));
        };
        let (here, behind) = shown::asks_here(name, &does, what_for, &command, asks::REACHES);
        let here = format!("{here}\n{}", how.told());
        return Becomes::Asks {
            here,
            behind,
            is_command: true,
            goes_by: None,
        };
    }
    // Left running out there, a Stop might not reach it.
    // And our hook said no to it already where git is another by now: this holds if that gave way.
    let is_shut = setup.guard.new_git().is_some();
    if runs.in_background || is_shut || outside::touches_ours(command) {
        return Becomes::No(None);
    }
    let Some(shown) = Marked::new(command) else {
        return Becomes::No(Some(shown::TOO_LONG_TO_ASK));
    };
    let goes_by = GoesBy::look(command, &setup.writes, heard.at.as_deref());
    if goes_by.is_too_much() {
        return Becomes::No(Some(asks::TOO_MANY));
    }
    let several = outside::is_several(command);
    Becomes::Asks {
        here: asks::outside(name, what_for, &shown, &how, several, &goes_by.told()),
        behind: None,
        is_command: true,
        goes_by: Some(goes_by),
    }
}

/// The name in `folder` of a file that the AI would like to write, if it really lies in there.
fn its_name(file: &str, folder: &Path) -> Option<String> {
    if !folder::holds(folder, file.as_ref()) {
        return None;
    }
    let inside = Path::new(file).strip_prefix(folder).ok()?;
    Some(inside.display().to_string())
}
