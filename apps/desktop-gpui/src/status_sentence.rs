//! Status sentences (`profile_extras.v1`) as the app shows and sets them: a short line
//! beside your name ("Focusing until 17:00") that replaces the status word where it
//! shows, and goes by itself when its end passes.
//!
//! The words and times are decided here without GPUI; [`EndTimer`] redraws a view when a
//! sentence it shows ends, as client-core sends no event then.

mod until;

use std::time::Duration;

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, div, px,
};
use time::{OffsetDateTime, PrimitiveDateTime};
use yapp_domain::{MAX_STATUS_TEXT_CHARS, Status};

use crate::local_time;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

pub use until::until_words;

/// When a sentence goes by itself: the choices offered as you set one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusEnd {
    Never,
    InAnHour,
    EndOfToday,
}

impl StatusEnd {
    pub const ALL: [StatusEnd; 3] = [StatusEnd::Never, StatusEnd::InAnHour, StatusEnd::EndOfToday];

    pub fn label(self) -> &'static str {
        match self {
            StatusEnd::Never => "Never",
            StatusEnd::InAnHour => "In 1 hour",
            StatusEnd::EndOfToday => "End of today",
        }
    }

    /// The moment a sentence set at `now` with this end goes: `None` for never; the end
    /// of today is the next midnight on this computer's clock.
    pub fn at(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        match self {
            StatusEnd::Never => None,
            StatusEnd::InAnHour => Some(now + time::Duration::hours(1)),
            StatusEnd::EndOfToday => local_time::instant(end_of_today(local_time::wall_clock(now))),
        }
    }
}

/// When a sentence set at `now` goes: at `end` if one was picked; otherwise when the
/// sentence already went (`kept`), if that's still ahead; otherwise never. Typing new
/// words doesn't drop the end you set.
pub fn clear_at(
    end: Option<StatusEnd>,
    kept: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> Option<OffsetDateTime> {
    match end {
        Some(end) => end.at(now),
        None => kept.filter(|at| *at > now),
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
        .aria_label(SharedString::from(said.clone()))
        .text_size(px(t.size.caption))
        .text_color(if over {
            t.colors.danger
        } else {
            t.colors.muted
        })
        .child(said)
}

/// "Clears at 17:00" under the "Clear it" choices while none is picked: the end the
/// sentence keeps, said to a screen reader too.
pub fn clears_note(
    id: &'static str,
    at: OffsetDateTime,
    now: OffsetDateTime,
    t: &Theme,
) -> Stateful<Div> {
    let said = clears_line(at, now);
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(SharedString::from(said.clone()))
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(said)
}

/// The "Clear it" choices side by side, `chosen` raised (none: as saved); picking one
/// calls `pick`. Each is `{id}-{n}` (0 for Never).
pub fn end_strip<V: 'static>(
    id: &'static str,
    chosen: Option<StatusEnd>,
    t: &Theme,
    cx: &mut Context<V>,
    pick: fn(&mut V, StatusEnd, &mut Context<V>),
) -> Stateful<Div> {
    StatusEnd::ALL
        .into_iter()
        .enumerate()
        .fold(segmented(id, "Clear it", t), |strip, (n, end)| {
            strip.child(
                segment(
                    SharedString::from(format!("{id}-{n}")),
                    end.label(),
                    chosen == Some(end),
                    t,
                )
                .debug_selector(move || format!("{id}-{n}"))
                .on_click(cx.listener(move |view, _, _, cx| pick(view, end, cx))),
            )
        })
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

/// When a sentence that ends at `clear_at` goes, in words on this computer's clock:
/// "Clears at 17:00" today, "Clears 20 Dec, 09:00" on another day.
pub fn clears_line(clear_at: OffsetDateTime, now: OffsetDateTime) -> String {
    let (at, today) = (
        local_time::wall_clock(clear_at),
        local_time::wall_clock(now),
    );
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    match at.date() == today.date() {
        true => format!("Clears at {clock}"),
        false => format!("Clears {} {}, {clock}", at.day(), short_month(at.month())),
    }
}

/// A month's first three letters ("Dec").
fn short_month(month: time::Month) -> &'static str {
    use time::Month::*;
    match month {
        January => "Jan",
        February => "Feb",
        March => "Mar",
        April => "Apr",
        May => "May",
        June => "Jun",
        July => "Jul",
        August => "Aug",
        September => "Sep",
        October => "Oct",
        November => "Nov",
        December => "Dec",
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
        assert_eq!(labels, ["Never", "In 1 hour", "End of today"]);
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
    fn an_end_today_says_its_time_and_another_day_its_date() {
        let now = OffsetDateTime::now_utc();
        let soon = now + time::Duration::minutes(1);
        let wall = local_time::wall_clock(soon);
        let line = clears_line(soon, now);
        if wall.date() == local_time::wall_clock(now).date() {
            assert_eq!(
                line,
                format!("Clears at {:02}:{:02}", wall.hour(), wall.minute())
            );
        }
        let later = now + time::Duration::days(2);
        assert!(clears_line(later, now).starts_with("Clears "));
        assert!(clears_line(later, now).contains(", "), "with its date");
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
