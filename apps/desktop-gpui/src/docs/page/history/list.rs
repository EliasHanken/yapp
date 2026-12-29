//! The versions by day, one line each. Only those in sight are drawn, with empty space for the rest.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Point, Role, Styled as _, Window, container_query, div, point,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;

use super::super::DocsPage;
use super::super::view::KEYS;
use super::row::BEFORE_NAME;
use super::view::{Room, read_out};
use super::when::When;
use super::{History, Which};
use crate::theme::Theme;
use crate::ui::list::{Heights, ROW};
use crate::ui::scrollbar::Scrolls as _;

const LIST: f32 = 324.0;
const SMALL_LIST: f32 = 280.0;
/// The line over the list that names its columns, and one with a day.
const COLUMNS: f32 = 30.0;
const DAY: f32 = 36.0;
const UNDER_ALL: f32 = 8.0;

const ONLY_ONE: &str =
    "Each time someone changes the page, it is kept here. You can always go back.";

/// What the list has in it, from the top down.
enum Line {
    Day(String),
    Version {
        /// Which row it is for the keys.
        ix: usize,
        which: Which,
        when: When,
        /// The next is of the same day.
        goes_on: bool,
    },
}

fn heights(lines: &[Line]) -> Heights {
    Heights::new(lines.iter().map(|line| match line {
        Line::Day(_) => DAY,
        Line::Version { .. } => ROW,
    }))
}

impl DocsPage {
    fn lines_of(&self, history: &History, now: OffsetDateTime) -> Vec<Line> {
        let rows: Vec<Which> = history.rows().collect();
        let day_of = |which: &Which| match history.summary(*which) {
            Some(version) if *which != Which::BeingWritten => self.when(version, now),
            _ => When::new(now, now, &self.tz),
        };
        let whens: Vec<When> = rows.iter().map(day_of).collect();
        let mut lines = Vec::with_capacity(rows.len() * 2);
        for (ix, (which, when)) in rows.iter().zip(&whens).enumerate() {
            let is_same_day = |other: Option<&When>| other.is_some_and(|o| o.date() == when.date());
            if !is_same_day(ix.checked_sub(1).map(|before| &whens[before])) {
                lines.push(Line::Day(when.day()));
            }
            lines.push(Line::Version {
                ix,
                which: *which,
                when: when.clone(),
                goes_on: is_same_day(whens.get(ix + 1)),
            });
        }
        lines
    }

    /// The versions, under the names of the columns.
    pub(super) fn render_versions(
        &self,
        history: &History,
        room: Room,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let columns = (room != Room::Narrow).then(|| {
            div()
                .flex_none()
                .mx(Theme::space(2))
                .px(Theme::space(2))
                .h(px(COLUMNS))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(div().flex_1().pl(px(BEFORE_NAME)).child("Who"))
                .child("When")
        });
        let title = history.versions().first().map(|v| v.title.as_str());
        let label = format!("Versions of {}. {KEYS}", title.unwrap_or("the page"));
        let rows = container_query(cx.processor(
            move |this, size: gpui::Size<Pixels>, window, cx| {
                this.render_version_rows(room, f32::from(size.height), window, cx)
            },
        ));
        let rows = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows.absolute().inset_0());
        div()
            .map(|d| match room {
                Room::Narrow => d.flex_1().min_w_0(),
                Room::Small => d.flex_none().w(px(SMALL_LIST)),
                Room::Full => d.flex_none().w(px(LIST)),
            })
            .when(room != Room::Narrow, |d| {
                d.border_r_1().border_color(c.line)
            })
            .min_h_0()
            .flex()
            .flex_col()
            .children(columns)
            .child(self.walked(Role::List, label, rows.into_any_element(), window, cx))
            .into_any_element()
    }

    /// The rows in sight of a list that's `high`.
    fn render_version_rows(
        &mut self,
        room: Room,
        high: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let by_keys = self.rows.is_focused(window) && window.last_input_was_keyboard();
        self.bring_version(high, by_keys);
        let Some(history) = self.history() else {
            return div().into_any_element();
        };
        let lines = self.lines_of(history, OffsetDateTime::now_utc());
        let heights = heights(&lines);
        let down = -f32::from(history.list_scroll.offset().y);
        let seen = heights.in_sight(down, high);
        let drawn = lines[seen.clone()].iter().map(|line| match line {
            Line::Day(day) => div()
                .flex_none()
                .h(px(DAY))
                .px(Theme::space(2))
                .pt(px(6.0))
                .flex()
                .items_center()
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.soft)
                .child(day.clone())
                .into_any_element(),
            Line::Version {
                ix,
                which,
                when,
                goes_on,
            } => self.render_row(history, (*ix, *which, when), *goes_on, room, window, cx),
        });
        let drawn: Vec<AnyElement> = drawn.collect();
        let space = |rows: std::ops::Range<usize>| div().flex_none().h(px(heights.of(rows)));
        let is_only = history.versions().len() == 1 && !history.is_being_written();
        let only = is_only.then(|| {
            div()
                .pt(px(10.0))
                .pr(Theme::space(2))
                .pl(px(8.0 + BEFORE_NAME))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(read_out("doc-only-version", ONLY_ONE.into()))
        });
        div()
            .id("docs-versions-scroll")
            .size_full()
            .flex()
            .flex_col()
            .px(Theme::space(2))
            .child(space(0..seen.start))
            .children(drawn)
            .child(space(seen.end..lines.len()))
            .children(only)
            .child(div().flex_none().h(px(UNDER_ALL)))
            .scrolls_with(&history.list_scroll, &t)
            .into_any_element()
    }

    /// Scroll to the version the keys went to. It stays in sight as the list gets lower or another
    /// comes over it, unless somebody scrolls away from it: `by_keys` says it's the keys they use.
    fn bring_version(&mut self, high: f32, by_keys: bool) {
        let Some(history) = self.history() else {
            return;
        };
        let Some(now) = history.chosen().map(|which| (which, history.at, high)) else {
            return;
        };
        let went = history.shown_at.is_none_or(|(which, ..)| which != now.0);
        if went || by_keys && history.shown_at != Some(now) {
            self.scroll_to_chosen(high);
        }
        if let Some(history) = self.history_mut() {
            history.shown_at = Some(now);
        }
    }

    /// Have the version the keys are on in sight in a list that's `high`. How far down its end is.
    fn scroll_to_chosen(&self, high: f32) -> Option<f32> {
        let history = self.history()?;
        let lines = self.lines_of(history, OffsetDateTime::now_utc());
        let is_it = |line: &Line| matches!(line, Line::Version { ix, .. } if *ix == history.at);
        let row = lines.iter().position(is_it)?;
        // The first of a day is shown with the day over it.
        let from = match row.checked_sub(1) {
            Some(over) if matches!(lines[over], Line::Day(_)) => over,
            _ => row,
        };
        let heights = heights(&lines);
        let scroll = &history.list_scroll;
        let down = -f32::from(scroll.offset().y);
        if let Some(to) = heights.to_show(from..row + 1, down, high) {
            // By whole pixels: a row at the end of a list with half a one would hang over it.
            scroll.set_offset(point(px(0.0), px(-to.ceil())));
        }
        Some(heights.of(0..row + 1))
    }

    /// The version the keys are on is brought into sight, for its menu: where it ends, at the left.
    pub(super) fn chosen_in_sight(&self) -> Option<Point<Pixels>> {
        let list = self.history()?.list_scroll.bounds();
        let end = self.scroll_to_chosen(f32::from(list.size.height))?;
        let offset = self.history()?.list_scroll.offset();
        let left = list.left() + Theme::space(2);
        Some(point(left, list.top() + offset.y + px(end)))
    }
}
