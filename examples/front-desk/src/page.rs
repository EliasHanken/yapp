//! What the panel shows.

use time::{Duration, OffsetDateTime};
use yapp_bot::types::RowTone;
use yapp_bot::{PanelPage, Row};

use crate::desk::{Desk, Request};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const TAKE: &str = "take";
pub const DONE: &str = "done";

/// Longer than this is too long, and much longer is bad.
const LONG: Duration = Duration::hours(1);
const TOO_LONG: Duration = Duration::hours(4);

pub fn page(desk: &Desk, now: OffsetDateTime) -> PanelPage {
    let page = PanelPage::new().rows(sums(desk, now));
    let page = match desk.waiting().next() {
        None => page.text("Nobody needs anything. Write /request when you do."),
        Some(_) => page
            .heading("Waiting for somebody")
            .rows(desk.waiting().map(|r| row(r).primary(TAKE, "I'll take it"))),
    };
    if desk.taken().next().is_none() {
        return page;
    }
    let taken = desk.taken().map(|(request, who)| {
        let row = row(request).person(who).tone(RowTone::Busy);
        row.button(DONE, "Done")
    });
    page.heading("Somebody's on it").rows(taken)
}

fn sums(desk: &Desk, now: OffsetDateTime) -> [Row; 2] {
    // The time itself: YAPP says how long ago that is, and keeps it right.
    let oldest = match desk.oldest() {
        None => Row::new("oldest")
            .title("Waiting")
            .value("Nobody")
            .tone(RowTone::Good),
        Some(since) => {
            (Row::new("oldest").title("Waiting since").at(since)).tone(match now - since {
                wait if wait > TOO_LONG => RowTone::Bad,
                wait if wait > LONG => RowTone::Warning,
                _ => RowTone::Good,
            })
        }
    };
    let done = Row::new("done").title("Done so far");
    [oldest, done.value(desk.done.to_string())]
}

/// Without its time, which would take half of a narrow row: the oldest stands first, and its
/// time above them.
fn row(request: &Request) -> Row {
    Row::new(request.number.to_string())
        .person(request.by)
        .title(&request.what)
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
            desk.take(&number.to_string(), UserId::new());
        }
        assert_eq!(page(&desk, noon).problems(), []);
    }

    #[test]
    fn a_long_wait_stands_out() {
        let noon = datetime!(2026-12-25 12:00 UTC);
        let mut desk = Desk::default();
        desk.ask("A key", UserId::new(), noon);
        let looks = |minutes| {
            let page = page(&desk, noon + Duration::minutes(minutes));
            let page = format!("{page:?}");
            [RowTone::Good, RowTone::Warning, RowTone::Bad]
                .into_iter()
                .find(|tone| page.contains(&format!("{tone:?}")))
        };
        assert_eq!(looks(59), Some(RowTone::Good));
        assert_eq!(looks(61), Some(RowTone::Warning));
        assert_eq!(looks(241), Some(RowTone::Bad));
    }
}
