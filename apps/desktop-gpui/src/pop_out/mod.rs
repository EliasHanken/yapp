//! A friend over your game: a tile of your call popped out into a small window of its
//! own, which floats over other apps and never takes the keyboard from them.
//!
//! - `rules.rs`: what may be popped out and when a tile goes away by itself, as plain
//!   decisions.
//! - `placing.rs`: where tiles stand on a display and how big they are, as plain sums.
//! - `tile.rs`: what a tile's window draws, and what can be done to it.
//! - `place_menu.rs`: the menu on the place where a share was.
//! - `ports.rs`: what is needed from the system; `mac.rs` has the Mac's, and `windows.rs`
//!   Windows'.
//! - here: the tiles that are out, kept by the shell. It opens and closes their windows,
//!   hands them the pictures your call already receives, and says what size each camera
//!   is drawn at.
//!
//! What it costs: nothing is received twice. A camera popped out is received once, at
//! the size of its small window (`yapp_client_core::call::CamerasApart`), also while
//! the main window is minimised or behind a game and draws nothing; its tile in the call
//! view says "Popped out" and draws no picture. A share has one size and is received as
//! it was. A window that can't be seen asks for nothing.

#[cfg(target_os = "macos")]
pub(crate) mod mac;
pub(crate) mod place_menu;
pub(crate) mod placing;
pub(crate) mod ports;
pub(crate) mod rules;
#[cfg(test)]
mod shell_tests;
mod tile;
#[cfg(windows)]
pub(crate) mod windows;

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, FontWeight,
    InteractiveElement as _, MouseButton, ParentElement as _, Pixels, Point, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, WindowBounds,
    WindowKind, WindowOptions, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::CamerasApart;
use yapp_client_core::{ClientEvent, Corner, PopOutPrefs};
use yapp_domain::UserId;

use self::placing::{fitting, shape, tile_size, widest};
use self::ports::{Display, Floating, Place, Ports};
pub(crate) use self::rules::Target;
use self::rules::{CallNow, Gone, Refused};
use self::tile::{Tile, TileEvent};
use crate::icons::{Icon, icon};
use crate::person_menu::PersonAction;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::stage::{Detail, LABEL_ROOM, StaysIn, TileId, TileSize};
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::focus::{keeps_focus, reachable};
use crate::ui::menu::ContextMenu;

/// How long a tile's size rests before its camera is asked for at that size: a corner
/// being dragged doesn't ask the media server for another layer at every step.
const RESTS_AFTER: Duration = Duration::from_millis(300);

/// A tile that is out.
struct Out {
    target: Target,
    /// The display it stands on, by the system's name for it, and the corner there.
    display: String,
    corner: Corner,
    /// How wide it is, in points.
    width: f32,
    /// How wide it was when its size last rested: what its camera is asked for at.
    rested: f32,
    /// Its window, once that opened.
    opened: Option<Opened>,
}

struct Opened {
    window: AnyWindowHandle,
    tile: Entity<Tile>,
    floating: Floating,
    /// Where it was last put; none once it was dragged off there.
    at: Option<Bounds<Pixels>>,
    _heard: Subscription,
}

/// The tiles that are out of the call view, in the order they were popped out.
pub(crate) struct PopOuts {
    /// None where a window can't float as a tile must: nothing is offered there.
    ports: Option<Ports>,
    out: Vec<Out>,
    /// Running while a tile's size hasn't rested yet.
    resting: Option<Task<()>>,
    /// Where the next tile opens, once read or changed in this run: what is kept on
    /// disk is written behind, and a read straight after could miss it.
    prefs: Option<PopOutPrefs>,
    /// The last one given the keyboard from the search: the next time it's the one after.
    went_to: Option<Target>,
    /// The menu of a popped-out share's place in the call view.
    place_menu: ContextMenu<Target>,
    _released: Subscription,
    /// A display came, went or changed.
    _displays: Subscription,
}

impl PopOuts {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        // Signed out, or the app's window gone for good: no tile outlives the shell.
        let released = cx.on_release(|shell: &mut Shell, cx| {
            for out in std::mem::take(&mut shell.pop_outs.out) {
                out.close(cx);
            }
            shell.client.show_cameras_apart(CamerasApart::new());
        });
        let shell = cx.weak_entity();
        let displays = cx.observe_displays(move |_, cx| {
            let _ = shell.update(cx, |shell, cx| shell.pop_outs_put_again(cx));
        });
        PopOuts {
            ports: ports::ports(cx),
            out: Vec::new(),
            resting: None,
            prefs: None,
            went_to: None,
            place_menu: ContextMenu::new(cx),
            _released: released,
            _displays: displays,
        }
    }

    fn targets(&self) -> Vec<Target> {
        self.out.iter().map(|out| out.target).collect()
    }

    pub(crate) fn has(&self, target: Target) -> bool {
        self.out.iter().any(|out| out.target == target)
    }

    fn find(&mut self, target: Target) -> Option<&mut Out> {
        self.out.iter_mut().find(|out| out.target == target)
    }
}

impl Out {
    fn tile(&self) -> Option<&Entity<Tile>> {
        self.opened.as_ref().map(|opened| &opened.tile)
    }

    fn close(self, cx: &mut App) {
        if let Some(opened) = self.opened {
            let _ = opened
                .window
                .update(cx, |_, window, _| window.remove_window());
        }
    }
}

/// A window for a tile of `width`: without a title bar, not shown and not placed yet
/// (its [`Floating`] does both), and never the one with the keyboard by opening.
fn window_options(width: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Point::default(),
            shape(width),
        ))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        // Dragged by the tile itself, anywhere on it.
        is_movable: true,
        app_owns_titlebar_drag: true,
        is_resizable: false,
        is_minimizable: false,
        ..WindowOptions::default()
    }
}

/// What to say when `target` can't be popped out, where there is something to say.
fn refusal(why: Refused) -> Option<&'static str> {
    match why {
        Refused::Full => Some("Four are popped out already. Put one back first."),
        Refused::Unknown => Some("Not while YAPP has no connection."),
        Refused::Gone(Gone::InYourShare) => {
            Some("Not while you share your screen: everyone watching would see it.")
        }
        Refused::Gone(Gone::CallOver) => Some("You're not in a call."),
        Refused::Yours | Refused::Out | Refused::Gone(_) => None,
    }
}

/// Why nothing pops out on this `os`, where a window can't float.
fn what_it_needs(os: &str) -> &'static str {
    match os {
        "windows" => "Popping out needs a newer Windows: Windows 10 version 2004, or Windows 11.",
        _ => "Popping out works on a Mac and on Windows for now.",
    }
}

/// Why your own share doesn't.
const YOURS_STAYS: &str = "Only what others share can be popped out.";

/// How wide a tile of `target` opens, before the limits: as the last of its kind was left.
fn opens_at(target: Target, prefs: &PopOutPrefs) -> f32 {
    match target {
        Target::Person(_) => prefs.width as f32,
        Target::Share(_) => prefs.share_width as f32,
    }
}

impl Shell {
    /// Whether tiles can be popped out on this system at all.
    pub(crate) fn pop_out_offered(&self) -> bool {
        self.pop_outs.ports.is_some()
    }

    pub(crate) fn popped_out(&self, target: Target) -> bool {
        self.pop_outs.has(target)
    }

    pub(crate) fn any_popped_out(&self) -> bool {
        !self.pop_outs.out.is_empty()
    }

    /// Whether `target` could be popped out now: what offers it goes by this. A share you
    /// don't watch yet could: popping it out opens it.
    pub(crate) fn can_pop_out(&self, target: Target) -> bool {
        self.pop_out_offered() && self.may_pop_out(target).is_ok()
    }

    fn may_pop_out(&self, target: Target) -> Result<(), Refused> {
        let mut now = self.call_as_tiles_see_it();
        if let Target::Share(share) = target {
            now.watched.insert(share);
        }
        rules::may_pop_out(target, &self.pop_outs.targets(), &now)
    }

    /// Why `target` can't be popped out, where that's worth saying.
    pub(crate) fn stays_in(&self, target: Target) -> Option<StaysIn> {
        if !self.pop_out_offered() {
            return Some(StaysIn::always(what_it_needs(std::env::consts::OS)));
        }
        match self.may_pop_out(target).err()? {
            Refused::Yours => Some(StaysIn::always(YOURS_STAYS)),
            Refused::Gone(Gone::CallOver) => None,
            why => refusal(why).map(StaysIn::for_now),
        }
    }

    /// What "Pop out a tile" would pop out: what fills the main area, else the next in
    /// the stage's order that isn't out yet.
    pub(crate) fn next_to_pop_out(&self) -> Option<Target> {
        if !self.pop_out_offered() {
            return None;
        }
        let now = self.call_as_tiles_see_it();
        let could = rules::could_pop_out(&self.pop_outs.targets(), &now);
        let enlarged = (self.enlarged_share.map(Target::Share).into_iter())
            .chain(self.enlarged_camera.map(Target::Person));
        enlarged
            .filter(|target| could.contains(target))
            .chain(could.iter().copied())
            .next()
    }

    /// "Pop out a tile": see [`Self::next_to_pop_out`].
    pub(crate) fn pop_out_next(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.next_to_pop_out() {
            self.pop_out(target, cx);
        }
    }

    /// "Go to a popped-out tile": the keyboard to the first of them, and each time after
    /// that to the next.
    pub(crate) fn go_to_a_tile(&mut self, cx: &mut Context<Self>) {
        let opened = || self.pop_outs.out.iter().filter(|out| out.opened.is_some());
        let after = (self.pop_outs.went_to)
            .and_then(|last| opened().position(|out| out.target == last))
            .map_or(0, |last| last + 1);
        if let Some(target) = opened().cycle().nth(after).map(|out| out.target) {
            self.go_to_tile(target, cx);
        }
    }

    /// "Go to its window": the keyboard to `target`'s tile.
    pub(crate) fn go_to_tile(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(opened) = (self.pop_outs.find(target)).and_then(|out| out.opened.as_ref()) else {
            return;
        };
        let (window, tile) = (opened.window, opened.tile.clone());
        self.pop_outs.went_to = Some(target);
        let _ = window.update(cx, |_, window, cx| {
            tile.update(cx, |tile, cx| tile.take_keys(window, cx))
        });
    }

    /// What a person's menu offers about their tile of your call: popping it out, or
    /// putting it back and going to it. For someone in your call who can't be popped out just
    /// now it's still there, and a press says why.
    pub(crate) fn pop_out_actions(&self, user: UserId) -> &'static [PersonAction] {
        let target = Target::Person(user);
        let for_now = || {
            let now = self.call_as_tiles_see_it();
            let in_it = now.known && now.seats.iter().any(|seat| seat.user_id == user);
            let stays = self.stays_in(target).is_some_and(|stays| stays.for_now);
            in_it && !now.blocked.contains(&user) && stays
        };
        let offered = self.can_pop_out(target) || for_now();
        match (self.popped_out(target), offered) {
            (true, _) => &[PersonAction::PutBack, PersonAction::GoToTile],
            (false, true) => &[PersonAction::PopOut],
            (false, false) => &[],
        }
    }

    fn call_as_tiles_see_it(&self) -> CallNow {
        let here = self.client.voice_here();
        let seats = here
            .map(|room| self.client.voice_in(room))
            .unwrap_or_default();
        // Those in a tile too: the seats are empty while the server is away.
        let shown = self.pop_outs.out.iter().map(|out| out.target.user());
        let blocked = (seats.iter().map(|seat| seat.user_id).chain(shown))
            .filter(|user| self.client.is_blocked(*user))
            .collect();
        CallNow {
            // Signing out ends it, though the server may take a while to say so.
            here: here.is_some() && !self.signing_out,
            known: self.client.voice_known(),
            me: Some(self.client.user_id()),
            seats,
            watched: self.client.watched_shares(),
            blocked,
            your_share_shows_windows: self.client.your_share_may_show_new_windows(),
        }
    }

    /// Pop `target` out of the call view, into a window of its own. A share you don't watch
    /// yet is opened by it.
    pub(crate) fn pop_out(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(ports) = self.pop_outs.ports.clone() else {
            return;
        };
        if let Err(why) = self.may_pop_out(target) {
            if let Some(words) = refusal(why) {
                self.show_toast(words, None, cx);
            }
            return;
        }
        // In one place at a time: out there, it doesn't also fill the main area.
        match target {
            Target::Person(user) if self.enlarged_camera == Some(user) => {
                self.enlarged_camera = None
            }
            Target::Share(share) if self.enlarged_share == Some(share) => {
                self.enlarged_share = None
            }
            _ => {}
        }
        let prefs = self.pop_out_prefs();
        let displays = (ports.displays)();
        let Some(display) = stands_on(&displays, prefs.display.as_deref()) else {
            return log::warn!("no display to pop a tile out onto");
        };
        let widest = widest(matches!(target, Target::Share(_)), display.room);
        let width = fitting(opens_at(target, &prefs), widest);
        let corner = prefs.corner;
        if let Target::Share(share) = target
            && !self.client.watched_shares().contains(&share)
        {
            self.open_share(share, cx);
        }
        self.pop_outs.out.push(Out {
            target,
            display: display.name.clone(),
            corner,
            width,
            rested: width,
            opened: None,
        });
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let float = ports.float;
        let window = cx.open_window(window_options(width), move |window, cx| {
            cx.new(|cx| {
                Tile::new(
                    target,
                    corner,
                    (width, widest),
                    client,
                    rt,
                    ports,
                    window,
                    cx,
                )
            })
        });
        cx.spawn(async move |shell, cx| {
            let opened = match window.await {
                Ok(window) => window,
                Err(e) => {
                    log::error!("a popped-out tile's window didn't open: {e:#}");
                    let _ = shell.update(cx, |shell, cx| shell.put_tile_back(target, cx));
                    return;
                }
            };
            let window: AnyWindowHandle = opened.into();
            let floating = window
                .update(cx, |_, window, _| float(window))
                .ok()
                .flatten();
            let tile = opened.entity(cx);
            let kept = shell.update(cx, |shell, cx| match (floating, tile) {
                (Some(floating), Ok(tile)) => {
                    shell.pop_out_opened(target, window, tile, floating, cx)
                }
                // It can't float: back into the call view rather than a window that
                // would hide behind the game or take its keyboard.
                _ => {
                    shell.put_tile_back(target, cx);
                    false
                }
            });
            if !kept.unwrap_or(false) {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        })
        .detach();
        cx.notify();
    }

    /// `target`'s place in the call view as while it's popped out, without a window: for the
    /// app without one (`look.rs`).
    #[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
    pub(crate) fn pretend_popped_out(&mut self, target: Target, cx: &mut Context<Self>) {
        let width = opens_at(target, &PopOutPrefs::default());
        self.pop_outs.out.push(Out {
            target,
            display: String::new(),
            corner: Corner::BottomRight,
            width,
            rested: width,
            opened: None,
        });
        cx.notify();
    }

    /// `target`'s window is there. Whether it is still wanted: it may have been put
    /// back, or gone with the call, while it opened.
    fn pop_out_opened(
        &mut self,
        target: Target,
        window: AnyWindowHandle,
        tile: Entity<Tile>,
        floating: Floating,
        cx: &mut Context<Self>,
    ) -> bool {
        let heard = cx.subscribe(&tile, move |shell, _, event, cx| {
            shell.pop_out_said(target, *event, cx)
        });
        match self.pop_outs.find(target) {
            Some(out) if out.opened.is_none() => {
                out.opened = Some(Opened {
                    window,
                    tile,
                    floating,
                    at: None,
                    _heard: heard,
                })
            }
            _ => return false,
        }
        self.pop_outs_follow(cx);
        self.pop_outs_arrange(cx);
        true
    }

    /// Put `target` back into the call view.
    pub(crate) fn put_tile_back(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(at) = (self.pop_outs.out.iter()).position(|out| out.target == target) else {
            return;
        };
        self.pop_outs.out.remove(at).close(cx);
        // Its place in the call view draws it again: with the picture that waits, for a
        // share that stands still sends no new one for a long time.
        match target {
            Target::Person(user) => self.camera_frame_came(user, cx),
            Target::Share(share) => self.share_frame_came(share, cx),
        }
        self.pop_outs_ask(cx);
        self.pop_outs_arrange(cx);
        cx.notify();
    }

    /// Put every tile back.
    pub(crate) fn put_tiles_back(&mut self, cx: &mut Context<Self>) {
        for target in self.pop_outs.targets() {
            self.put_tile_back(target, cx);
        }
    }

    /// The client said `ev`. Whether that was all there is to do about it: a picture
    /// for a tile that is out, which nothing in the main window draws.
    pub(crate) fn pop_outs_heard(
        &mut self,
        ev: &Option<ClientEvent>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.pop_outs.out.is_empty() {
            return false;
        }
        match ev {
            Some(ClientEvent::CameraFrame { user_id }) => {
                self.pop_out_frame(Target::Person(*user_id), cx)
            }
            Some(ClientEvent::ShareFrame { share }) => {
                self.pop_out_frame(Target::Share(*share), cx)
            }
            Some(ClientEvent::SpeakingChanged) => {
                for out in &self.pop_outs.out {
                    let (Target::Person(user), Some(tile)) = (out.target, out.tile()) else {
                        continue;
                    };
                    let level = self.speaking_level(user, cx);
                    tile.update(cx, |tile, cx| tile.speaking_changed(level, cx));
                }
                false
            }
            _ => {
                self.pop_outs_follow(cx);
                false
            }
        }
    }

    /// A new picture waits for `target`. Taken for its tile if that is out and can be
    /// seen; whether it is out.
    fn pop_out_frame(&mut self, target: Target, cx: &mut Context<Self>) -> bool {
        if !self.pop_outs.has(target) {
            return false;
        }
        // Enlarged in the main window after all: that is where it is drawn, then.
        if self.pop_out_is_enlarged(target) {
            self.put_tile_back(target, cx);
            return false;
        }
        let tile = self
            .pop_outs
            .find(target)
            .and_then(|out| out.tile().cloned());
        let Some(tile) = tile.filter(|tile| tile.read(cx).seen_at().is_some()) else {
            // Its window isn't there yet, or can't be seen: the picture waits.
            return true;
        };
        let user = target.user();
        match target {
            Target::Person(_) => {
                if let Some(frame) = self.client.camera_frame(user) {
                    self.camera_videos.put(user, frame, cx);
                }
            }
            Target::Share(share) => {
                if let Some(frame) = self.client.share_frame(share) {
                    self.share_videos.put(share, frame, cx);
                }
            }
        }
        // Its first: from now on the video draws itself.
        if !tile.read(cx).has_video() {
            self.pop_out_refresh(target, cx);
        }
        true
    }

    fn pop_out_is_enlarged(&self, target: Target) -> bool {
        match target {
            Target::Person(user) => self.enlarged_camera == Some(user),
            Target::Share(share) => self.enlarged_share == Some(share),
        }
    }

    /// Something about your call changed: tiles that have no business being out any
    /// more go, the others show how things are now.
    fn pop_outs_follow(&mut self, cx: &mut Context<Self>) {
        let now = self.call_as_tiles_see_it();
        let mut in_your_share = false;
        for target in self.pop_outs.targets() {
            let why = rules::gone(target, &now);
            in_your_share |= why == Some(Gone::InYourShare);
            match why.is_some() || self.pop_out_is_enlarged(target) {
                true => self.put_tile_back(target, cx),
                false => self.pop_out_refresh(target, cx),
            }
        }
        if in_your_share {
            let words = "Popped-out tiles are back in the call: your share would show them.";
            self.show_toast(words, None, cx);
        }
        self.pop_outs_ask(cx);
    }

    /// Have `target`'s tile read your call again, and draw its video if there is one.
    fn pop_out_refresh(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(tile) = self
            .pop_outs
            .find(target)
            .and_then(|out| out.tile().cloned())
        else {
            return;
        };
        let user = target.user();
        let (video, level) = match target {
            Target::Person(_) if self.pop_out_has_camera(user) => (
                self.camera_videos.draw(user, Fit::Filled, cx),
                self.speaking_level(user, cx),
            ),
            Target::Person(_) => {
                // Their camera went off: the next one starts afresh.
                self.camera_videos.forget(user, cx);
                (None, self.speaking_level(user, cx))
            }
            Target::Share(share) => (self.share_videos.draw(share, Fit::Whole, cx), None),
        };
        let aside = match target {
            Target::Person(_) => self.aside_on_tile(user),
            Target::Share(_) => None,
        };
        tile.update(cx, |tile, cx| tile.refresh(video, level, aside, cx));
    }

    /// Whether `user`'s camera is there to draw in a tile. While the server is away nobody
    /// is listed with one, and those received go on.
    fn pop_out_has_camera(&self, user: UserId) -> bool {
        match self.client.voice_known() {
            true => self.drawn_cameras().contains(&user),
            false => self.client.received_cameras().contains(&user),
        }
    }

    /// The cameras drawn in tiles that are out: their videos are kept, whatever the main
    /// window draws.
    pub(crate) fn popped_out_cameras(&self) -> impl Iterator<Item = UserId> {
        let people = self.pop_outs.out.iter().filter_map(|out| match out.target {
            Target::Person(user) => Some(user),
            Target::Share(_) => None,
        });
        people.filter(|user| self.pop_out_has_camera(*user))
    }

    /// Tell client-core whose cameras and shares are drawn in tiles that are out, and how big:
    /// each at the size its window covers, none while that can't be seen. One that hasn't
    /// opened yet is drawn as before.
    pub(crate) fn pop_outs_ask(&mut self, cx: &App) {
        let out = self.pop_outs.out.iter().filter_map(|out| {
            let scale = out.tile()?.read(cx).seen_at();
            let size = scale.map(|scale| rules::asked_size(tile_size(out.rested), scale));
            Some((out.target, size))
        });
        let mut asked: CamerasApart = rules::cameras_asked(out).collect();
        // And the one in the corner of the page, while you look at something else.
        let corner = self.camera_for_corner();
        asked.extend(corner.map(|(user, size)| (user, Some(size))));
        self.client.show_cameras_apart(asked);

        let shares = self.pop_outs.out.iter().filter_map(|out| {
            let Target::Share(share) = out.target else {
                return None;
            };
            let scale = out.tile()?.read(cx).seen_at()?;
            Some((share, rules::asked_size(shape(out.rested), scale)))
        });
        self.client.show_their_shares_apart(shares);
    }

    /// `target`'s tile says something was done to it.
    fn pop_out_said(&mut self, target: Target, event: TileEvent, cx: &mut Context<Self>) {
        match event {
            TileEvent::PutBack => self.put_tile_back(target, cx),
            TileEvent::StopWatching => {
                // No longer watched, it goes back by the rules.
                if let Target::Share(share) = target {
                    self.client.unwatch_share(share);
                }
                self.pop_outs_follow(cx);
                cx.notify();
            }
            TileEvent::LetGo => self.pop_out_let_go(target, cx),
            TileEvent::Carried { by, done } => self.pop_out_carried(target, by, done, cx),
            // The system may have moved it, and its display has more or less room now.
            TileEvent::Rescaled => self.pop_outs_put_again(cx),
            TileEvent::Sized { width, done } => self.pop_out_sized(target, width, done, cx),
            TileEvent::NextCorner => self.pop_out_next_corner(target, cx),
            // Later: the tile's own window is being updated.
            TileEvent::GoToApp => cx.defer(crate::lifecycle::bring_back),
            TileEvent::Sight => {
                // What waited while it couldn't be seen.
                self.pop_out_frame(target, cx);
                self.pop_outs_ask(cx);
            }
        }
    }

    /// `target`'s tile is dragged, where YAPP moves it itself: the point `by` of it comes
    /// under the pointer, and once that is `done` it was let go there.
    fn pop_out_carried(
        &mut self,
        target: Target,
        by: Point<Pixels>,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        let out = self.pop_outs.find(target);
        let Some(opened) = out.and_then(|out| out.opened.as_ref()) else {
            return;
        };
        let carry = opened.floating.carry.clone();
        // Outside of any update: the system tells GPUI of a moved window at once.
        cx.spawn(async move |shell, cx| {
            carry(by);
            if done {
                let _ = shell.update(cx, |shell, cx| shell.pop_out_let_go(target, cx));
            }
        })
        .detach();
    }

    /// `target`'s tile was dragged somewhere and let go: it goes to the nearest corner
    /// of the display it is on now, and that is where tiles open from now on.
    fn pop_out_let_go(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(ports) = self.pop_outs.ports.clone() else {
            return;
        };
        let displays = (ports.displays)();
        let Some(out) = self.pop_outs.find(target) else {
            return;
        };
        let Some(opened) = out.opened.as_mut() else {
            return;
        };
        if let Some(at) = (opened.floating.at)() {
            let rooms: Vec<(&Display, Bounds<Pixels>)> = displays
                .iter()
                .map(|display| (display, display.all))
                .collect();
            if let Some(display) = placing::display_of(&rooms, at) {
                out.display = display.name.clone();
                out.corner = placing::nearest_corner(display.room, at);
            }
        }
        // Wherever it was let go, it isn't where it was put.
        opened.at = None;
        self.pop_out_remember(target);
        self.pop_outs_arrange(cx);
    }

    /// `target`'s tile goes one corner on, after the last one to the next display.
    fn pop_out_next_corner(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(ports) = self.pop_outs.ports.clone() else {
            return;
        };
        let displays = (ports.displays)();
        let Some(out) = self.pop_outs.find(target) else {
            return;
        };
        let (corner, was_last) = placing::next_corner(out.corner);
        out.corner = corner;
        if was_last {
            let on = displays
                .iter()
                .position(|display| display.name == out.display);
            let next = on.and_then(|on| displays.get((on + 1) % displays.len()));
            if let Some(next) = next {
                out.display.clone_from(&next.name);
            }
        }
        self.pop_out_remember(target);
        self.pop_outs_arrange(cx);
    }

    /// `target`'s tile is `width` wide from now on; `done` once that is settled.
    fn pop_out_sized(&mut self, target: Target, width: f32, done: bool, cx: &mut Context<Self>) {
        let Some(out) = self.pop_outs.find(target) else {
            return;
        };
        out.width = width;
        if done {
            self.pop_out_remember(target);
        }
        self.pop_outs_arrange(cx);
        self.pop_outs.resting = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(RESTS_AFTER).await;
            let _ = shell.update(cx, |shell, cx| {
                for out in &mut shell.pop_outs.out {
                    out.rested = out.width;
                }
                shell.pop_outs_ask(cx);
            });
        }));
    }

    /// Where the next tile opens and how big: as the last one was left.
    pub(crate) fn pop_out_prefs(&mut self) -> PopOutPrefs {
        let client = &self.client;
        let prefs = &mut self.pop_outs.prefs;
        prefs.get_or_insert_with(|| client.pop_out_prefs()).clone()
    }

    /// Where `target` stands and how big it is, kept on this computer for next time.
    fn pop_out_remember(&mut self, target: Target) {
        let mut prefs = self.pop_out_prefs();
        if let Some(out) = self.pop_outs.find(target) {
            prefs.corner = out.corner;
            prefs.display = Some(out.display.clone());
            let width = out.width.round() as u32;
            match target {
                Target::Person(_) => prefs.width = width,
                Target::Share(_) => prefs.share_width = width,
            }
            self.client.set_pop_out_prefs(&prefs);
            self.pop_outs.prefs = Some(prefs);
        }
    }

    /// The displays changed: one may be gone, and the system may have moved any window. Every
    /// tile is put where it belongs again. What is remembered for the next one stays.
    fn pop_outs_put_again(&mut self, cx: &mut Context<Self>) {
        for opened in (self.pop_outs.out.iter_mut()).filter_map(|out| out.opened.as_mut()) {
            opened.at = None;
        }
        self.pop_outs_arrange(cx);
    }

    /// Put every tile where it belongs: those of one corner in a row along the edge,
    /// in the order they were popped out. Only the ones not there already are moved.
    fn pop_outs_arrange(&mut self, cx: &mut Context<Self>) {
        let Some(ports) = self.pop_outs.ports.clone() else {
            return;
        };
        let displays = (ports.displays)();
        let mut moves: Vec<(Place, Bounds<Pixels>)> = Vec::new();
        let mut corners: Vec<(String, Corner)> = Vec::new();
        for out in &mut self.pop_outs.out {
            // A display that was unplugged: onto the main one.
            let Some(display) = stands_on(&displays, Some(&out.display)) else {
                return;
            };
            out.display.clone_from(&display.name);
            let corner = (out.display.clone(), out.corner);
            if !corners.contains(&corner) {
                corners.push(corner);
            }
        }
        for (name, corner) in corners {
            let Some(display) = stands_on(&displays, Some(&name)) else {
                continue;
            };
            let there = (self.pop_outs.out.iter_mut())
                .filter(|out| out.display == name && out.corner == corner);
            let there: Vec<&mut Out> = there.collect();
            // One left larger than this display lets it: as large as it gets here.
            let widths = |out: &&mut Out| {
                let widest = widest(matches!(out.target, Target::Share(_)), display.room);
                (fitting(out.width, widest), widest)
            };
            let sizes: Vec<_> = (there.iter()).map(|out| shape(widths(out).0)).collect();
            let places = placing::stacked(display.room, corner, &sizes);
            for (out, place) in there.into_iter().zip(places) {
                let (corner, width) = (out.corner, widths(&out));
                let Some(opened) = out.opened.as_mut() else {
                    continue;
                };
                opened
                    .tile
                    .update(cx, |tile, cx| tile.placed(corner, width, cx));
                if opened.at != Some(place) {
                    opened.at = Some(place);
                    moves.push((opened.floating.place.clone(), place));
                }
            }
        }
        if moves.is_empty() {
            return;
        }
        // Outside of any update: the system tells GPUI of a moved window at once.
        cx.spawn(async move |_, _| {
            for (place, at) in moves {
                place(at);
            }
        })
        .detach();
    }

    /// In the call view, where `target`'s tile of `size` was: that it is popped out, the
    /// way back, and its label (`on_it`). `named`: who or what it is, for a screen reader.
    /// A tile too small for a label is itself the way back.
    pub(crate) fn render_popped_out(
        &self,
        target: Target,
        named: &str,
        size: TileSize,
        on_it: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let detail = size.detail();
        let id = match target {
            Target::Person(user) => format!("popped-out-{user}"),
            Target::Share(share) => TileId::Share(share).part("popped-out").to_string(),
        };
        let tile = match target {
            Target::Person(user) => TileId::Person(user),
            Target::Share(share) => TileId::Share(share),
        };
        let put_back = cx.listener(move |shell, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            shell.put_tile_back(target, cx)
        });
        let button = secondary_button(SharedString::from(format!("{id}-back")), "Put back", &t)
            .debug_selector(|| "popped-out-back".into())
            // Pressed, not dragged.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let place = div()
            .id(SharedString::from(id))
            .debug_selector(|| "popped-out".into())
            .relative()
            .w(px(size.width))
            .h(px(size.height))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(2))
            .rounded(px(t.radius.md))
            .bg(c.rail)
            .border_1()
            .border_color(c.line)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .map(|place| self.stage_look.with_keys(place, tile))
            .child(self.over_picture(tile, Fit::Whole, cx));
        let button = button.tab_stop(self.stage_look.is_stop(tile));
        let group = |place: Stateful<Div>| {
            keeps_focus(place)
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{named}, popped out")))
                // Clear of the label.
                .pb(px(LABEL_ROOM))
        };
        let place = match detail {
            Detail::Sign => place
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{named}, popped out. Put back")))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.border_color(c.text))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(put_back)
                .child(icon(
                    Icon::OpenExternally,
                    (size.height * 0.4).min(16.0),
                    c.muted,
                )),
            Detail::Label => group(place).child(
                button
                    .flex_none()
                    .px(px(11.0))
                    .py(px(2.0))
                    .text_size(px(t.size.caption))
                    .on_click(put_back),
            ),
            Detail::All => group(place)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(1))
                        .text_size(px(t.size.small))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.muted)
                        .child(icon(Icon::OpenExternally, 14.0, c.muted))
                        .child("Popped out"),
                )
                .child(button.on_click(put_back)),
        };
        place.children(on_it)
    }
}

/// The display named `name`, or the main one where that isn't there (any more).
fn stands_on<'a>(displays: &'a [Display], name: Option<&str>) -> Option<&'a Display> {
    let named = name.and_then(|name| displays.iter().find(|display| display.name == name));
    named.or(displays.first())
}
