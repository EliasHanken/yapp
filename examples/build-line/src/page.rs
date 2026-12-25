//! What the panel shows.

use yapp_bot::types::{RowIcon, RowTone};
use yapp_bot::{PanelPage, Row};

use crate::line::{Line, Now, TESTS, fails_at, words};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const PUSH: &str = "push";
pub const TAKE: &str = "take";
pub const SHIP: &str = "ship";

pub fn page(line: &Line, now: Now) -> PanelPage {
    let page = PanelPage::new().heading("Being tested").row(testing(now));
    let page = ready(page, line);
    if line.shipped.is_empty() {
        return page;
    }
    let shipped = line.shipped.iter().map(|shipped| {
        Row::new(format!("version-{}", shipped.version))
            .person(shipped.who)
            .title(version(shipped.version))
            .note(changes(shipped.commits.len()))
            .at(shipped.at)
    });
    page.heading("Shipped").rows(shipped)
}

fn testing(now: Now) -> Row {
    let row = Row::new("now");
    match now {
        Now::Waiting => row
            .icon(RowIcon::Computer)
            .title("Waiting for a commit")
            .note("One comes by itself, or push one")
            .button(PUSH, "Push one"),
        Now::Testing { commit, passed } => row
            .icon(RowIcon::Computer)
            .title(words(commit))
            .tone(RowTone::Busy)
            .value(format!("{passed} of {TESTS}"))
            .value_note("tests passed")
            .bar(passed.unsigned_abs(), TESTS.unsigned_abs()),
        Now::Red { commit, who } => {
            let test = fails_at(commit).unwrap_or(TESTS);
            let row = row.title(words(commit));
            match who {
                None => row
                    .icon(RowIcon::Computer)
                    .note(format!("Test {test} failed. Everything waits for it."))
                    .tone(RowTone::Bad)
                    .value("Red")
                    .primary(TAKE, "I'll fix it"),
                Some(who) => row
                    .person(who)
                    .note(format!("Test {test} failed. Somebody's on it."))
                    .tone(RowTone::Warning)
                    .value("Being fixed"),
            }
        }
    }
}

fn ready(page: PanelPage, line: &Line) -> PanelPage {
    let page = page.heading("Ready to ship");
    if line.ready.is_empty() {
        return page.text("Nothing yet.");
    }
    let rows = line.ready.iter().rev().map(|commit| {
        Row::new(format!("commit-{commit}"))
            .title(words(*commit))
            .value("Passed")
            .tone(RowTone::Good)
    });
    let page = page.rows(rows);
    match line.may_ship() {
        true => page.primary(SHIP, format!("Ship {}", version(line.version() + 1))),
        false => page.text("It ships again once nothing is red."),
    }
}

pub fn version(number: u32) -> String {
    format!("0.{number}")
}

/// "1 change", "3 changes".
pub fn changes(count: usize) -> String {
    match count {
        1 => "1 change".to_owned(),
        count => format!("{count} changes"),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use time::{Duration, OffsetDateTime};
    use yapp_bot::types::UserId;

    use super::*;

    #[test]
    fn every_page_is_one_yapp_takes() {
        let noon: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);
        let mut line = Line::default();
        line.push(noon);
        for step in 0..2_000 {
            let at = noon + Duration::seconds(step * 5);
            let now = line.go_on(at);
            assert_eq!(page(&line, now).problems(), [], "{now:?}");
            if step % 40 == 0 {
                line.take(UserId::new(), at);
            }
            if step % 500 == 0 {
                line.ship(UserId::new(), at);
            }
        }
        assert!(line.version() > 1);
    }
}
