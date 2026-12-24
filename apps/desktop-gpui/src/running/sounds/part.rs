//! Which part of a file becomes the sound: where it starts and how long it is, in steps of a
//! tenth of a second. Both are sliders, for the pointer and for the keys alone: ← → a step,
//! with Shift a second, Page Up and Page Down ten, Home and End to the ends.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AccessibleAction, AnyElement, App, AppContext as _, Bounds, Context, DragMoveEvent, EmptyView,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, canvas, div, prelude::FluentBuilder as _, px, relative,
};
use yapp_protocol::soundboard::LONGEST;

use crate::theme::Theme;
use crate::ui::focus::reachable;

/// How many bars the file is drawn as.
pub(super) const BARS: usize = 96;
const DRAWING_HEIGHT: f32 = 56.0;
const LINE_HEIGHT: f32 = 18.0;
const KNOB: f32 = 12.0;
/// Of a long file, a short part is hardly seen.
const NARROWEST: f32 = 3.0;

const STEP: Duration = Duration::from_millis(100);

/// In tenths of a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    whole: u32,
    start: u32,
    length: u32,
}

/// What a slider moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Start,
    Length,
}

impl End {
    fn id(self) -> &'static str {
        match self {
            End::Start => "sound-start",
            End::Length => "sound-length",
        }
    }

    fn label(self) -> &'static str {
        match self {
            End::Start => "Starts at",
            End::Length => "Length",
        }
    }
}

impl Part {
    /// The first of a file that plays for `whole`: all of it, if a sound may be that long.
    pub(super) fn of(whole: Duration) -> Part {
        let tenths = u32::try_from(whole.as_millis() / STEP.as_millis()).unwrap_or(u32::MAX);
        let whole = tenths.max(1);
        Part {
            whole,
            start: 0,
            length: whole.min(Self::longest()),
        }
    }

    fn longest() -> u32 {
        (LONGEST.as_millis() / STEP.as_millis()) as u32
    }

    pub(super) fn start(self) -> Duration {
        STEP * self.start
    }

    pub(super) fn length(self) -> Duration {
        STEP * self.length
    }

    /// Where `end` is, and the least and the most it can be.
    fn range(self, end: End) -> (u32, u32, u32) {
        match end {
            End::Start => (self.start, 0, self.whole - self.length),
            End::Length => (self.length, 1, Self::longest().min(self.whole - self.start)),
        }
    }

    /// The same with `end` at `at`, or as near as it can be.
    fn with(self, end: End, at: u32) -> Part {
        let (_, least, most) = self.range(end);
        let at = at.clamp(least, most);
        match end {
            End::Start => Part { start: at, ..self },
            End::Length => Part { length: at, ..self },
        }
    }

    /// The same after `key` was pressed on the slider of `end`, if it does anything there.
    pub(super) fn keyed(self, end: End, key: &Keystroke) -> Option<Part> {
        let held = key.modifiers;
        if held.control || held.alt || held.platform || held.function {
            return None;
        }
        let step = if held.shift { 10 } else { 1 };
        let (at, least, most) = self.range(end);
        let to = match key.key.as_str() {
            "left" | "down" => at.saturating_sub(step),
            "right" | "up" => at + step,
            "pagedown" => at.saturating_sub(100),
            "pageup" => at + 100,
            "home" => least,
            "end" => most,
            _ => return None,
        };
        Some(self.with(end, to))
    }

    /// The same after the pointer pressed `along` the slider of `end`, from 0 to 1.
    fn pointed(self, end: End, along: f32) -> Part {
        let line = match end {
            End::Start => self.whole,
            End::Length => Self::longest(),
        };
        self.with(end, (along.clamp(0.0, 1.0) * line as f32).round() as u32)
    }

    fn said(self, end: End) -> SharedString {
        let (at, ..) = self.range(end);
        seconds(STEP * at).into()
    }
}

/// `1.2 s`, or `1:02.3` from a minute on.
pub(super) fn seconds(time: Duration) -> String {
    let tenths = time.as_millis() / 100;
    let (minutes, tenths) = (tenths / 600, tenths % 600);
    let (whole, part) = (tenths / 10, tenths % 10);
    match minutes {
        0 => format!("{whole}.{part} s"),
        _ => format!("{minutes}:{whole:02}.{part}"),
    }
}

/// The slider with this id is dragged.
struct Dragged(End);

/// Tells the owner `V` what part it's to be.
pub(super) type Moved<V> = fn(&mut V, Part, &mut Context<V>);

/// The file drawn, with the part marked: press where it should start. And how long it is.
pub(super) fn sliders<V: 'static>(
    part: Part,
    drawn: &[f32],
    moved: Moved<V>,
    t: &Theme,
    cx: &mut Context<V>,
) -> [AnyElement; 2] {
    [End::Start, End::Length].map(|end| {
        let picture = match end {
            End::Start => drawing(part, drawn, t),
            End::Length => line(part, t),
        };
        let words = div()
            .flex()
            .justify_between()
            .child(end.label())
            .child(div().text_color(t.colors.muted).child(part.said(end)));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(words)
            .child(slider(part, end, picture, moved, t, cx))
            .into_any_element()
    })
}

fn slider<V: 'static>(
    part: Part,
    end: End,
    picture: AnyElement,
    moved: Moved<V>,
    t: &Theme,
    cx: &mut Context<V>,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    let (at, least, most) = part.range(end);
    // Where it was drawn, for a press on it: only a drag is told that.
    let place: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let along = |x: Pixels, line: Bounds<Pixels>| {
        f32::from(x - line.left()) / f32::from(line.size.width).max(1.0)
    };
    let pressed = {
        let place = place.clone();
        cx.listener(move |this, press: &MouseDownEvent, _, cx| {
            moved(
                this,
                part.pointed(end, along(press.position.x, place.get())),
                cx,
            )
        })
    };
    // A screen reader's own keys for a slider.
    let step = |to: u32| {
        let owner = cx.weak_entity();
        move |cx: &mut App| {
            let _ = owner.update(cx, |this, cx| moved(this, part.with(end, to), cx));
        }
    };
    let (more, less) = (step(at + 1), step(at.saturating_sub(1)));
    let tenths = |n: u32| f64::from(n) / 10.0;
    div()
        .id(end.id())
        .debug_selector(move || end.id().into())
        .role(Role::Slider)
        .aria_label(end.label())
        .aria_value(part.said(end))
        .aria_numeric_value(tenths(at))
        .aria_numeric_value_step(tenths(1))
        .aria_min_numeric_value(tenths(least))
        .aria_max_numeric_value(tenths(most))
        .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| more(cx))
        .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| less(cx))
        .map(reachable)
        .relative()
        .w_full()
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
        .on_key_down(cx.listener(move |this, press: &KeyDownEvent, _, cx| {
            if let Some(part) = part.keyed(end, &press.keystroke) {
                cx.stop_propagation();
                moved(this, part, cx);
            }
        }))
        .on_mouse_down(MouseButton::Left, pressed)
        .on_drag(Dragged(end), |_, _, _, cx: &mut App| cx.new(|_| EmptyView))
        .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Dragged>, _, cx| {
            if e.drag(cx).0 == end {
                let along = along(e.event.position.x, e.bounds);
                moved(this, part.pointed(end, along), cx)
            }
        }))
        .child(
            canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(picture)
}

/// The whole file, and behind it the part that's heard.
fn drawing(part: Part, drawn: &[f32], t: &Theme) -> AnyElement {
    let c = t.colors;
    let whole = part.whole as f32;
    let (from, to) = (
        part.start as f32 / whole,
        (part.start + part.length) as f32 / whole,
    );
    let bars = drawn.iter().enumerate().map(|(i, loud)| {
        let middle = (i as f32 + 0.5) / drawn.len() as f32;
        let heard = (from..to).contains(&middle);
        div()
            .flex_1()
            .h(relative(loud.max(0.04)))
            .rounded_full()
            .bg(if heard { c.accent } else { c.soft })
            .when(!heard, |d| d.opacity(0.6))
    });
    let behind = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(from))
        .w(relative(to - from))
        .min_w(px(NARROWEST))
        .rounded(px(t.radius.sm))
        .bg(c.selected);
    div()
        .relative()
        .h(px(DRAWING_HEIGHT))
        .child(behind)
        .child(
            div()
                .absolute()
                .size_full()
                .py(px(4.0))
                .flex()
                .items_center()
                .gap(px(1.0))
                .children(bars),
        )
        .into_any_element()
}

/// A line filled up to its knob, as long as the longest sound.
fn line(part: Part, t: &Theme) -> AnyElement {
    let c = t.colors;
    let along = part.length as f32 / Part::longest() as f32;
    let line = || {
        div()
            .absolute()
            .top(px((LINE_HEIGHT - 4.0) / 2.0))
            .left_0()
            .h(px(4.0))
            .rounded_full()
    };
    div()
        .relative()
        .mr(px(KNOB / 2.0))
        .h(px(LINE_HEIGHT))
        .child(line().w_full().bg(c.line))
        .child(line().w(relative(along)).bg(c.accent))
        .child(
            div()
                .absolute()
                .top(px((LINE_HEIGHT - KNOB) / 2.0))
                .left(relative(along))
                .ml(px(-KNOB / 2.0))
                .size(px(KNOB))
                .rounded_full()
                .bg(c.text),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(part: Part, end: End, keys: &[&'static str]) -> Part {
        keys.iter().fold(part, |part, key| {
            let key = Keystroke::parse(key).unwrap();
            part.keyed(end, &key).unwrap()
        })
    }

    fn millis(part: Part) -> (u128, u128) {
        (part.start().as_millis(), part.length().as_millis())
    }

    #[test]
    fn the_keys_reach_every_part_and_stay_in_the_file() {
        let whole = Part::of(Duration::from_millis(12_340));
        assert_eq!(millis(whole), (0, 5_000), "the first five seconds");
        let there = after(
            whole,
            End::Start,
            &["right", "right", "shift-right", "left"],
        );
        assert_eq!(millis(there), (1_100, 5_000));
        let last = after(there, End::Start, &["end"]);
        assert_eq!(millis(last), (7_300, 5_000));
        assert_eq!(after(last, End::Start, &["pageup"]), last);
        let short = after(last, End::Length, &["home"]);
        assert_eq!(millis(short), (7_300, 100));
        let end = after(short, End::Start, &["end"]);
        assert_eq!(millis(end), (12_200, 100), "to its last moment");
        assert_eq!(after(end, End::Length, &["right"]), end);
        assert_eq!(millis(after(end, End::Start, &["home"])), (0, 100));
        assert_eq!(
            millis(after(short, End::Length, &["pageup"])),
            (7_300, 5_000)
        );
    }

    #[test]
    fn a_short_file_is_all_of_it_and_the_pointer_stays_in_too() {
        let all = Part::of(Duration::from_millis(1_250));
        assert_eq!(millis(all), (0, 1_200));
        assert_eq!(all.pointed(End::Start, 0.9), all, "there's no more");
        let half = all.pointed(End::Length, 0.12);
        assert_eq!(millis(half), (0, 600));
        assert_eq!(millis(half.pointed(End::Start, 2.0)), (600, 600));
        assert_eq!(millis(Part::of(Duration::ZERO)), (0, 100));
    }

    #[test]
    fn other_keys_go_on() {
        let part = Part::of(Duration::from_secs(9));
        for key in ["tab", "enter", "cmd-left", "ctrl-right", "alt-up", "a"] {
            let key = Keystroke::parse(key).unwrap();
            assert_eq!(part.keyed(End::Start, &key), None, "{key:?}");
        }
    }

    #[test]
    fn times_are_read_in_tenths() {
        assert_eq!(seconds(Duration::from_millis(1_250)), "1.2 s");
        assert_eq!(seconds(Duration::from_millis(62_340)), "1:02.3");
    }
}
