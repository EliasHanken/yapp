//! Status sentences (`profile_extras.v1`) as the app shows and sets them: a short line
//! beside your name ("Focusing until 17:00") that replaces the status word where it
//! shows, and goes by itself when its end passes.
//!
//! The words and times are decided here without GPUI: an end written in the words
//! (`reading`), the emoji before them (`icon`), what setting them will do (`plan`), and how
//! one reads wherever it's shown ([`Sentence`]).
//! [`EndTimer`] redraws a view when a sentence it shows ends, as client-core sends no
//! event then.

mod icon;
mod plan;
mod reading;
mod sentence;
pub(crate) mod until;

use std::time::Duration;

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Task, div, prelude::FluentBuilder as _,
    px,
};
use time::{OffsetDateTime, PrimitiveDateTime};
use yapp_domain::{MAX_STATUS_TEXT_CHARS, Status};

use crate::local_time;
use crate::theme::Theme;
use crate::ui::focus::reachable;

pub use icon::{ICONS, icon_name, split_icon, with_icon};
pub use plan::{EndFrom, Ending, Marked, Plan, plan, without_end};
pub use sentence::Sentence;

/// When a sentence goes by itself: the choices offered as you set one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusEnd {
    Never,
    InHalfAnHour,
    InAnHour,
    EndOfToday,
}

impl StatusEnd {
    pub const ALL: [StatusEnd; 4] = [
        StatusEnd::Never,
        StatusEnd::InHalfAnHour,
        StatusEnd::InAnHour,
        StatusEnd::EndOfToday,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StatusEnd::Never => "No end",
            StatusEnd::InHalfAnHour => "30 min",
            StatusEnd::InAnHour => "1 hour",
            StatusEnd::EndOfToday => "Today",
        }
    }

    /// The moment a sentence set at `now` with this end goes: `None` for never; the end
    /// of today is the next midnight on this computer's clock.
    pub fn at(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        match self {
            StatusEnd::Never => None,
            StatusEnd::InHalfAnHour => Some(now + time::Duration::minutes(30)),
            StatusEnd::InAnHour => Some(now + time::Duration::hours(1)),
            StatusEnd::EndOfToday => local_time::instant(end_of_today(local_time::wall_clock(now))),
        }
    }
}

/// The midnight that ends the day `wall` (a wall-clock time) is in.
pub fn end_of_today(wall: PrimitiveDateTime) -> PrimitiveDateTime {
    let tomorrow = wall.date().next_day().unwrap_or(wall.date());
    PrimitiveDateTime::new(tomorrow, time::Time::MIDNIGHT)
}

/// How much of the room a sentence uses, as the counter under its field says: "12/80".
pub fn counter(text: &str) -> String {
    format!("{}/{MAX_STATUS_TEXT_CHARS}", text.trim().chars().count())
}

/// The counter under a sentence's field: "12/80", and in words as well as in the danger
/// colour once it's too long ("81/80, too long").
pub fn counter_label(id: &'static str, text: &str, t: &Theme) -> Stateful<Div> {
    let over = too_long(text);
    let said = match over {
        true => format!("{}, too long", counter(text)),
        false => counter(text),
    };
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(SharedString::from(said.clone()))
        .text_size(px(t.size.caption))
        .text_color(if over {
            t.colors.danger
        } else {
            t.colors.muted
        })
        .child(said)
}

/// When a status goes, or how to say so in it ([`Plan::says`]), under its choices; told to
/// a screen reader as it changes, and in the danger colour once its end has passed.
pub fn end_note(id: &'static str, plan: &Plan, now: OffsetDateTime, t: &Theme) -> Stateful<Div> {
    let said = plan.says(now);
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(SharedString::from(said.clone()))
        .text_size(px(t.size.caption))
        .text_color(if plan.has_ended(now) {
            t.colors.danger
        } else {
            t.colors.muted
        })
        .child(said)
}

/// When a status goes: the choices as chips, with the one `marked`, and another end it has
/// after them. Picking one calls `pick`. Each is `{id}-{n}`, 0 for no end.
pub fn ends<V: 'static>(
    id: &'static str,
    marked: &Marked,
    t: &Theme,
    cx: &mut Context<V>,
    pick: fn(&mut V, StatusEnd, &mut Context<V>),
) -> Stateful<Div> {
    let choices = StatusEnd::ALL.into_iter().enumerate().map(|(n, end)| {
        let chosen = *marked == Marked::Choice(end);
        chip(
            SharedString::from(format!("{id}-{n}")),
            end.label(),
            chosen,
            t,
        )
        .map(reachable)
        .debug_selector(move || format!("{id}-{n}"))
        .cursor_pointer()
        .hover(|s| s.bg(t.colors.hover))
        .focus_visible(|s| s.border_color(t.colors.focus_ring))
        .on_click(cx.listener(move |view, _, _, cx| pick(view, end, cx)))
    });
    let clock = match marked {
        Marked::Clock(clock) => Some(chip(
            SharedString::from(format!("{id}-clock")),
            clock.clone(),
            true,
            t,
        )),
        Marked::Choice(_) => None,
    };
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label("When it goes")
        .flex()
        .flex_wrap()
        .gap(px(5.0))
        .children(choices)
        .children(clock)
}

fn chip(
    id: SharedString,
    label: impl Into<SharedString>,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_toggled(chosen.into())
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .text_size(px(t.size.small))
        .map(|d| match chosen {
            true => d
                .bg(c.selected)
                .border_color(c.muted)
                .text_color(c.text)
                .font_weight(FontWeight::SEMIBOLD),
            false => d.border_color(c.line).text_color(c.soft),
        })
        .child(label)
}

/// Whether `text` is too long to set.
pub fn too_long(text: &str) -> bool {
    text.trim().chars().count() > MAX_STATUS_TEXT_CHARS
}

/// What shows beside a name: the sentence if there is one, else the status word.
pub fn shown(sentence: Option<&str>, status: Status) -> String {
    match sentence {
        Some(text) => text.to_owned(),
        None => crate::status::label(status).to_owned(),
    }
}

/// Redraws a view when a moment it shows passes (a sentence's end), one moment at a
/// time: following a new one cancels the wait for the old.
#[derive(Default)]
pub struct EndTimer {
    at: Option<OffsetDateTime>,
    _wait: Option<Task<()>>,
}

impl EndTimer {
    /// Redraw the view at `at` (nothing for `None`), unless it's already waiting for it.
    /// Call it as the view renders what ends then.
    pub fn follow<V: 'static>(&mut self, at: Option<OffsetDateTime>, cx: &mut Context<V>) {
        if self.at == at {
            return;
        }
        self.at = at;
        self._wait = at.map(|at| {
            let wait = time_left(at, OffsetDateTime::now_utc());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }
}

/// How long from `now` until `at`, a little past it so what's drawn then has gone; none
/// if it has passed.
fn time_left(at: OffsetDateTime, now: OffsetDateTime) -> Duration {
    let left = (at - now).whole_milliseconds().max(0);
    Duration::from_millis(u64::try_from(left).unwrap_or(u64::MAX)) + Duration::from_millis(50)
}

/// The start of the minute after `now`: when a clock showing hours and minutes changes.
pub fn next_minute(now: OffsetDateTime) -> OffsetDateTime {
    let floored = now
        .replace_second(0)
        .and_then(|t| t.replace_nanosecond(0))
        .unwrap_or(now);
    floored + time::Duration::minutes(1)
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn the_end_of_today_is_the_next_midnight() {
        assert_eq!(
            end_of_today(datetime!(2026-12-19 14:32)),
            datetime!(2026-12-20 0:00)
        );
        assert_eq!(
            end_of_today(datetime!(2026-12-31 23:59)),
            datetime!(2027-01-01 0:00),
            "across a year"
        );
        assert_eq!(
            end_of_today(datetime!(2026-12-19 0:00)),
            datetime!(2026-12-20 0:00),
            "midnight starts a day, it doesn't end it"
        );
    }

    #[test]
    fn each_end_is_a_moment_after_now() {
        let now = datetime!(2026-12-19 13:32 UTC);
        assert_eq!(StatusEnd::Never.at(now), None);
        assert_eq!(
            StatusEnd::InHalfAnHour.at(now),
            Some(datetime!(2026-12-19 14:02 UTC))
        );
        assert_eq!(
            StatusEnd::InAnHour.at(now),
            Some(datetime!(2026-12-19 14:32 UTC))
        );
        let tonight = StatusEnd::EndOfToday.at(now).expect("a moment");
        assert!(tonight > now);
        assert!(tonight - now <= time::Duration::hours(25));
        let wall = local_time::wall_clock(tonight);
        assert_eq!((wall.hour(), wall.minute()), (0, 0), "midnight here");
    }

    #[test]
    fn the_choices_read_as_words() {
        let labels: Vec<_> = StatusEnd::ALL.into_iter().map(StatusEnd::label).collect();
        assert_eq!(labels, ["No end", "30 min", "1 hour", "Today"]);
    }

    #[test]
    fn the_counter_counts_characters_up_to_80() {
        assert_eq!(counter(""), "0/80");
        assert_eq!(
            counter(" On a train "),
            "10/80",
            "spaces around aren't counted"
        );
        assert_eq!(counter(&"é".repeat(80)), "80/80", "characters, not bytes");
        assert!(!too_long(&"é".repeat(80)));
        assert!(too_long(&"a".repeat(81)));
        let painted = with_icon(Some("🎨"), &"a".repeat(78));
        assert_eq!(counter(&painted), "80/80", "its icon counts");
        assert!(too_long(&with_icon(Some("🎨"), &"a".repeat(79))));
    }

    #[test]
    fn a_sentence_replaces_the_status_word() {
        assert_eq!(
            shown(Some("Focusing until 17:00"), Status::DoNotDisturb),
            "Focusing until 17:00"
        );
        assert_eq!(shown(None, Status::DoNotDisturb), "Do not disturb");
    }

    #[test]
    fn a_wait_ends_just_past_its_moment_or_at_once() {
        let now = datetime!(2026-12-19 13:32 UTC);
        assert_eq!(
            time_left(now + time::Duration::seconds(2), now),
            Duration::from_millis(2050)
        );
        assert_eq!(
            time_left(now - time::Duration::seconds(2), now),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn the_next_minute_starts_on_the_minute() {
        assert_eq!(
            next_minute(datetime!(2026-12-19 13:32:41.5 UTC)),
            datetime!(2026-12-19 13:33 UTC)
        );
        assert_eq!(
            next_minute(datetime!(2026-12-19 23:59:00 UTC)),
            datetime!(2026-12-20 0:00 UTC)
        );
    }
}
