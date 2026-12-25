//! Parts of a page that more than one bot has.

use yapp_bot::types::{RowIcon, RowTone, UserId};
use yapp_bot::{PanelPage, Row};

use crate::keeper::View;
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
        match &step.what {
            Happened::Wrong(why) => row.icon(RowIcon::Clock).title(why),
            Happened::Did(who, what, to) => row.person(*who).title(did(*what, to.as_deref())),
            Happened::Well => row.icon(RowIcon::Star).title("Well again"),
        }
    }))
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
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(212), "212 MB");
        assert_eq!(size(4096), "4 GB");
        assert_eq!(size(3700), "3.6 GB");
        assert_eq!(percent(3, 4), 75);
        assert_eq!(percent(3, 0), 300);
    }
}
