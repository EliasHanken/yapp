//! Events made by someone you blocked, one rule for every place they'd show:
//!
//! - You haven't answered: it's hidden. It isn't in the list of what's coming, and its card
//!   is folded in the channel as any message of theirs.
//! - You had answered: your plans don't vanish with whoever made them. It's shown in full
//!   in the list, on its card and in Activity. Only a notification, which others may see
//!   and which comes unasked, leaves out its maker's words: its name and its text.

use std::sync::Arc;

use yapp_protocol::channel_events::EventDto;

/// Whether you answered `event`. A yes from before it moved counts: you're asked about it
/// again. So does a reminder, which the server gives only to those who are coming.
fn answered(event: &EventDto) -> bool {
    event.mine.as_ref().is_some_and(|mine| {
        mine.interested
            || !mine.going.is_empty()
            || !mine.asked_again.is_empty()
            || mine.reminder.is_some()
    })
}

/// Whether `event` is hidden, by whether you `blocked` its maker.
pub(crate) fn hidden(event: &EventDto, blocked: bool) -> bool {
    blocked && !answered(event)
}

/// `event`, one you answered, as a notification tells of it: without a name (empty) and without its text
/// if you `blocked` its maker.
pub(crate) fn told(event: &Arc<EventDto>, blocked: bool) -> Arc<EventDto> {
    match blocked {
        true => Arc::new(EventDto {
            name: String::new(),
            text: String::new(),
            ..EventDto::clone(event)
        }),
        false => event.clone(),
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::channel_events::{EventDay, MyEventDto};

    use super::super::testing::an_event;
    use super::*;

    #[test]
    fn one_you_answered_isnt_hidden_whatever_the_answer() {
        let mut event = an_event("games", 1);
        let day = EventDay(event.dates[0].day);
        assert!(hidden(&event, true) && !hidden(&event, false));
        for mine in [
            MyEventDto {
                interested: true,
                ..MyEventDto::default()
            },
            MyEventDto {
                going: vec![day],
                ..MyEventDto::default()
            },
            MyEventDto {
                asked_again: vec![day],
                ..MyEventDto::default()
            },
        ] {
            event.mine = Some(mine);
            assert!(!hidden(&event, true), "{:?}", event.mine);
        }
        // Until it's known what it is to you.
        event.mine = None;
        assert!(hidden(&event, true));
    }

    #[test]
    fn whats_told_of_a_plan_has_nothing_its_blocked_maker_wrote() {
        let mut event = an_event("games", 1);
        event.text = "bring snacks".into();
        let event = Arc::new(event);
        assert_eq!(told(&event, false), event);
        let told = told(&event, true);
        assert_eq!((told.name.as_str(), told.text.as_str()), ("", ""));
        assert_eq!(told.dates, event.dates);
    }
}
