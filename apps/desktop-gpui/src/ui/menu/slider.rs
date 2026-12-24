//! A slider in a menu: something set in place, in percent, while the menu stays open.
//! Dragging it or pressing somewhere on it sets it; from the keys, once it's highlighted,
//! ← → move it a step, Home and End take it to its ends and Enter back to the usual,
//! which has a mark on the line. Away from the usual there's a button back to it too.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, DragMoveEvent, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px, relative,
};

use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::slides::{Slide, slides};

/// The line's height with room around it, so the knob is easy to catch.
const TRACK_HEIGHT: f32 = 18.0;
const KNOB: f32 = 12.0;
/// The row's first line, as high with the way back to the usual as without.
const WORDS_HEIGHT: f32 = 28.0;

/// What a slider goes over, in percent: from 0 to `most`, in steps, with one value that
/// is the usual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    pub most: u8,
    pub step: u8,
    pub usual: u8,
}

/// Where a key takes a slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Move {
    Less,
    More,
    Least,
    Most,
}

impl Scale {
    pub(super) fn moved(self, at: u8, to: Move) -> u8 {
        match to {
            Move::Less => at.saturating_sub(self.step),
            Move::More => at.saturating_add(self.step).min(self.most),
            Move::Least => 0,
            Move::Most => self.most,
        }
    }

    /// Where a screen reader's move takes it.
    fn asked(self, at: u8, to: Slide) -> u8 {
        match to {
            Slide::Less => self.moved(at, Move::Less),
            Slide::More => self.moved(at, Move::More),
            Slide::To(percent) => self.at(percent as f32 / f32::from(self.most)),
        }
    }

    /// The step nearest to `along` of the line, from 0 to 1.
    fn at(self, along: f32) -> u8 {
        let steps = f32::from(self.most) / f32::from(self.step);
        // In range: at most `most`.
        ((along.clamp(0.0, 1.0) * steps).round() * f32::from(self.step)) as u8
    }

    /// How far along the line `at` is, from 0 to 1.
    fn along(self, at: u8) -> f32 {
        f32::from(at.min(self.most)) / f32::from(self.most)
    }
}

/// A slider in a menu, at `at` on its scale. The owner hears `action` of where it's set,
/// as something chosen, and keeps the menu open.
pub struct MenuSlider<A> {
    label: SharedString,
    glyph: Icon,
    scale: Scale,
    at: u8,
    said: SharedString,
    action: Rc<dyn Fn(u8) -> A>,
    /// What Enter does, if not going back to the usual.
    enter: Option<A>,
}

impl<A> MenuSlider<A> {
    pub fn new(
        label: impl Into<SharedString>,
        glyph: Icon,
        scale: Scale,
        at: u8,
        action: impl Fn(u8) -> A + 'static,
    ) -> Self {
        MenuSlider {
            label: label.into(),
            glyph,
            scale,
            at,
            said: format!("{at} %").into(),
            action: Rc::new(action),
            enter: None,
        }
    }

    /// Other words for where it is than the percentage, shown and read out.
    pub fn said(mut self, said: impl Into<SharedString>) -> Self {
        self.said = said.into();
        self
    }

    /// Enter does this first, instead of going back to the usual.
    pub fn on_enter(mut self, action: A) -> Self {
        self.enter = Some(action);
        self
    }

    /// What Enter does.
    pub(super) fn entered(&self) -> A
    where
        A: Clone,
    {
        let enter = self.enter.clone();
        enter.unwrap_or_else(|| (self.action)(self.scale.usual))
    }

    /// What it becomes when moved from where it is.
    pub(super) fn mover(&self) -> Mover<A>
    where
        A: 'static,
    {
        let (scale, at, action) = (self.scale, self.at, self.action.clone());
        Rc::new(move |to| action(scale.moved(at, to)))
    }
}

/// What a slider becomes when moved.
pub(super) type Mover<A> = Rc<dyn Fn(Move) -> A>;

/// The slider with this id is being dragged.
struct Dragged(SharedString);

/// Nothing follows the pointer while it's dragged: the knob itself moves.
struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Tells the owner `V` what a slider was set to.
pub(super) type Set<V, A> = Rc<dyn Fn(&mut V, A, &mut Window, &mut Context<V>)>;

/// The slider's row; `set` tells the owner.
pub(super) fn row<V: 'static, A: 'static>(
    slider: MenuSlider<A>,
    id: SharedString,
    lit: bool,
    set: Set<V, A>,
    t: &Theme,
    cx: &mut Context<V>,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    let MenuSlider {
        label,
        glyph,
        scale,
        at,
        said,
        action,
        enter: _,
    } = slider;
    let to = {
        let (set, action) = (set.clone(), action.clone());
        Rc::new(
            move |this: &mut V, percent: u8, window: &mut Window, cx: &mut Context<V>| {
                set(this, action(percent), window, cx)
            },
        )
    };
    let asked = {
        let to = to.clone();
        move |this: &mut V, slide, window: &mut Window, cx: &mut Context<V>| {
            to(this, scale.asked(at, slide), window, cx)
        }
    };
    let back = (at != scale.usual).then(|| {
        let to = to.clone();
        let label = format!("Back to {} %", scale.usual);
        let id = format!("{id}-usual");
        IconButton::new(SharedString::from(id.clone()), Icon::PutBack, label)
            .build(t)
            .debug_selector(move || id)
            .on_click(cx.listener(move |this, _, window, cx| to(this, scale.usual, window, cx)))
    });
    let words = div()
        .h(px(WORDS_HEIGHT))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .child(
            div()
                .w(px(16.0))
                .flex_none()
                .flex()
                .justify_center()
                .child(icon(glyph, 14.0, c.muted)),
        )
        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
        .child(
            div()
                .flex_none()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(said.clone()),
        )
        .children(back);
    slides(div().id(id.clone()), asked, cx)
        .role(Role::Slider)
        .aria_label(label)
        .aria_value(said)
        .aria_numeric_value(f64::from(at))
        .aria_numeric_value_step(f64::from(scale.step))
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(f64::from(scale.most))
        .when(lit, |d| d.aria_active_descendant().bg(c.hover))
        .px(Theme::space(2))
        .pb(px(4.0))
        .rounded(px(t.radius.sm))
        .text_size(px(t.size.body))
        .child(words)
        .child(track(scale, at, id, to, t, cx))
}

/// The line with the usual marked on it, filled up to the knob.
fn track<V: 'static>(
    scale: Scale,
    at: u8,
    id: SharedString,
    to: Rc<impl Fn(&mut V, u8, &mut Window, &mut Context<V>) + 'static>,
    t: &Theme,
    cx: &mut Context<V>,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    // Where it was drawn, for a press on it: only a drag is told that.
    let drawn: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let along = |x: Pixels, line: Bounds<Pixels>| {
        f32::from(x - line.left()) / f32::from(line.size.width).max(1.0)
    };
    let pressed = {
        let (to, drawn) = (to.clone(), drawn.clone());
        cx.listener(move |this, press: &MouseDownEvent, window, cx| {
            let at = scale.at(along(press.position.x, drawn.get()));
            to(this, at, window, cx)
        })
    };
    let dragged = {
        let id = id.clone();
        cx.listener(move |this, e: &DragMoveEvent<Dragged>, window, cx| {
            if e.drag(cx).0 == id {
                let at = scale.at(along(e.event.position.x, e.bounds));
                to(this, at, window, cx)
            }
        })
    };
    let line = || {
        div()
            .absolute()
            .top(px((TRACK_HEIGHT - 4.0) / 2.0))
            .left_0()
            .h(px(4.0))
            .rounded_full()
    };
    let selector = format!("{id}-line");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .relative()
        .mx(px(KNOB / 2.0))
        .h(px(TRACK_HEIGHT))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, pressed)
        .on_drag(Dragged(id), |_, _, _, cx: &mut App| cx.new(|_| NoPreview))
        .on_drag_move(dragged)
        .child(
            canvas(move |bounds, _, _| drawn.set(bounds), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(line().w_full().bg(c.line))
        .child(line().w(relative(scale.along(at))).bg(c.accent))
        .child(
            div()
                .absolute()
                .top(px(3.0))
                .left(relative(scale.along(scale.usual)))
                .ml(px(-1.0))
                .w(px(2.0))
                .h(px(TRACK_HEIGHT - 6.0))
                .bg(c.muted),
        )
        .child(
            div()
                .absolute()
                .top(px((TRACK_HEIGHT - KNOB) / 2.0))
                .left(relative(scale.along(at)))
                .ml(px(-KNOB / 2.0))
                .size(px(KNOB))
                .rounded_full()
                .bg(c.text),
        )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    use super::super::{Menu, MenuEvent, MenuItem, MenuState};
    use super::*;
    use crate::a11y_tree;

    const VOLUME: Scale = Scale {
        most: 200,
        step: 5,
        usual: 100,
    };

    #[test]
    fn a_step_a_press_and_the_ends_stay_on_the_scale() {
        assert_eq!(VOLUME.moved(100, Move::More), 105);
        assert_eq!(VOLUME.moved(100, Move::Less), 95);
        assert_eq!(VOLUME.moved(198, Move::More), 200);
        assert_eq!(VOLUME.moved(3, Move::Less), 0);
        assert_eq!(VOLUME.moved(40, Move::Most), 200);
        assert_eq!(VOLUME.moved(40, Move::Least), 0);
        assert_eq!(VOLUME.at(0.5), 100);
        assert_eq!(VOLUME.at(0.507), 100, "easy to put back at the mark");
        assert_eq!(VOLUME.at(0.26), 50);
        assert_eq!(VOLUME.at(-1.0), 0);
        assert_eq!(VOLUME.at(7.0), 200);
        assert_eq!(VOLUME.along(50), 0.25);
        assert_eq!(VOLUME.asked(100, Slide::More), 105);
        assert_eq!(VOLUME.asked(100, Slide::Less), 95);
        assert_eq!(VOLUME.asked(100, Slide::To(62.0)), 60, "the nearest step");
        assert_eq!(VOLUME.asked(100, Slide::To(1e9)), 200);
    }

    /// A menu of an item, two sliders and an item; the first slider stays where it's put.
    struct Volumes {
        keys: MenuState,
        voice: u8,
        heard: Rc<RefCell<Vec<(&'static str, u8)>>>,
    }

    impl Render for Volumes {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            Menu::new("volumes", "Kim")
                .item(MenuItem::new(("message", 0), "Message"))
                .slider(MenuSlider::new(
                    "Volume",
                    Icon::Voice,
                    VOLUME,
                    self.voice,
                    |at| ("voice", at),
                ))
                .slider(MenuSlider::new("Share", Icon::Share, VOLUME, 100, |at| {
                    ("share", at)
                }))
                .item(MenuItem::new(("mute", 0), "Mute for me"))
                .build(
                    &self.keys,
                    |this: &mut Self| &mut this.keys,
                    |this, event, _, cx| {
                        if let MenuEvent::Chose(chosen) = event {
                            this.heard.borrow_mut().push(chosen);
                            if let ("voice", at) = chosen {
                                this.voice = at;
                            }
                            cx.notify();
                        }
                    },
                    &t,
                    cx,
                )
        }
    }

    type Heard = Rc<RefCell<Vec<(&'static str, u8)>>>;

    fn open(cx: &mut TestAppContext) -> (&mut VisualTestContext, Heard) {
        cx.update(crate::keys::bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Volumes {
            keys: MenuState::new(cx),
            voice: 100,
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    fn volume(cx: &mut VisualTestContext) -> String {
        let tree = a11y_tree::tree(cx);
        tree.labelled("Volume").value.clone().expect("a value")
    }

    #[gpui::test]
    fn the_keys_move_it_in_steps_and_to_its_ends_and_enter_puts_it_back(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled("Volume").role, "Slider");
        assert!(tree.labelled("Volume").is_moved_by_a_screen_reader());
        cx.simulate_keystrokes("down down left left");
        assert_eq!(volume(cx), "90 %", "read out as it moves");
        cx.simulate_keystrokes("end right");
        assert_eq!(volume(cx), "200 %", "no further");
        cx.simulate_keystrokes("home");
        assert_eq!(volume(cx), "0 %");
        cx.simulate_keystrokes("enter");
        assert_eq!(volume(cx), "100 %");
        let voice = heard.borrow().iter().map(|(_, at)| *at).collect::<Vec<_>>();
        assert_eq!(voice, [95, 90, 200, 200, 0, 100]);
    }

    #[gpui::test]
    fn the_keys_go_on_past_it_and_home_and_end_stay_the_menus_elsewhere(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        cx.simulate_keystrokes("left right home enter end enter");
        assert_eq!(*heard.borrow(), [("message", 0), ("mute", 0)]);
        cx.simulate_keystrokes("home down down left down enter");
        assert_eq!(heard.borrow()[2..], [("share", 95), ("mute", 0)]);
    }

    #[gpui::test]
    fn a_press_and_a_drag_set_it_and_only_it(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        let line = cx.debug_bounds("volumes-1-line").expect("drawn");
        let at = |along: f32| point(line.left() + line.size.width * along, line.center().y);
        cx.simulate_mouse_down(at(0.25), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(volume(cx), "50 %", "where it's pressed");
        for along in [0.4, 0.75, 3.0] {
            cx.simulate_mouse_move(at(along), MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        }
        assert_eq!(volume(cx), "200 %", "dragged past its end");
        cx.simulate_mouse_up(at(3.0), MouseButton::Left, Modifiers::none());
        assert!(heard.borrow().iter().all(|(which, _)| *which == "voice"));
    }

    #[gpui::test]
    fn away_from_the_usual_there_is_a_button_back(cx: &mut TestAppContext) {
        let (cx, _) = open(cx);
        assert!(!a11y_tree::tree(cx).has("Button", "Back to 100 %"));
        cx.simulate_keystrokes("down down home");
        assert!(a11y_tree::tree(cx).has("Button", "Back to 100 %"));
        let back = cx.debug_bounds("volumes-1-usual").expect("drawn").center();
        cx.simulate_click(back, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(volume(cx), "100 %");
    }
}
