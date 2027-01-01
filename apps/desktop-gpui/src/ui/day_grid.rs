//! A month to pick a day in. The days are one stop for Tab: arrows go by day and week,
//! Page Up and Page Down by month, Home and End to the ends of the week, Enter picks. Days
//! gone by can't be picked. It holds only where you are; whoever shows it has the keys and
//! the pick.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, actions, div, prelude::FluentBuilder as _, px,
};
use time::{Date, Duration};

use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::focus::says_disabled;
use crate::ui::icon_button::IconButton;

actions!(
    yapp_day_grid,
    [
        DayBefore,
        DayAfter,
        WeekBefore,
        WeekAfter,
        MonthBefore,
        MonthAfter,
        WeekStart,
        WeekEnd,
        PickDay,
        PutAway
    ]
);

pub(crate) const KEY_CONTEXT: &str = "DayGrid";
/// The whole month: the days and the buttons over them.
pub(crate) const MONTH_CONTEXT: &str = "Month";
const CELL: f32 = 36.0;
const WEEK: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// What came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridEvent {
    Picked(Date),
    /// Escape: nothing was picked.
    PutAway,
}

pub(crate) struct DayGrid {
    theme: Theme,
    today: Date,
    /// The day the keys are on; its month is the one shown.
    at: Date,
    focus: FocusHandle,
}

impl EventEmitter<GridEvent> for DayGrid {}

impl Focusable for DayGrid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `date` some months on (or back), on the same day or the month's last.
fn months_on(date: Date, by: i32) -> Option<Date> {
    let months = date.year() * 12 + i32::from(u8::from(date.month())) - 1 + by;
    let month = time::Month::try_from(u8::try_from(months.rem_euclid(12)).ok()? + 1).ok()?;
    let year = months.div_euclid(12);
    let day = date.day().min(month.length(year));
    Date::from_calendar_date(year, month, day).ok()
}

/// The weeks that show `date`'s month, Monday first.
fn weeks(date: Date) -> Vec<[Date; 7]> {
    let Ok(first) = date.replace_day(1) else {
        return Vec::new();
    };
    let back = i64::from(first.weekday().number_days_from_monday());
    let last = date.month().length(date.year());
    let count = (back + i64::from(last) + 6) / 7;
    (0..count)
        .filter_map(|week| {
            let mut days = [first; 7];
            for (day, ix) in days.iter_mut().zip(0..) {
                *day = first.checked_add(Duration::days(week * 7 + ix - back))?;
            }
            Some(days)
        })
        .collect()
}

impl DayGrid {
    pub(crate) fn new(theme: Theme, today: Date, at: Date, cx: &mut Context<Self>) -> Self {
        DayGrid {
            theme,
            today,
            at: at.max(today),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    fn go(&mut self, to: Option<Date>, cx: &mut Context<Self>) {
        if let Some(to) = to {
            self.at = to.max(self.today);
            cx.notify();
        }
    }

    fn days(&mut self, by: i64, cx: &mut Context<Self>) {
        self.go(self.at.checked_add(Duration::days(by)), cx);
    }

    fn months(&mut self, by: i32, cx: &mut Context<Self>) {
        self.go(months_on(self.at, by), cx);
    }

    fn pick(&mut self, day: Date, cx: &mut Context<Self>) {
        if day >= self.today {
            self.at = day;
            cx.emit(GridEvent::Picked(day));
            cx.notify();
        }
    }

    fn render_day(&self, day: Date, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, c) = (self.theme, self.theme.colors);
        let (here, gone) = (day == self.at, day < self.today);
        let other_month = day.month() != self.at.month();
        div()
            .id((
                "day",
                u32::try_from(day.to_julian_day()).unwrap_or(0) as usize,
            ))
            .role(Role::GridCell)
            .aria_label(SharedString::from(format!(
                "{} {} {} {}{}",
                day.weekday(),
                day.day(),
                day.month(),
                day.year(),
                if day == self.today { ", today" } else { "" }
            )))
            .aria_selected(here)
            .when(here && focused, |d| d.aria_active_descendant())
            .size(px(CELL))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(match here && focused {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .when(here, |d| d.bg(c.selected))
            .when(day == self.today, |d| {
                d.font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.accent_text)
            })
            .when(other_month || gone, |d| d.text_color(c.muted))
            .when(gone, |d| says_disabled(d).opacity(0.5))
            .when(!gone, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(day, cx)))
            })
            .child(day.day().to_string())
    }
}

impl Render for DayGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let focused = self.focus.is_focused(window);
        let month = format!("{} {}", self.at.month(), self.at.year());
        let earlier = (months_on(self.at, -1)).is_some_and(|m| {
            (m.year(), u8::from(m.month())) >= (self.today.year(), u8::from(self.today.month()))
        });
        let turn = |id: &'static str, glyph: Icon, name: &'static str| {
            IconButton::new(id, glyph, name).build(&t)
        };
        let rows: Vec<_> = weeks(self.at)
            .into_iter()
            .map(|week| {
                div()
                    .flex()
                    .children(week.map(|day| self.render_day(day, focused, cx).into_any_element()))
            })
            .collect();
        div()
            .key_context(MONTH_CONTEXT)
            .on_action(cx.listener(|_, _: &PutAway, _, cx| cx.emit(GridEvent::PutAway)))
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .w(px(CELL * 7.0))
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::MEDIUM).child(month.clone()))
                    .child(
                        div()
                            .flex()
                            .child(
                                turn("month-before", Icon::Previous, "Month before")
                                    .when(!earlier, |d| says_disabled(d).opacity(0.4))
                                    .on_click(cx.listener(|this, _, _, cx| this.months(-1, cx))),
                            )
                            .child(
                                turn("month-after", Icon::Disclose, "Month after")
                                    .on_click(cx.listener(|this, _, _, cx| this.months(1, cx))),
                            ),
                    ),
            )
            .child(div().flex().children(WEEK.map(|name| {
                div()
                    .w(px(CELL))
                    .flex()
                    .justify_center()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(name)
            })))
            .child(
                div()
                    .id("day-grid")
                    .debug_selector(|| "day-grid".to_owned())
                    .role(Role::Grid)
                    .aria_label(SharedString::from(format!(
                        "{month}. Arrows go by day and week, Page Up and Page Down by month, \
                         Enter picks"
                    )))
                    .key_context(KEY_CONTEXT)
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .on_action(cx.listener(|this, _: &DayBefore, _, cx| this.days(-1, cx)))
                    .on_action(cx.listener(|this, _: &DayAfter, _, cx| this.days(1, cx)))
                    .on_action(cx.listener(|this, _: &WeekBefore, _, cx| this.days(-7, cx)))
                    .on_action(cx.listener(|this, _: &WeekAfter, _, cx| this.days(7, cx)))
                    .on_action(cx.listener(|this, _: &MonthBefore, _, cx| this.months(-1, cx)))
                    .on_action(cx.listener(|this, _: &MonthAfter, _, cx| this.months(1, cx)))
                    .on_action(cx.listener(|this, _: &WeekStart, _, cx| {
                        let back = this.at.weekday().number_days_from_monday();
                        this.days(-i64::from(back), cx)
                    }))
                    .on_action(cx.listener(|this, _: &WeekEnd, _, cx| {
                        let on = 6 - this.at.weekday().number_days_from_monday();
                        this.days(i64::from(on), cx)
                    }))
                    .on_action(cx.listener(|this, _: &PickDay, _, cx| this.pick(this.at, cx)))
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use time::macros::date;

    use super::*;

    #[test]
    fn a_month_shows_whole_weeks_from_monday() {
        let january = weeks(date!(2027 - 01 - 20));
        assert_eq!(january.len(), 5);
        assert_eq!(january[0][0], date!(2026 - 12 - 28));
        assert_eq!(january[4][6], date!(2027 - 01 - 31));
        assert_eq!(weeks(date!(2027 - 02 - 10)).len(), 4, "a February of four");
    }

    #[test]
    fn a_month_on_from_its_last_day_is_the_next_ones_last() {
        assert_eq!(
            months_on(date!(2026 - 12 - 31), 2),
            Some(date!(2027 - 02 - 28))
        );
        assert_eq!(
            months_on(date!(2027 - 01 - 15), -1),
            Some(date!(2026 - 12 - 15))
        );
    }

    #[gpui::test]
    fn days_and_months_gone_by_say_they_cant_be_picked(cx: &mut TestAppContext) {
        let today = date!(2026 - 12 - 23);
        let (_, cx) = cx.add_window_view(|_, cx| DayGrid::new(Theme::load(true), today, today, cx));
        let tree = crate::a11y_tree::tree(cx);
        for (name, disabled) in [
            ("Tuesday 22 December 2026", true),
            ("Wednesday 23 December 2026, today", false),
            ("Month before", true),
            ("Month after", false),
        ] {
            assert_eq!(tree.labelled(name).disabled, disabled, "{name}");
        }
    }

    #[gpui::test]
    fn the_keys_go_by_day_week_and_month_and_never_into_the_past(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let today = date!(2026 - 12 - 23);
        let (grid, cx) = cx.add_window_view(|window, cx| {
            let grid = DayGrid::new(Theme::load(true), today, today, cx);
            window.focus(&grid.focus, cx);
            grid
        });
        let picked = std::rc::Rc::new(std::cell::Cell::new(None));
        let heard = picked.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&grid, move |_, came: &GridEvent, _| heard.set(Some(*came)))
        });
        cx.run_until_parked();
        for (key, at) in [
            ("left", today),
            ("right", date!(2026 - 12 - 24)),
            ("down", date!(2026 - 12 - 31)),
            ("pagedown", date!(2027 - 01 - 31)),
            ("home", date!(2027 - 01 - 25)),
            ("end", date!(2027 - 01 - 31)),
            ("pageup", date!(2026 - 12 - 31)),
            ("pageup", today),
        ] {
            cx.simulate_keystrokes(key);
            assert_eq!(grid.read_with(cx, |g, _| g.at), at, "{key}");
        }
        cx.simulate_keystrokes("right enter");
        let day = date!(2026 - 12 - 24);
        assert_eq!(picked.get(), Some(GridEvent::Picked(day)));
        cx.simulate_keystrokes("escape");
        assert_eq!(picked.get(), Some(GridEvent::PutAway));
    }
}
