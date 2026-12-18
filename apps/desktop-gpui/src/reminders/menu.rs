//! More › Remind me… (beta slice 9): the page of the message menu that sets, moves or
//! clears a reminder. Which items it has is [`entries`] (plain data, tested); the
//! menu itself is drawn in `message_row::toolbar`, and what's chosen is done in
//! [`crate::reminders`].

use time::{Duration, PrimitiveDateTime, Time};
use yapp_client_core::scheduled::when::describe;

use crate::icons::Icon;

/// When "Tomorrow at 9" lands.
const NINE: Time = time::macros::time!(9:00);

/// When to be reminded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemindAt {
    /// This long from now.
    In(Duration),
    /// At this wall-clock time.
    At(PrimitiveDateTime),
}

/// What an item on the page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemindAction {
    Set(RemindAt),
    PickTime,
    /// Turn "Only if nobody replies" on or off; the page stays open.
    UnlessReplied,
    /// Clear the reminder there is.
    Clear,
}

/// One item on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub action: RemindAction,
    pub label: &'static str,
    pub detail: Option<String>,
    pub glyph: Option<Icon>,
    /// For the toggle: whether it's on.
    pub checked: Option<bool>,
}

impl Entry {
    fn new(action: RemindAction, label: &'static str) -> Entry {
        Entry {
            action,
            label,
            detail: None,
            glyph: None,
            checked: None,
        }
    }
}

/// The reminder a message has, as the page tells of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Existing {
    /// When it reminds, on the wall clock.
    pub at: PrimitiveDateTime,
    pub due: bool,
}

/// The page's items at `now`: the quick times and "Pick a time…"; for your own
/// message (`own`), "Only if nobody replies" (on if `unless_replied`); and clearing the
/// reminder there is.
pub(crate) fn entries(
    now: PrimitiveDateTime,
    existing: Option<Existing>,
    own: bool,
    unless_replied: bool,
) -> Vec<Entry> {
    let soon = |minutes: i64, label| Entry {
        detail: Some(describe(now + Duration::minutes(minutes), now)),
        ..Entry::new(
            RemindAction::Set(RemindAt::In(Duration::minutes(minutes))),
            label,
        )
    };
    let tomorrow = now.date().next_day().unwrap_or(now.date()).with_time(NINE);
    let mut items = vec![
        soon(20, "In 20 minutes"),
        soon(60, "In an hour"),
        Entry {
            detail: Some(describe(tomorrow, now)),
            ..Entry::new(RemindAction::Set(RemindAt::At(tomorrow)), "Tomorrow at 9")
        },
        Entry {
            glyph: Some(Icon::Edit),
            ..Entry::new(RemindAction::PickTime, "Pick a time…")
        },
    ];
    if own {
        items.push(Entry {
            detail: Some("Not if someone writes after it first".into()),
            checked: Some(unless_replied),
            ..Entry::new(RemindAction::UnlessReplied, "Only if nobody replies")
        });
    }
    if let Some(set) = existing {
        let (label, detail) = match set.due {
            true => ("Clear reminder", "It's due now".to_owned()),
            false => (
                "Don't remind me",
                format!("Set for {}", describe(set.at, now)),
            ),
        };
        items.push(Entry {
            detail: Some(detail),
            glyph: Some(Icon::BellOff),
            ..Entry::new(RemindAction::Clear, label)
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-18 14:10);

    fn labels(items: &[Entry]) -> Vec<&str> {
        items.iter().map(|e| e.label).collect()
    }

    #[test]
    fn the_quick_times_then_picking_one() {
        let items = entries(NOW, None, false, false);
        assert_eq!(
            labels(&items),
            [
                "In 20 minutes",
                "In an hour",
                "Tomorrow at 9",
                "Pick a time…"
            ]
        );
        assert_eq!(items[0].detail.as_deref(), Some("today 14:30"));
        assert_eq!(
            items[1].action,
            RemindAction::Set(RemindAt::In(Duration::hours(1)))
        );
        assert_eq!(
            items[2].action,
            RemindAction::Set(RemindAt::At(datetime!(2026-12-19 9:00)))
        );
        assert_eq!(items[2].detail.as_deref(), Some("tomorrow 09:00"));
    }

    #[test]
    fn only_your_own_message_can_wait_for_a_reply() {
        let mine = entries(NOW, None, true, true);
        let toggle = mine.last().unwrap();
        assert_eq!(toggle.label, "Only if nobody replies");
        assert_eq!(toggle.checked, Some(true));
        assert!(!labels(&entries(NOW, None, false, false)).contains(&"Only if nobody replies"));
    }

    #[test]
    fn a_reminder_there_is_can_be_cleared() {
        let waiting = Existing {
            at: datetime!(2026-12-18 15:00),
            due: false,
        };
        let last = entries(NOW, Some(waiting), false, false).pop().unwrap();
        assert_eq!(
            (last.label, last.detail.as_deref()),
            ("Don't remind me", Some("Set for today 15:00"))
        );
        let due = Existing {
            due: true,
            ..waiting
        };
        let last = entries(NOW, Some(due), false, false).pop().unwrap();
        assert_eq!(last.label, "Clear reminder");
        assert_eq!(last.action, RemindAction::Clear);
    }
}
