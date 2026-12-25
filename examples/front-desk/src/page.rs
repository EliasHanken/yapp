//! What the panel shows.

use time::{Duration, OffsetDateTime};
use yapp_bot::types::RowTone;
use yapp_bot::{PanelPage, Row};

use crate::desk::{Desk, Request};

/// What the button is called ([`yapp_bot::Bot::button`]).
pub const PRESS: &str = "press";

/// Longer than this is too long, and much longer is bad.
const LONG: Duration = Duration::hours(1);
const TOO_LONG: Duration = Duration::hours(4);

pub fn page(desk: &Desk, now: OffsetDateTime) -> PanelPage {
    let page = PanelPage::new().rows(sums(desk, now));
    let page = match desk.waiting().next() {
        None => page.text("Nobody needs anything. Write /request when you do."),
        Some(_) => page.heading("Waiting for somebody").rows(
            desk.waiting()
                .map(|r| row(r).primary(PRESS, "I'll take it")),
        ),
    };
    if desk.taken().next().is_none() {
        return page;
    }
    let taken = desk.taken().map(|(request, who)| {
        let row = row(request).person(who).tone(RowTone::Busy);
        row.button(PRESS, "Done")
    });
    page.heading("Somebody's on it").rows(taken)
}

fn sums(desk: &Desk, now: OffsetDateTime) -> [Row; 2] {
    let oldest = Row::new("oldest").title("The oldest has waited");
    let oldest = match desk.longest_wait(now) {
        None => oldest.value("Nobody waits").tone(RowTone::Good),
        Some(wait) => oldest.value(in_words(wait)).tone(match wait {
            _ if wait > TOO_LONG => RowTone::Bad,
            _ if wait > LONG => RowTone::Warning,
            _ => RowTone::Good,
        }),
    };
    let done = Row::new("done").title("Done so far");
    [oldest, done.value(desk.done.to_string())]
}

fn row(request: &Request) -> Row {
    Row::new(request.number.to_string())
        .person(request.by)
        .title(&request.what)
        .at(request.at)
}

/// Roughly: a page that changed every minute would tell nobody more.
fn in_words(wait: Duration) -> String {
    match (wait.whole_days(), wait.whole_hours(), wait.whole_minutes()) {
        (0, 0, 0..5) => "a moment".to_owned(),
        (0, 0, minutes) => format!("{} minutes", minutes / 5 * 5),
        (0, 1, _) => "an hour".to_owned(),
        (0, hours, _) => format!("{hours} hours"),
        (1, ..) => "a day".to_owned(),
        (days, ..) => format!("{days} days"),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_bot::types::UserId;

    use super::*;
    use crate::desk::LONGEST;

    #[test]
    fn a_full_list_is_still_a_page_yapp_takes() {
        let noon = datetime!(2026-12-25 12:00 UTC);
        let mut desk = Desk::default();
        assert_eq!(page(&desk, noon).problems(), []);
        while desk
            .ask(&"w".repeat(LONGEST * 2), UserId::new(), noon)
            .is_some()
        {}
        assert_eq!(page(&desk, noon).problems(), []);
        for number in 1..=20 {
            desk.press(&number.to_string(), UserId::new());
        }
        assert_eq!(page(&desk, noon).problems(), []);
    }

    #[test]
    fn waits_are_said_roughly() {
        let said = [2, 14, 59, 60, 190, 60 * 30, 60 * 72].map(Duration::minutes);
        let said = said.map(in_words);
        let expected = [
            "a moment",
            "10 minutes",
            "55 minutes",
            "an hour",
            "3 hours",
            "a day",
            "3 days",
        ];
        assert_eq!(said, expected);
    }
}
