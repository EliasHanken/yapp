//! A popped-out tile, as its own small window draws it: what its tile in the call shows
//! (the camera or the picture, the name, the ring while they speak, the mute mark; or
//! the share), and, while the pointer is on it or it has the keyboard, Put back and the
//! corner that sizes it. A drag moves it. Nothing the mouse does gives it the keyboard: a
//! full-screen game minimizes as soon as its window loses that, even if no other app comes
//! to the front. Only "Go to a popped-out tile" in the search and "Go to its window" in a
//! menu do. It decides nothing about where it stands or when it goes: it says what was done
//! to it ([`TileEvent`]) and the shell does the rest (`mod.rs`).

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientHandle, Corner};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use super::placing::{NARROWEST, STEP, dragged_width, fitting, parts};
use super::ports::Ports;
use super::rules::Target;
use crate::aside::words::within;
use crate::aside::{OnTile, render_whom};
use crate::avatar::{ProfileImages, avatar_in, chosen_colour};
use crate::icons::{Icon, icon};
use crate::job::Jobs;
use crate::keys;
use crate::share_video::Video;
use crate::theme::Theme;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::voice::{describe, mute_mark, ring_colour, speaking_ring};
use crate::watching::share_name;

/// How far the pointer goes with the button down before the tile comes along.
const DRAG_AFTER: f32 = 4.0;

/// How often a drag is looked at: a system that moves the window by itself doesn't say when
/// it was let go, and where YAPP moves it, this is each step.
pub(super) const LOOK_EVERY: Duration = Duration::from_millis(16);

/// The biggest a face is on a tile without a camera.
const FACE: f32 = 88.0;

/// What was done to a tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TileEvent {
    /// Back into the call view.
    PutBack,
    /// A share: stop watching it altogether.
    StopWatching,
    /// The system moved it somewhere, and it was let go.
    LetGo,
    /// YAPP moves it itself: this point of it, from its top left, comes under the pointer;
    /// `done` once it's let go.
    Carried { by: Point<Pixels>, done: bool },
    /// It was asked to be this wide; `done` once the corner is let go, or by a key.
    Sized { width: f32, done: bool },
    /// Into the next corner of its display, after the last one that of the next display.
    NextCorner,
    /// The keyboard to YAPP's own window; the tile stays out.
    GoToApp,
    /// Whether it can be seen, or the display it is on, changed: what to receive for it
    /// may have ([`Tile::asks`]).
    Sight,
    /// Its display has other pixels to a point than before, and nobody is dragging it.
    Rescaled,
}

/// What its menu offers: all that the pointer can do to it, in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    PutBack,
    StopWatching,
    Larger,
    Smaller,
    NextCorner,
    GoToApp,
}

/// What a drag going on does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// The system moves the window.
    Moves,
    /// YAPP moves it, and keeps this point of it (from its top left) under the pointer.
    Carried { by: Point<Pixels> },
    /// Its corner is held: it was this wide when the pointer took hold there.
    Sizes { from: Point<Pixels>, width: f32 },
}

pub(crate) struct Tile {
    target: Target,
    client: ClientHandle,
    rt: Jobs,
    ports: Ports,
    theme: Theme,
    images: ProfileImages,
    person: UserDto,
    /// Their seat in your call, as last known.
    seat: Option<VoiceStateDto>,
    /// Its camera or share, once a picture of it came.
    video: Option<Entity<Video>>,
    /// How loud they speak now, if they do.
    level: Option<f32>,
    /// Whom they talk aside to, while they do.
    aside: Option<OnTile>,
    focus: FocusHandle,
    menu: ContextMenu<()>,
    /// The pointer is on it.
    pointed_at: bool,
    /// The corner of the display it stands in: the one opposite sizes it.
    corner: Corner,
    width: f32,
    /// As wide as it gets there.
    widest: f32,
    /// Where the button went down on it, until that becomes a drag or a click.
    pressed: Option<Point<Pixels>>,
    /// Whether its window can be seen, and the pixels a point of its display.
    seen: bool,
    scale: f32,
    /// While it's dragged.
    drag: Option<Task<()>>,
    /// What its window is called, for the system's list of windows and a screen reader.
    titled: String,
    /// How often it was drawn, for tests of what a new picture costs.
    #[cfg(test)]
    pub(super) drawn: usize,
    _watching: [Subscription; 4],
}

impl EventEmitter<TileEvent> for Tile {}

impl Focusable for Tile {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Tile {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        target: Target,
        corner: Corner,
        (width, widest): (f32, f32),
        client: ClientHandle,
        rt: Jobs,
        ports: Ports,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let watching = [
            cx.observe_window_visibility(window, |tile, visibility, _, cx| {
                tile.seen = visibility.is_visible();
                cx.emit(TileEvent::Sight);
            }),
            // Having the keyboard shows: the ring, and the buttons.
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, Self::retheme),
            cx.observe_global_in::<crate::appearance::Chosen>(window, Self::retheme),
        ];
        let person = stand_in(&client, target);
        let mut tile = Tile {
            target,
            theme: crate::appearance::theme(window, cx),
            images: ProfileImages::default(),
            person,
            seat: None,
            video: None,
            level: None,
            aside: None,
            focus: cx.focus_handle(),
            menu: ContextMenu::new(cx),
            pointed_at: false,
            corner,
            width,
            widest,
            pressed: None,
            seen: window.visibility().is_visible(),
            scale: window.scale_factor(),
            drag: None,
            titled: String::new(),
            #[cfg(test)]
            drawn: 0,
            client,
            rt,
            ports,
            _watching: watching,
        };
        tile.refresh(None, None, None, cx);
        tile
    }

    fn retheme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = crate::appearance::theme(window, cx);
        cx.notify();
    }

    /// Something about your call changed: read who this is and how they are again, and
    /// draw `video` (none: their picture, or that the share is on its way). `level`: how
    /// loud they speak now, if they do; `aside`: whom to, if that's aside.
    pub(crate) fn refresh(
        &mut self,
        video: Option<Entity<Video>>,
        level: Option<f32>,
        aside: Option<OnTile>,
        cx: &mut Context<Self>,
    ) {
        let user = self.target.user();
        self.person = stand_in(&self.client, self.target);
        let seats = (self.client.voice_here()).map(|room| self.client.voice_in(room));
        // While the server is away nobody is listed: how they were stays.
        if let Some(seat) = seats.and_then(|seats| seats.into_iter().find(|s| s.user_id == user)) {
            self.seat = Some(seat);
        }
        self.video = video;
        self.level = level;
        self.aside = aside;
        cx.notify();
    }

    /// Who speaks changed, many times a second: drawn again only if it shows here.
    pub(crate) fn speaking_changed(&mut self, level: Option<f32>, cx: &mut Context<Self>) {
        // Over a camera the ring is on or off; around a face it follows the voice.
        let shows = match self.video {
            Some(_) => level.is_some() != self.level.is_some(),
            None => level != self.level,
        };
        self.level = level;
        if shows {
            cx.notify();
        }
    }

    /// Whether a picture of its camera or share is drawn.
    pub(crate) fn has_video(&self) -> bool {
        self.video.is_some()
    }

    /// Where the shell put it: the corner it stands in, how wide it is, and how wide it
    /// gets there.
    pub(crate) fn placed(
        &mut self,
        corner: Corner,
        (width, widest): (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if (self.corner, self.width, self.widest) != (corner, width, widest) {
            (self.corner, self.width, self.widest) = (corner, width, widest);
            cx.notify();
        }
    }

    /// The pixels a point of its display, while its window can be seen; none while it is
    /// covered, on a display that sleeps, or not shown yet. Nothing is received for a tile
    /// nobody can see.
    pub(crate) fn seen_at(&self) -> Option<f32> {
        (self.seen).then_some(self.scale)
    }

    /// What a screen reader says for it.
    pub(crate) fn said(&self) -> String {
        let name = &self.person.display_name;
        let what = match (self.target, &self.seat) {
            (Target::Share(share), seat) => {
                let on = seat.as_ref().and_then(|s| s.share(share.slot));
                share_name(name, on.and_then(|on| on.kind), share.slot)
            }
            (Target::Person(_), Some(seat)) if self.level.is_some() => {
                format!("{}, speaking", describe(name, seat))
            }
            (Target::Person(_), Some(seat)) => describe(name, seat),
            (Target::Person(_), None) => name.clone(),
        };
        let what = match &self.aside {
            Some(aside) => format!("{what}, {}", within(aside.all.clone())),
            None => what,
        };
        format!("{what}. Popped out of your call. Escape puts it back.")
    }

    /// You went to it by its name, not with the mouse: it takes the keyboard, without
    /// bringing YAPP to the front.
    pub(super) fn take_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        (self.ports.give_keyboard)(window);
        cx.notify();
    }

    fn key(&mut self, press: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match press.keystroke.key.as_str() {
            key if keys::TILE_BACK.is(key) => cx.emit(TileEvent::PutBack),
            key if keys::TILE_LARGER.is(key) => self.step(1.0, cx),
            key if keys::TILE_SMALLER.is(key) => self.step(-1.0, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `steps` wider. A share has further to go, and goes twice as fast.
    fn step(&mut self, steps: f32, cx: &mut Context<Self>) {
        let step = match self.target {
            Target::Person(_) => STEP,
            Target::Share(_) => 2.0 * STEP,
        };
        let width = fitting(self.width + steps * step, self.widest);
        if width != self.width {
            cx.emit(TileEvent::Sized { width, done: true });
        }
    }

    fn pointer_moved(
        &mut self,
        moved: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pointed_at {
            self.pointed_at = true;
            cx.notify();
        }
        let Some(from) = self.pressed else {
            return;
        };
        if !moved.dragging() {
            self.pressed = None;
            return;
        }
        let by = moved.position - from;
        if f32::from(by.x).abs().max(f32::from(by.y).abs()) < DRAG_AFTER {
            return;
        }
        self.pressed = None;
        let drag = match self.ports.drag {
            Some(drag) => {
                drag(window);
                Drag::Moves
            }
            None => Drag::Carried { by: from },
        };
        self.follow(drag, cx);
    }

    /// The pointer left the window. GPUI keeps its last place inside, so this comes from the
    /// system. Whether it was on it until now.
    fn pointer_left(&mut self) -> bool {
        let was_on_it = std::mem::take(&mut self.pointed_at);
        if was_on_it {
            // A menu nobody points at any more would stay over the picture.
            self.menu.dismiss();
        }
        was_on_it
    }

    /// Where no event says that the pointer left, each draw looks. Nor does a move always say
    /// that it came: GPUI on Windows keeps one to itself that ends where the last one did, and
    /// one over the open menu is the menu's.
    fn look_for_pointer(&mut self, window: &Window) {
        match self.ports.pointed_at.map(|on_it| on_it(window)) {
            Some(true) => self.pointed_at = true,
            // Not during a drag: a quick hand is ahead of the window.
            Some(false) if self.drag.is_none() => {
                self.pointer_left();
            }
            _ => {}
        }
    }

    /// Nothing but its picture and name shows, as when nobody points at it.
    #[cfg(all(windows, test))]
    pub(super) fn is_bare(&self) -> bool {
        !self.pointed_at && self.menu.target().is_none()
    }

    /// The sizing corner was pressed.
    fn take_hold(&mut self, cx: &mut Context<Self>) {
        if let Some(from) = (self.ports.pointer)() {
            let width = self.width;
            self.follow(Drag::Sizes { from, width }, cx);
        }
    }

    /// Look at the drag until the button is let go.
    fn follow(&mut self, drag: Drag, cx: &mut Context<Self>) {
        let (is_held, where_pointer) = (self.ports.held, self.ports.pointer);
        self.drag = Some(cx.spawn(async move |tile, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let (held, pointer) = (is_held(), where_pointer());
                let goes_on = tile.update(cx, |tile, cx| tile.dragged(drag, held, pointer, cx));
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// The drag was looked at: the button is `held` or not, the pointer is at `pointer`.
    /// Whether it goes on.
    fn dragged(
        &mut self,
        drag: Drag,
        held: bool,
        pointer: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) -> bool {
        match drag {
            Drag::Moves if held => {}
            Drag::Moves => cx.emit(TileEvent::LetGo),
            Drag::Carried { by } => cx.emit(TileEvent::Carried { by, done: !held }),
            Drag::Sizes { from, width } => {
                let asked = pointer.map(|to| dragged_width(self.corner, width, from, to));
                let width = asked.map_or(self.width, |asked| fitting(asked, self.widest));
                if !held || width != self.width {
                    cx.emit(TileEvent::Sized { width, done: !held });
                }
            }
        }
        if !held {
            self.drag = None;
            cx.notify();
        }
        held
    }

    /// The menu's rows, with their keys while the tile `has_keys`: else they go to another app.
    fn rows(&self, has_keys: bool) -> Menu<Row> {
        let keyed = |item: MenuItem<Row>, keys: &'static str| match has_keys {
            true => item.shortcut(keys),
            false => item,
        };
        let put_back = MenuItem::new(Row::PutBack, "Put back").icon(Icon::PutBack);
        let menu = Menu::new("pop-out-menu", self.person.display_name.clone())
            .item(keyed(put_back, keys::TILE_BACK.shown()));
        let menu = match self.target {
            Target::Person(_) => menu,
            Target::Share(_) => menu
                .item(MenuItem::new(Row::StopWatching, "Stop watching").icon(Icon::StopWatching)),
        };
        // Only what does something: at its limits it has no Larger, or no Smaller.
        let larger = MenuItem::new(Row::Larger, "Larger").icon(Icon::Enlarge);
        let larger = keyed(larger, keys::TILE_LARGER.shown());
        let smaller = MenuItem::new(Row::Smaller, "Smaller").icon(Icon::Shrink);
        let smaller = keyed(smaller, keys::TILE_SMALLER.shown());
        let mut menu = menu.separator();
        if self.width < self.widest {
            menu = menu.item(larger);
        }
        if self.width > NARROWEST {
            menu = menu.item(smaller);
        }
        menu.item(MenuItem::new(Row::NextCorner, "Next corner"))
            .separator()
            .item(MenuItem::new(Row::GoToApp, "Go to YAPP"))
    }

    fn menu_chose(&mut self, event: MenuEvent<Row>, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        self.menu.close(window, cx);
        match event {
            MenuEvent::Chose(Row::PutBack) => cx.emit(TileEvent::PutBack),
            MenuEvent::Chose(Row::StopWatching) => cx.emit(TileEvent::StopWatching),
            MenuEvent::Chose(Row::Larger) => self.step(1.0, cx),
            MenuEvent::Chose(Row::Smaller) => self.step(-1.0, cx),
            MenuEvent::Chose(Row::NextCorner) => cx.emit(TileEvent::NextCorner),
            MenuEvent::Chose(Row::GoToApp) => cx.emit(TileEvent::GoToApp),
            _ => {}
        }
    }

    /// Their camera or share; else their picture, ringed while they speak; else that the
    /// share is on its way.
    fn render_picture(&mut self, height: f32, cx: &mut Context<Self>) -> AnyElement {
        if let Some(video) = &self.video {
            return video.clone().into_any_element();
        }
        let t = self.theme;
        let middle = div().size_full().flex().items_center().justify_center();
        let drawn = match self.target {
            Target::Person(user) => {
                let face = (height * 0.5).min(FACE);
                let picture = self.person.avatar.and_then(|id| {
                    (self.images).picture(id, face, &self.client, &self.rt, cx, |tile| {
                        &mut tile.images
                    })
                });
                let colour = chosen_colour(&self.client, user);
                let ring = ring_colour(crate::avatar::Paint::chosen(colour), &t);
                let picture = avatar_in(&self.person, picture, face, colour);
                middle.child(speaking_ring(picture, face, self.level, ring))
            }
            Target::Share(_) => middle
                .p(Theme::space(3))
                .text_center()
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child("Connecting…"),
        };
        drawn.into_any_element()
    }

    /// Put back, and for a share Stop watching: at the top, away from the sizing corner.
    /// The way back by key shows while the tile `has_keys`.
    fn render_buttons(&self, on_left: bool, has_keys: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let put_back =
            IconButton::new("pop-out-put-back", Icon::PutBack, "Put back").words("Put back");
        let put_back = match has_keys {
            true => put_back.shortcut(keys::TILE_BACK.shown()),
            false => put_back,
        };
        let put_back = put_back.build(&t).on_click(cx.listener(|_, _, _, cx| {
            cx.stop_propagation();
            cx.emit(TileEvent::PutBack)
        }));
        let stop = matches!(self.target, Target::Share(_)).then(|| {
            icon_button(
                "pop-out-stop-watching",
                Icon::StopWatching,
                "Stop watching",
                &t,
            )
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(TileEvent::StopWatching)
            }))
        });
        div()
            .absolute()
            .top(Theme::space(1))
            .map(|d| match on_left {
                true => d.left(Theme::space(1)),
                false => d.right(Theme::space(1)),
            })
            .flex()
            .gap(px(2.0))
            .rounded(px(t.radius.sm))
            .bg(t.colors.bg.opacity(0.85))
            // A press here is on a button, not the start of a drag.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(put_back)
            .children(stop)
            .into_any_element()
    }

    /// The corner toward the middle of the display: dragging it sizes the tile.
    fn render_sizing_corner(&self, left: bool, top: bool, cx: &mut Context<Self>) -> AnyElement {
        let ink = self.theme.colors.text.opacity(0.8);
        let mark = div()
            .size(px(10.0))
            .border_color(ink)
            .map(|d| if left { d.border_l_2() } else { d.border_r_2() })
            .map(|d| if top { d.border_t_2() } else { d.border_b_2() });
        div()
            .id("pop-out-size")
            .role(Role::Group)
            .aria_label("Drag to make it bigger or smaller. With the keyboard: plus and minus.")
            .absolute()
            .map(|d| if left { d.left_0() } else { d.right_0() })
            .map(|d| if top { d.top_0() } else { d.bottom_0() })
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(match left == top {
                true => CursorStyle::ResizeUpLeftDownRight,
                false => CursorStyle::ResizeUpRightDownLeft,
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|tile, _, _, cx| {
                    cx.stop_propagation();
                    tile.take_hold(cx)
                }),
            )
            .child(mark)
            .into_any_element()
    }

    /// Their name with the mute mark and whom they talk aside to, or whose share it is: at the bottom, away from the
    /// sizing corner.
    fn render_name(&self, on_right: bool, width: f32) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (mark, name) = match self.target {
            Target::Person(_) => (
                self.seat.as_ref().and_then(mute_mark),
                self.person.display_name.clone(),
            ),
            Target::Share(share) => {
                let on = (self.seat.as_ref()).and_then(|seat| seat.share(share.slot));
                let kind = on.and_then(|on| on.kind);
                (
                    None,
                    share_name(&self.person.display_name, kind, share.slot),
                )
            }
        };
        div()
            .absolute()
            .bottom(Theme::space(1))
            .map(|d| match on_right {
                true => d.right(Theme::space(1)),
                false => d.left(Theme::space(1)),
            })
            .max_w(px(width - 8.0))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .px(Theme::space(2))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .bg(c.bg.opacity(0.85))
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c.text)
            .children(mark.map(|mark| icon(mark, 12.0, c.muted)))
            .child(div().min_w_0().truncate().child(name))
            .children((self.aside.as_ref()).map(|aside| {
                render_whom(Some(aside.whom.clone()), 12.0, width * 0.4, &t).flex_none()
            }))
            .into_any_element()
    }
}

/// Who a tile is of, or a stand-in until their profile arrives.
fn stand_in(client: &ClientHandle, target: Target) -> UserDto {
    let user = target.user();
    client.known_user(user).unwrap_or(UserDto {
        id: user,
        username: String::new(),
        display_name: crate::calls::person_name(None),
        avatar: None,
        bot: false,
    })
}

impl Render for Tile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.look_for_pointer(window);
        self.menu.settle(window, cx);
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        // Dragged to a display with other pixels: what is received follows.
        let scale = window.scale_factor();
        if scale != self.scale {
            self.scale = scale;
            cx.emit(TileEvent::Sight);
            if self.drag.is_none() {
                cx.emit(TileEvent::Rescaled);
            }
        }
        self.images.set_scale(scale);
        let title = format!("{}, popped out of your call", self.person.display_name);
        if title != self.titled {
            window.set_window_title(&title);
            self.titled = title;
        }
        let t = self.theme;
        let c = t.colors;
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let has_keys = window.is_window_active();
        let edge = match (has_keys, self.level.is_some(), self.target) {
            (true, ..) => c.focus_ring,
            (false, true, Target::Person(user)) => ring_colour(
                crate::avatar::Paint::chosen(chosen_colour(&self.client, user)),
                &t,
            ),
            _ => c.line,
        };
        let parts = parts(self.corner);
        let (grip_left, grip_top) = parts.sizing;
        let handled = self.pointed_at || has_keys || self.menu.target().is_some();
        let buttons = handled.then(|| self.render_buttons(parts.buttons_left, has_keys, cx));
        let grip = handled.then(|| self.render_sizing_corner(grip_left, grip_top, cx));
        let name = self.render_name(parts.name_right, width);
        let picture = self.render_picture(height, cx);
        let menu = self.menu.render(
            self.rows(has_keys),
            |tile: &mut Self| &mut tile.menu,
            Self::menu_chose,
            &t,
            cx,
        );
        let tile = cx.weak_entity();
        let hears_leaving = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                    let _ = tile.update(cx, |tile, cx| {
                        if tile.pointer_left() {
                            cx.notify()
                        }
                    });
                });
            },
        )
        .absolute()
        .size_0();
        keys::tells(div())
            .id("pop-out")
            .debug_selector(|| "pop-out".into())
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(SharedString::from(self.said()))
            .on_action(cx.listener(|tile, _: &ShowMenu, window, cx| {
                tile.menu.keyed((), window, cx);
                cx.notify()
            }))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|tile, press: &MouseDownEvent, _, _| {
                    tile.pressed = Some(press.position)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|tile, press, window, cx| {
                    // The pointer may be off it again before the next draw.
                    tile.look_for_pointer(window);
                    tile.menu.right_clicked((), press, window, cx);
                    cx.notify()
                }),
            )
            .on_mouse_move(cx.listener(Self::pointer_moved))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(c.rail)
            .border_2()
            .border_color(edge)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .font(crate::ui_font::ui_font())
            .child(crate::ui::grows::leaving())
            .child(picture)
            .child(name)
            .children(buttons)
            .children(grip)
            .children(menu)
            .child(hears_leaving)
    }
}
