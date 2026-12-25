//! What the panel shows.

use yapp_bot::types::RowTone;
use yapp_bot::{PanelPage, Row};

use crate::list::{Done, List, Thing};

/// What the buttons are called ([`yapp_bot::Bot::button`]).
pub const DID: &str = "did";
pub const AGAIN: &str = "again";

pub fn page(list: &List, done: &Done) -> PanelPage {
    let page = PanelPage::new().heading(&list.title);
    let page = match &list.text {
        Some(text) => page.text(text),
        None => page,
    };
    let (did, all) = (count(list, done), list.things.len());
    let so_far = Row::new("so-far")
        .title(if did == all { "All of it done" } else { "Done" })
        .value(format!("{did} of {all}"))
        .bar(did as u64, all as u64);
    let things = list.things.iter().zip(1..);
    let page = page
        .row(so_far)
        .divider()
        .rows(things.map(|(thing, number)| row(thing, number, done)));
    match did {
        0 => page,
        _ => page.divider().button(AGAIN, "Start over"),
    }
}

/// How much of the list is done. What was done and isn't on it any more doesn't count.
fn count(list: &List, done: &Done) -> usize {
    let on_it = list.things.iter().filter(|t| done.contains_key(&t.id));
    on_it.count()
}

fn row(thing: &Thing, number: usize, done: &Done) -> Row {
    let row = Row::new(&thing.id)
        .lead(number.to_string())
        .title(&thing.title);
    let row = match &thing.note {
        Some(note) => row.note(note),
        None => row,
    };
    match done.get(&thing.id) {
        Some(who) => row.person(*who).value("Done").tone(RowTone::Good),
        None => row.button(DID, "Did it"),
    }
}

#[cfg(test)]
mod tests {
    use yapp_bot::types::{UserId, WidgetNode};

    use super::*;

    /// The rows of `page` as people read them: title, value and button.
    fn rows(page: PanelPage) -> Vec<(String, String, String)> {
        let blocks = page.into_request().content;
        let rows = blocks.into_iter().filter_map(|block| match block {
            WidgetNode::Rows { rows } => Some(rows),
            _ => None,
        });
        let rows = rows.flatten().map(|row| {
            let button = row.button.map(|b| b.label);
            let or_empty = Option::unwrap_or_default;
            (or_empty(row.title), or_empty(row.value), or_empty(button))
        });
        rows.collect()
    }

    #[test]
    fn a_done_thing_says_so_and_loses_its_button() {
        let list = List::from_toml(include_str!("../tour.toml")).unwrap();
        let done = Done::from([
            ("room".to_owned(), UserId::new()),
            ("gone from the list".to_owned(), UserId::new()),
        ]);
        let rows = rows(page(&list, &done));
        assert_eq!(rows[0].1, "1 of 3");
        assert_eq!((rows[1].1.as_str(), rows[1].2.as_str()), ("", "Did it"));
        assert_eq!((rows[3].1.as_str(), rows[3].2.as_str()), ("Done", ""));
    }
}
