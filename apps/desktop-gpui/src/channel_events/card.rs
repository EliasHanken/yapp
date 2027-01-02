//! An event as it's drawn, on its message and on the Events page: its name, when it is on
//! your clock, where, what it's about, who's going, and your answer. What's pressed is an
//! [`Act`], which the shell carries out ([`super`]).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::channel_events::is_over;
use yapp_domain::{ChannelId, RemindBefore};
use yapp_protocol::channel_events::{EventDay, EventDto, MyEventDto};

use super::joining::{Door, VoicePlace};
use super::words;
use crate::icons::{Icon, icon};
use crate::room_row::ONLY_SOME_JOIN;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::{reachable, ring_around, says_disabled};
use crate::ui::in_view::in_view;
use crate::ui::menu::{Menu, MenuItem};
use crate::ui::note::note;
use crate::ui::pill;
use crate::ui::steady::steady_button;

/// The widest an event's card gets, as a poll's.
pub(super) const CARD_WIDTH: f32 = 420.0;

/// What someone does with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Going(EventDay, bool),
    Interested(bool),
    Remind(RemindBefore),
    Change,
    Cancel,
    Delete,
    ShowInChannel,
    /// Join its voice channel, this one.
    Join(ChannelId),
}

/// What a press does, whoever draws the card.
pub(super) type OnAct = Rc<dyn Fn(Act, &mut Window, &mut App)>;

/// What's known around an event, to draw it.
pub(super) struct Around<'a> {
    pub(super) t: Theme,
    pub(super) tz: &'a TimeZone,
    pub(super) now: OffsetDateTime,
    /// The voice channel it's in, if you can see it.
    pub(super) voice: Option<VoicePlace>,
    /// An answer of yours is on its way: nothing is pressed meanwhile.
    pub(super) busy: bool,
    /// On the page its name is the page's.
    pub(super) named: bool,
}

/// Whether you may answer `event`: it's neither cancelled nor over.
pub(super) fn answerable(event: &EventDto, now: OffsetDateTime) -> bool {
    !event.cancelled && !is_over(event, now)
}

/// What Going does now: `None` if there's nothing to answer.
pub(super) fn going_act(event: &EventDto) -> Option<Act> {
    let day = EventDay(event.dates.first()?.day);
    let going = event.mine.as_ref().is_some_and(|m| m.going.contains(&day));
    Some(Act::Going(day, !going))
}

pub(super) fn interested_act(event: &EventDto) -> Act {
    Act::Interested(!event.mine.as_ref().is_some_and(|m| m.interested))
}

/// The ⋯ menu's items: when you're reminded, if you're coming, and what its makers do.
pub(super) fn menu(
    event: &EventDto,
    may_change: bool,
    may_delete: bool,
    now: OffsetDateTime,
    t: &Theme,
) -> Menu<Act> {
    let mut menu = Menu::new(
        format!("event-menu-{}", event.message_id),
        format!("Event: {}", event.name),
    )
    .width(230.0);
    let open = answerable(event, now);
    let coming = |m: &&MyEventDto| m.interested || !m.going.is_empty();
    let mut divide = false;
    if let Some(mine) = event.mine.as_ref().filter(coming).filter(|_| open) {
        menu = menu.note("Remind me", t.colors.muted);
        for remind in RemindBefore::ALL {
            menu = menu.item(
                MenuItem::new(Act::Remind(remind), words::remind_choice(remind))
                    .checked(remind == mine.remind),
            );
        }
        divide = true;
    }
    if may_change && open {
        if divide {
            menu = menu.separator();
        }
        menu = menu
            .item(MenuItem::new(Act::Change, "Change…").icon(Icon::Edit))
            .item(
                MenuItem::new(Act::Cancel, "Cancel event")
                    .icon(Icon::Ban)
                    .danger(),
            );
        divide = true;
    }
    if may_delete {
        if divide {
            menu = menu.separator();
        }
        menu = menu.item(
            MenuItem::new(Act::Delete, "Delete")
                .icon(Icon::Delete)
                .danger(),
        );
    }
    menu
}

/// Whether [`menu`] has anything in it.
pub(super) fn has_menu(
    event: &EventDto,
    may_change: bool,
    may_delete: bool,
    now: OffsetDateTime,
) -> bool {
    let coming = (event.mine.as_ref()).is_some_and(|m| m.interested || !m.going.is_empty());
    may_delete || (answerable(event, now) && (may_change || coming))
}

/// The event, with `more` (its ⋯) at the end of its name.
pub(super) fn body(
    event: &EventDto,
    around: &Around<'_>,
    more: Option<AnyElement>,
    act: OnAct,
) -> Div {
    let (t, c) = (around.t, around.t.colors);
    let date = event.dates.first();
    // On its message the card's name says when it is and who goes.
    let line = |glyph: Icon, text: String, named: bool| {
        let text = SharedString::from(text);
        div()
            .id(SharedString::from(format!(
                "event-line-{}-{text}",
                event.message_id
            )))
            .when(!named, |d| d.role(Role::Note).aria_label(text.clone()))
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .child(icon(glyph, 14.0, c.muted).mt(px(2.0)).flex_none())
            .child(div().flex_1().min_w_0().child(text))
    };
    let when = date.map(|d| {
        let (on, off) = (
            words::when(d, event.minutes, around.now, around.tz),
            words::away(d, event.minutes, around.now, around.tz),
        );
        let text = match event.cancelled {
            true => on,
            false => format!("{on}, {off}"),
        };
        line(Icon::Pending, text, around.named)
            .when(!event.cancelled, |d| d.font_weight(FontWeight::MEDIUM))
            .when(event.cancelled, |d| d.line_through().text_color(c.muted))
    });
    let elsewhere = date
        .filter(|_| !event.cancelled)
        .and_then(|d| words::elsewhere(event, d, around.tz));
    let place = match (&around.voice, event.in_voice) {
        (Some(voice), _) => Some(format!("In {}", voice.name)),
        (None, true) => Some("In a voice room you can’t see".to_owned()),
        (None, false) => None,
    };
    let heading = around.named.then(|| {
        div()
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .child(
                icon(
                    Icon::Calendar,
                    16.0,
                    if event.cancelled { c.muted } else { c.soft },
                )
                .mt(px(2.0))
                .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(event.cancelled, |d| d.text_color(c.soft))
                    .child(event.name.clone()),
            )
            .when(event.cancelled, |d| d.child(pill::tag("Cancelled", &t)))
            .children(more)
    });
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(2))
        .text_size(px(t.size.small))
        .children(heading)
        .children(when)
        .children(elsewhere.map(|text| {
            note(text, &t)
                .id(SharedString::from(format!(
                    "event-elsewhere-{}",
                    event.message_id
                )))
                .pl(px(22.0))
                .text_size(px(t.size.caption))
        }))
        .children(place.map(|text| line(Icon::Voice, text, false)))
        .when(!event.text.is_empty(), |d| {
            let id = SharedString::from(format!("event-text-{}", event.message_id));
            d.child(note(event.text.clone(), &t).id(id).text_color(c.soft))
        })
        .children(
            date.filter(|_| !event.cancelled)
                .map(|d| line(Icon::Members, words::going(d), around.named).text_color(c.soft)),
        )
        .when(answerable(event, around.now), |d| {
            let answers = answers(event, around, act);
            d.children(answers.map(|answers| match around.named {
                true => answers,
                false => in_view("event-answers", answers).into_any_element(),
            }))
        })
}

/// "Still coming?" after a move, then Going and Interested, and Join once people gather.
fn answers(event: &EventDto, around: &Around<'_>, act: OnAct) -> Option<AnyElement> {
    let (t, c) = (around.t, around.t.colors);
    let mine = event.mine.clone().unwrap_or_default();
    let day = EventDay(event.dates.first()?.day);
    let (going, asked_again) = (mine.going.contains(&day), mine.asked_again.contains(&day));
    let choice = |id: &str, label: &'static str, on: bool, does: Act| {
        let act = act.clone();
        answer(
            SharedString::from(format!("event-{id}-{}", event.message_id)),
            label,
            on,
            &event.name,
            around.busy,
            &t,
        )
        .when(!around.busy, |d| {
            d.on_click(move |_, window, cx| act(does, window, cx))
        })
    };
    let join = around.voice.as_ref().map(|voice| match voice.door {
        Door::Quiet => None,
        Door::OnlySome => Some(
            note(ONLY_SOME_JOIN, &t)
                .id(SharedString::from(format!(
                    "event-only-some-{}",
                    event.message_id
                )))
                .debug_selector(|| "event-only-some".into())
                .into_any_element(),
        ),
        Door::Open(way) => {
            let id = SharedString::from(format!("event-join-{}", event.message_id));
            let (selector, act) = (id.to_string(), act.clone());
            let name = format!("{} {}, {}", way.word, voice.name, event.name);
            let button = button::primary_button(id.clone(), way.word, true, &t)
                .aria_label(SharedString::from(name))
                .debug_selector(move || selector);
            // It comes by itself, and moves when an answer beside it goes.
            let steady = steady_button(id, button, move |window, cx| {
                act(Act::Join(way.room), window, cx)
            });
            Some(steady.into_any_element())
        }
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .when(asked_again, |d| {
                d.child(
                    note("It has a new time. Still coming?", &t)
                        .id(SharedString::from(format!(
                            "event-moved-{}",
                            event.message_id
                        )))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.text),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(choice("going", "Going", going, Act::Going(day, !going)))
                    .when(asked_again, |d| {
                        d.child(choice(
                            "not-going",
                            "Not any more",
                            false,
                            Act::Going(day, false),
                        ))
                    })
                    .child(choice(
                        "interested",
                        "Interested",
                        mine.interested,
                        Act::Interested(!mine.interested),
                    ))
                    // Last: it comes by itself, and must not push an answer from under a click.
                    .children(join.flatten()),
            )
            .into_any_element(),
    )
}

/// One of your answers: pressed again, it's taken back.
fn answer(
    id: SharedString,
    label: &'static str,
    on: bool,
    event: &str,
    busy: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let ink = if on { c.on_act } else { c.text };
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(Role::Button)
        .aria_label(SharedString::from(match on {
            true => format!("{label}, {event}. On: press to take it back"),
            false => format!("{label}, {event}"),
        }))
        .aria_selected(on)
        .map(reachable)
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .px(Theme::space(3))
        .py(px(5.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(if on { c.act } else { c.line })
        .when(on, |d| d.bg(c.act))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .focus_visible(|s| match on {
            true => s.shadow(ring_around(&c)),
            false => s.border_color(c.focus_ring),
        })
        .when(!busy, |d| {
            d.cursor_pointer().hover(|s| match on {
                true => s.opacity(0.9),
                false => s.border_color(c.text),
            })
        })
        .when(busy, |d| says_disabled(d).opacity(0.7))
        .when(on, |d| d.child(icon(Icon::Check, 14.0, ink)))
        .child(label)
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::super::testing::an_event;
    use super::*;

    #[test]
    fn whats_offered_goes_with_whats_yours_and_ends_with_the_event() {
        let now = OffsetDateTime::now_utc();
        let mut event = an_event("Games", now + Duration::hours(1));
        assert!(answerable(&event, now));
        assert!(!has_menu(&event, false, false, now), "nothing to choose");
        assert!(has_menu(&event, true, false, now));
        let day = EventDay(event.dates[0].day);
        assert_eq!(going_act(&event), Some(Act::Going(day, true)));
        if let Some(mine) = event.mine.as_mut() {
            mine.going = vec![day];
        }
        assert_eq!(going_act(&event), Some(Act::Going(day, false)));
        assert!(has_menu(&event, false, false, now), "when to be reminded");
        event.cancelled = true;
        assert!(!answerable(&event, now));
        assert!(!has_menu(&event, true, false, now));
        assert!(
            has_menu(&event, false, true, now),
            "it can still be deleted"
        );
        event.cancelled = false;
        assert!(!answerable(&event, now + Duration::hours(2)), "over");
    }
}
