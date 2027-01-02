//! Closer to the large share you watch (#1035): the wheel or a pinch zooms where the pointer
//! is, a drag moves the picture, and `+`, `-`, `0` and the buttons on it do the same as in the
//! image viewer, whose zoom this is (`image_zoom.rs`). Only for you: nothing is sent, and
//! nobody is told.

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, PinchEvent,
    Pixels, Point, Role, ScrollEvent, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, point, prelude::FluentBuilder as _, px, relative, size,
};
use yapp_client_core::call::ShareId;

use crate::icons::Icon;
use crate::image_zoom::{Frame, KEY_STEP, Zoom};
use crate::keys;
use crate::shell::Shell;
use crate::ui::button::ghost_button_if;
use crate::ui::icon_button::IconButton;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// How far two shapes, as width by height, may differ and still be the same one in another
/// size: whole pixels don't always divide evenly.
const SAME_SHAPE: f32 = 0.01;

/// How close you are to the large share, and to which part of it.
#[derive(Default)]
pub(crate) struct Closer {
    share: Option<ShareId>,
    /// Its picture's size, in pixels, once one came.
    picture: Option<(u32, u32)>,
    zoom: Zoom,
    /// Where in the window it has its place, as last drawn.
    room: Bounds<Pixels>,
    /// Where the pointer was last, while it holds the picture.
    held: Option<Point<Pixels>>,
}

/// Where a picture goes that you're closer to: in a place as many times as large as its room,
/// which starts this far from the room's left and top. All of it in parts of the room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Enlarged {
    times: f32,
    left: f32,
    top: f32,
}

impl Enlarged {
    /// That place, for a room in the window.
    pub(crate) fn of(&self, room: Bounds<Pixels>) -> Bounds<Pixels> {
        let (wide, high) = (room.size.width, room.size.height);
        let from = room.origin + point(wide * self.left, high * self.top);
        Bounds::new(from, size(wide * self.times, high * self.times))
    }
}

impl Closer {
    /// `share` is the large one now, and its picture this large. Another share, or one in
    /// another shape, shows whole again; a share without a picture for a moment stays as it was.
    fn settle(&mut self, share: Option<ShareId>, picture: Option<(u32, u32)>) {
        if self.share != share {
            self.picture = None;
            self.whole();
        }
        self.share = share;
        let Some(is) = picture.filter(|(wide, high)| *wide > 0 && *high > 0) else {
            return;
        };
        let shape = |(wide, high): (u32, u32)| wide as f32 / high as f32;
        let another = |was| (shape(was) / shape(is) - 1.0).abs() > SAME_SHAPE;
        if self.picture.replace(is).is_some_and(another) {
            self.whole();
        }
    }

    /// All of the picture shows again.
    pub(super) fn whole(&mut self) -> bool {
        self.held = None;
        std::mem::take(&mut self.zoom) != Zoom::FIT
    }

    fn frame(&self) -> Option<Frame> {
        let (wide, high) = self.picture?;
        let natural = (wide as f32, high as f32);
        let stage = (
            self.room.size.width.as_f32(),
            self.room.size.height.as_f32(),
        );
        let fits = (stage.0 / natural.0).min(stage.1 / natural.1);
        (fits > 0.0).then_some(Frame {
            fitted: (natural.0 * fits, natural.1 * fits),
            stage,
            natural,
        })
    }

    /// Whether not all of it shows.
    fn is_in(&self) -> bool {
        self.frame().is_some() && !self.zoom.is_fitted()
    }

    /// It has this place in the window from now on: the same part of it stays in the middle.
    fn moves_to(&mut self, room: Bounds<Pixels>) {
        let before = self.frame();
        self.room = room;
        if let (Some(before), Some(now)) = (before, self.frame()) {
            let (left, top, wide, high) = before.placed(self.zoom);
            let (x, y) = before.centred((left + wide / 2.0, top + high / 2.0));
            let more = now.fitted.0 / before.fitted.0 - 1.0;
            self.zoom.pan_by(x * more, y * more, &now);
        }
    }

    /// Where it's drawn, when that isn't just its room.
    pub(crate) fn enlarged(&self, share: ShareId) -> Option<Enlarged> {
        let frame = self.frame().filter(|_| self.share == Some(share))?;
        if self.zoom.is_fitted() {
            return None;
        }
        let (left, top, wide, high) = frame.placed(self.zoom);
        let times = wide / frame.fitted.0;
        let part = |from: f32, long: f32, room: f32| (from + long / 2.0) / room - times / 2.0;
        Some(Enlarged {
            times,
            left: part(left, wide, frame.stage.0),
            top: part(top, high, frame.stage.1),
        })
    }

    /// How many times as large as the whole picture it is, as "150%".
    fn percent(&self, frame: &Frame) -> String {
        let (_, _, wide, _) = frame.placed(self.zoom);
        format!("{}%", (wide / frame.fitted.0 * 100.0).round())
    }

    /// Zoom with `change`, at `at` in the window or in the middle. Whether it did anything.
    fn zoom(
        &mut self,
        at: Option<Point<Pixels>>,
        change: impl FnOnce(&mut Zoom, (f32, f32), &Frame) -> bool,
    ) -> bool {
        let Some(frame) = self.frame() else {
            return false;
        };
        let from = |at: Point<Pixels>| {
            let at = at - self.room.origin;
            frame.centred((at.x.as_f32(), at.y.as_f32()))
        };
        change(&mut self.zoom, at.map_or((0.0, 0.0), from), &frame)
    }

    /// A press at `at` takes hold of the picture, when there's more of it than shows.
    pub(crate) fn take_hold(&mut self, at: Point<Pixels>) -> bool {
        self.held = self.is_in().then_some(at);
        self.held.is_some()
    }

    /// The pointer that holds it is at `at`. Whether it moved.
    fn drag_to(&mut self, at: Point<Pixels>) -> bool {
        let (Some(from), Some(frame)) = (self.held, self.frame()) else {
            return false;
        };
        self.held = Some(at);
        let by = at - from;
        (self.zoom).pan_by(by.x.as_f32(), by.y.as_f32(), &frame)
    }

    #[cfg(test)]
    pub(crate) fn says(&self) -> Option<String> {
        Some(self.percent(&self.frame()?))
    }
}

impl Shell {
    /// Before drawing: which share you can be closer to. Your own stays whole.
    pub(crate) fn settle_closer(&mut self, cx: &mut Context<Self>) {
        let me = self.client.user_id();
        let share = self.enlarged_share.filter(|share| share.user != me);
        let picture = share.and_then(|share| self.share_videos.size(share, cx));
        self.closer.settle(share, picture);
    }

    /// Whether you can be closer to `share`: it's the large one, its picture is here, and it
    /// isn't yours.
    fn can_be_closer(&self, share: ShareId) -> bool {
        self.closer.share == Some(share) && self.closer.frame().is_some()
    }

    /// The `picture` of `share` in its room, as close as you are, with what you do to it.
    pub(super) fn render_closer(
        &self,
        room: Stateful<Div>,
        share: ShareId,
        picture: AnyElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.closer.share != Some(share) {
            return room.child(picture);
        }
        let picture = match self.closer.enlarged(share) {
            Some(to) => div()
                .debug_selector(|| "closer-picture".into())
                .absolute()
                .left(relative(to.left))
                .top(relative(to.top))
                .w(relative(to.times))
                .h(relative(to.times))
                .child(picture)
                .into_any_element(),
            None => picture,
        };
        let was = self.closer.room;
        let this = cx.entity().downgrade();
        let noted = move |room: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App| {
            if room == was {
                return;
            }
            // Afterwards: it is being drawn now.
            window.defer(cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.closer.moves_to(room);
                    cx.notify();
                });
            });
        };
        let cursor = match self.closer.held {
            Some(_) => CursorStyle::ClosedHand,
            None => CursorStyle::OpenHand,
        };
        room.child(picture)
            .child(canvas(noted, |_, _, _, _| {}).absolute().inset_0())
            .when(self.closer.is_in(), |d| d.cursor(cursor))
            .on_scroll(cx.listener(|this, turn: &ScrollEvent, _, cx| {
                let by = turn.delta.pixel_delta(px(20.0)).y.as_f32();
                let at = Some(turn.position);
                this.go_closer(at, |zoom, at, frame| zoom.wheel(by, at, frame), cx);
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(|this, pinch: &PinchEvent, _, cx| {
                let (by, at) = (1.0 + pinch.delta, Some(pinch.position));
                this.go_closer(at, |zoom, at, frame| zoom.zoom_by(by, at, frame), cx);
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, to: &MouseMoveEvent, _, cx| {
                match to.pressed_button == Some(MouseButton::Left) {
                    true if this.closer.drag_to(to.position) => cx.notify(),
                    true => {}
                    false => this.let_go_of_picture(cx),
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.let_go_of_picture(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.let_go_of_picture(cx)),
            )
    }

    fn let_go_of_picture(&mut self, cx: &mut Context<Self>) {
        if self.closer.held.take().is_some() {
            cx.notify();
        }
    }

    fn go_closer(
        &mut self,
        at: Option<Point<Pixels>>,
        change: impl FnOnce(&mut Zoom, (f32, f32), &Frame) -> bool,
        cx: &mut Context<Self>,
    ) {
        if self.closer.zoom(at, change) {
            cx.notify();
        }
    }

    fn step_closer(&mut self, by: f32, cx: &mut Context<Self>) {
        self.go_closer(None, |zoom, at, frame| zoom.zoom_by(by, at, frame), cx);
    }

    fn all_of_the_share(&mut self, cx: &mut Context<Self>) {
        if self.closer.whole() {
            cx.notify();
        }
    }

    /// `+`, `-` and `0` while a share is large, and the keys are on it or on no control at
    /// all: in a field they're what you write.
    pub(crate) fn closer_key(
        &mut self,
        press: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_it = self.focus.is_focused(window) || self.over_picture.has_keys();
        let held = press.keystroke.modifiers;
        let more = held.platform || held.control || held.alt || held.function;
        let share = self
            .enlarged_share_here()
            .filter(|tile| self.can_be_closer(tile.id));
        if !on_it || more || share.is_none() || !self.watching_large() || self.has_modal() {
            return;
        }
        match press.keystroke.key.as_str() {
            key if keys::PICTURE_LARGER.is(key) => self.step_closer(KEY_STEP, cx),
            key if keys::PICTURE_SMALLER.is(key) => self.step_closer(1.0 / KEY_STEP, cx),
            key if keys::PICTURE_FITTED.is(key) => self.all_of_the_share(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Out, how close you are, in, and all of it: for the large `share`, once it can be.
    /// What would do nothing now stays in its place, dimmed.
    pub(crate) fn closer_buttons(&self, share: ShareId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let closer = &self.closer;
        let Some(frame) = closer.frame().filter(|_| self.can_be_closer(share)) else {
            return Vec::new();
        };
        let t = self.theme;
        let button = |id: &'static str, glyph, words: &'static str, key: &keys::Key, end| {
            let button = IconButton::new(id, glyph, words).shortcut(key.shown());
            let button = match end {
                Some(why) => button.hint(why).not_yet(),
                None => button,
            };
            button.build(&t)
        };
        let whole = (!closer.zoom.can_shrink()).then_some("All of it shows");
        let largest = (!closer.zoom.can_grow(&frame)).then_some("It's at its largest");
        let percent = closer.percent(&frame);
        let says = div()
            .id("closer-percent")
            .debug_selector(|| "closer-percent".into())
            .role(Role::Status)
            .aria_label(format!("Zoomed to {percent}"))
            .min_w(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(percent);
        let out = button(
            "closer-out",
            Icon::ZoomOut,
            "Zoom out",
            &keys::PICTURE_SMALLER,
            whole,
        );
        let into = button(
            "closer-in",
            Icon::ZoomIn,
            "Zoom in",
            &keys::PICTURE_LARGER,
            largest,
        );
        // In a word: beside the buttons that make the picture smaller, an icon for it would
        // be one of theirs.
        let fitted = keys::PICTURE_FITTED.shown();
        let all = ghost_button_if(whole.is_none(), "closer-whole", "Fit", &t)
            .debug_selector(|| "closer-whole".into())
            .aria_label("Fit to window")
            .flex_none()
            .px(px(6.0))
            .py(px(2.0))
            .tip(Tooltip::with_keys("Fit to window", Some(fitted), t));
        vec![
            out.on_click(cx.listener(|this, _, _, cx| this.step_closer(1.0 / KEY_STEP, cx)))
                .into_any_element(),
            says.into_any_element(),
            into.on_click(cx.listener(|this, _, _, cx| this.step_closer(KEY_STEP, cx)))
                .into_any_element(),
            all.on_click(cx.listener(|this, _, _, cx| this.all_of_the_share(cx)))
                .into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests;
