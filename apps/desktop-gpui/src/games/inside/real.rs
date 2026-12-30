//! The game itself in its place: its program's picture ([`picture`]), and what goes to it, your
//! keys and the pointer ([`super::hands`]). The page runs in that program, behind its walls; of
//! it only the picture comes here, and only into the place.
//!
//! GPUI gives every key to YAPP first, as for a text box: the game is handed what YAPP leaves
//! it. So push-to-talk hears its key come up like any other, and nothing you type for YAPP
//! goes there.
//!
//! Only a Mac shows another program's picture, and only on a macOS where somebody looked are
//! games here. Everywhere else, and when the picture doesn't come, a game has its own window.

use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Div, HitboxBehavior, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, ScrollEvent, Styled as _, Task, Window, canvas, div,
};
use yapp_client_core::game_inside::{PictureId, Place, ToPage};
use yapp_client_core::{ClientHandle, GameNow};
use yapp_domain::GameId;

use super::hands::{self, Hands};
use super::{Keys, Offered, Shows, Stand};
use crate::games::Games;
use crate::shell::Shell;
use crate::stage::{MenuOf, TileId};

#[cfg_attr(all(target_os = "macos", not(test)), path = "picture/mac.rs")]
#[cfg_attr(not(all(target_os = "macos", not(test))), path = "picture/none.rs")]
pub(super) mod picture;

use picture::Picture;

/// How long a game that was open already has to bring its picture. Then it stays in its own
/// window. It has drawn itself before, so it needs less than a first picture may take, but its
/// window may have to leave the full screen first. One that is just starting says by itself
/// when it's there.
pub(super) const TO_COME: Duration = Duration::from_secs(10);

/// What the shell keeps of the game's own program.
#[derive(Default)]
pub(super) struct Real {
    picture: Option<Picture>,
    hands: Hands,
    told: Option<Told>,
    /// Its place as last drawn, and where that is in the window.
    drawn: Option<(Bounds<Pixels>, Place)>,
    /// As large as the window: for a game that begins before its place was ever drawn. It
    /// hears the right size long before anybody sees it.
    window: Option<Place>,
    /// The app was put away, or the screen locked.
    out_of_sight: bool,
    /// You pressed Play for this one and did nothing since: its own window may come to the
    /// front.
    just_played: Option<GameId>,
    /// They were open already and were asked in: until when the picture of each is waited for.
    going_in: Vec<(GameId, Task<()>)>,
    /// Its page doesn't answer, and you said you'd wait.
    waits: Option<GameId>,
}

/// What a game's program knows, so that it's told only what changed.
struct Told {
    game: GameId,
    /// Once it's there. Another one is another program's: the game began anew.
    picture: Option<PictureId>,
    place: Option<Place>,
    shown: Option<bool>,
    keys: bool,
}

/// How games are inside YAPP, if they are.
pub(super) fn offered(client: &ClientHandle, cx: &App) -> Option<Shows> {
    if let Some(Offered(kind)) = cx.try_global::<Offered>() {
        return Some(*kind);
    }
    (can_be(cx) && client.games_inside()).then_some(Shows::Real)
}

/// Whether another program's picture can be here at all: on which systems, ADR-0021 has why.
pub(crate) fn can_be(cx: &App) -> bool {
    picture::can_be(cx)
}

pub(super) fn is_stand_in(cx: &App) -> bool {
    cx.try_global::<Offered>()
        .is_some_and(|Offered(kind)| *kind == Shows::StandIn)
}

impl Real {
    /// You did something else since you pressed Play.
    pub(super) fn you_went_on(&mut self) {
        self.just_played = None;
    }

    pub(super) fn begins(&mut self, game: GameId) {
        self.just_played = Some(game);
    }

    /// The picture of `game` came, or its time is over.
    fn waits_no_more(&mut self, game: GameId) {
        self.going_in.retain(|(going, _)| *going != game);
    }

    fn place(&self) -> Option<Place> {
        self.drawn.map(|(_, place)| place).or(self.window)
    }
}

impl Shell {
    /// The place a game that begins now gets; `None` for a window of its own.
    pub(in crate::games) fn place_for_a_game(&self, cx: &App) -> Option<Place> {
        let real = offered(&self.client, cx) == Some(Shows::Real) && !self.game_inside.out;
        self.game_inside.real.place().filter(|_| real)
    }

    /// Whether `game` is there and in a window of its own, though it was asked in.
    pub(super) fn fell_out(&self, game: GameId, cx: &App) -> bool {
        let going_in = &self.game_inside.real.going_in;
        !is_stand_in(cx)
            && !self.game_inside.out
            && self.client.game_now(game) == GameNow::Open
            && self.client.game_picture(game).is_none()
            && going_in.iter().all(|(going, _)| *going != game)
    }

    /// Whether `game`, which is open, takes the place now: its picture is there, or it gets a
    /// window of its own as you like it.
    pub(super) fn comes_in(&self, game: GameId, cx: &App) -> bool {
        self.game_inside.out || self.has_a_picture(game, cx)
    }

    /// It has its own window, where it couldn't be here. That one leaves the front to whatever
    /// you do, so it's brought there only if you still wait for it.
    pub(super) fn it_has_its_own_window(&mut self, game: GameId, cx: &mut Context<Self>) {
        if let Some(it) = &mut self.game_inside.it
            && it.place.game == game
        {
            it.stand = Stand::Out;
        }
        let waited = &mut self.game_inside.real.just_played;
        if waited.take_if(|played| *played == game).is_some() {
            self.client.show_game(game);
        }
        self.tell_games_dialog(cx);
        cx.notify();
    }

    /// One that is open already comes in, with its page as it is.
    pub(super) fn ask_it_in(&mut self, game: GameId, cx: &mut Context<Self>) {
        let (Some(place), Some(Games(window))) =
            (self.place_for_a_game(cx), cx.try_global::<Games>())
        else {
            return;
        };
        if let Err(e) = self.client.play_game_inside(game, window.clone(), place) {
            log::warn!("a game couldn't come back: {e}");
        }
        self.wait_for_its_picture(game, cx);
    }

    /// `game` was open when it was asked in: nothing says that it won't come.
    pub(super) fn wait_for_its_picture(&mut self, game: GameId, cx: &mut Context<Self>) {
        if is_stand_in(cx) {
            return;
        }
        let waits = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TO_COME).await;
            let _ = this.update(cx, |this, cx| {
                this.game_inside.real.waits_no_more(game);
                if this.fell_out(game, cx) {
                    this.client.take_game_out(game);
                    this.game_inside_changed(game, cx);
                }
            });
        });
        let real = &mut self.game_inside.real;
        // What it knew was of the last time. Another one that stands here stays until this one
        // comes, and still has to hear that it lost the keys.
        if let Some(told) = real.told.take_if(|told| told.game == game)
            && told.keys
        {
            self.client.tell_game(game, ToPage::Keys(false));
        }
        real.waits_no_more(game);
        real.going_in.push((game, waits));
    }

    pub(super) fn its_picture_came(&mut self, game: GameId) {
        if self.client.game_picture(game).is_some() {
            self.game_inside.real.waits_no_more(game);
        }
    }

    /// Whether your game's picture is there, or a stand-in for it.
    pub(super) fn has_a_picture(&self, game: GameId, cx: &App) -> bool {
        is_stand_in(cx) || self.client.game_picture(game).is_some()
    }

    /// Before each draw, once it's known whose the keys are: the picture that is shown, and
    /// what its program hears of where it stands.
    pub(super) fn settle_real_game(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = window.viewport_size();
        self.game_inside.real.window = place(size, window.scale_factor());
        if is_stand_in(cx) {
            return;
        }
        let game = self.game_inside.game();
        let shows = game.and_then(|game| self.client.game_picture(game));
        let real = &mut self.game_inside.real;
        match shows {
            Some(_) if real.picture.is_none() => real.picture = Picture::new(window, cx),
            // Nothing of the last one is left for the next.
            None => real.picture = None,
            Some(_) => {}
        }
        if let Some(picture) = &mut real.picture {
            picture.show(shows);
        }
        if let Some(waits) = real.waits
            && !self.client.game_is_busy(waits)
        {
            real.waits = None;
        }
        self.tell_your_game(window, cx);
    }

    /// Tell your game what changed: its place, whether anybody sees it, and whether it has the
    /// keys. It never has them while YAPP isn't in front: a page that believes it has could
    /// turn on what keeps every other program from the keyboard.
    pub(crate) fn tell_your_game(&mut self, window: &Window, cx: &App) {
        if is_stand_in(cx) {
            return;
        }
        let on = |game: &GameId| self.client.game_now(*game).is_on();
        let Some(game) = self.game_inside.game().filter(on) else {
            self.game_inside.real.told = None;
            return self.game_inside.real.hands.let_go();
        };
        let picture = self.client.game_picture(game);
        let large = self.large_game_here() == Some(game) && !self.page_open();
        let inside = &mut self.game_inside;
        let shown = large && window.is_visible() && !inside.real.out_of_sight;
        let keys = shown
            && inside.keys == Keys::Given
            && inside.area.is_focused(window)
            && window.is_window_active();
        let real = &mut inside.real;
        let is_another = real.told.as_ref().is_some_and(|told| {
            let begun_anew = |shown| picture.is_some_and(|picture| picture != shown);
            told.game != game || told.picture.is_some_and(begun_anew)
        });
        if is_another {
            real.told = None;
            real.hands.let_go();
        }
        let told = real.told.get_or_insert(Told {
            game,
            picture: None,
            place: None,
            shown: None,
            keys: false,
        });
        told.picture = picture.or(told.picture);
        let place = real.drawn.map(|(_, place)| place);
        if place.is_some() && told.place != place {
            told.place = place;
            if let Some(place) = place {
                self.client.tell_game(game, ToPage::Place(place));
            }
        }
        if told.shown != Some(shown) {
            told.shown = Some(shown);
            self.client.tell_game(game, ToPage::Shown(shown));
        }
        if told.keys != keys {
            told.keys = keys;
            self.client.tell_game(game, ToPage::Keys(keys));
        }
        if !keys && !shown {
            real.hands.let_go();
        } else if !keys {
            real.hands.let_go_of_keys();
        }
    }

    /// The app went out of sight ([`crate::lifecycle::PutAway`]), or came back.
    pub(crate) fn game_out_of_sight(&mut self, out: bool, cx: &mut Context<Self>) {
        self.game_inside.real.out_of_sight = out;
        if !out {
            return cx.notify();
        }
        // Nothing is drawn from here on, so it's told now.
        self.game_inside.real.hands.let_go();
        if let Some(told) = &mut self.game_inside.real.told {
            for (said, was) in [
                (ToPage::Keys(false), told.keys),
                (ToPage::Shown(false), told.shown != Some(false)),
            ] {
                if was {
                    self.client.tell_game(told.game, said);
                }
            }
            (told.keys, told.shown) = (false, Some(false));
        }
    }

    /// Finds out where the game's place is, as it's drawn.
    pub(super) fn measure_its_place(&self, cx: &mut Context<Self>) -> Div {
        let shell = cx.weak_entity();
        let measured = canvas(
            move |bounds, window, cx| {
                let _ = shell.update(cx, |this, cx| {
                    let place = place(bounds.size, window.scale_factor());
                    this.game_inside.real.drawn = place.map(|place| (bounds, place));
                    this.tell_your_game(window, cx);
                });
            },
            |_, _, _, _| {},
        );
        div().absolute().inset_0().child(measured.size_full())
    }

    /// The picture, and over it what hears the pointer.
    pub(super) fn render_real_game(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let behind = self.theme.colors.sidebar;
        let picture = self.game_inside.real.picture.as_ref()?.draw(behind, cx);
        let shell = cx.weak_entity();
        // Also where the pointer isn't over it any more, while it drags.
        let follows = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let moves = shell.clone();
                window.on_mouse_event(move |moved: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble() {
                        let over = hitbox.is_hovered(window);
                        let _ = moves.update(cx, |this, _| this.pointer_moved(moved, over, window));
                    }
                });
                window.on_mouse_event(move |up: &MouseUpEvent, phase, window, cx| {
                    if phase.capture() {
                        let _ = shell.update(cx, |this, _| this.pointer_came_up(up, window));
                    }
                });
            },
        );
        let cover = div()
            .id("game-cover")
            .debug_selector(|| "game-cover".into())
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(cx.listener(Self::pointer_pressed))
            .on_scroll(cx.listener(|this, scroll: &ScrollEvent, window, cx| {
                cx.stop_propagation();
                let held = hands::held(scroll.modifiers, window.capslock());
                this.tell_of_the_pointer(|_, corner| {
                    let at = hands::at(scroll.position, corner);
                    Some(hands::scrolled(scroll.delta, at, held))
                });
            }))
            .child(follows.size_full());
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .child(picture)
                .child(cover)
                .into_any_element(),
        )
    }

    /// Every press there is the game's, and gives it your keys. Only the right button has our
    /// menu until it has them, and the click that brings YAPP to the front does no more.
    fn pointer_pressed(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if press.button == MouseButton::Right && !self.game_inside.hears {
            if let Some(brings) = self.brings(TileId::Game(self.client.user_id())) {
                let of = MenuOf::tile(&brings);
                self.tile_menu.right_clicked(of, press, window, cx);
                cx.notify();
            }
            return;
        }
        self.give_keys(window, cx);
        self.tell_your_game(window, cx);
        if press.first_mouse {
            return;
        }
        let held = hands::held(press.modifiers, window.capslock());
        self.tell_of_the_pointer(|hands, corner| {
            let at = hands::at(press.position, corner);
            hands.pressed(press.button, press.click_count, at, held)
        });
    }

    fn pointer_came_up(&mut self, up: &MouseUpEvent, window: &Window) {
        let held = hands::held(up.modifiers, window.capslock());
        self.tell_of_the_pointer(|hands, corner| {
            let at = hands::at(up.position, corner);
            hands.came_up(up.button, up.click_count, at, held)
        });
    }

    fn pointer_moved(&mut self, moved: &MouseMoveEvent, over: bool, window: &Window) {
        let held = hands::held(moved.modifiers, window.capslock());
        self.tell_of_the_pointer(|hands, corner| {
            let drags = moved.pressed_button.is_some();
            hands.moved(over, drags, hands::at(moved.position, corner), held)
        });
    }

    /// Tell the game that is seen what `of` makes of its place's corner.
    fn tell_of_the_pointer<Said: IntoIterator<Item = ToPage>>(
        &mut self,
        of: impl FnOnce(&mut Hands, gpui::Point<Pixels>) -> Said,
    ) {
        let real = &mut self.game_inside.real;
        let seen = (real.told.as_ref()).filter(|told| told.shown == Some(true));
        if let (Some(told), Some((bounds, _))) = (seen, real.drawn) {
            for said in of(&mut real.hands, bounds.origin) {
                self.client.tell_game(told.game, said);
            }
        }
    }

    /// A key that is the game's went down, or is held. Which of the two only the system says:
    /// GPUI doesn't for a key that types nothing, such as an arrow.
    pub(super) fn game_hears_key(&mut self) {
        self.game_hears(picture::struck(false));
    }

    pub(super) fn game_hears_key_up(&mut self) {
        self.game_hears(picture::struck(true));
    }

    pub(super) fn game_hears_modifiers(&mut self, held: gpui::Modifiers) {
        self.game_hears(picture::struck_modifier(held));
    }

    fn game_hears(&mut self, struck: Option<hands::Struck>) {
        let real = &mut self.game_inside.real;
        let (Some(struck), Some(told)) = (struck, real.told.as_ref().filter(|told| told.keys))
        else {
            return;
        };
        for said in real.hands.key(struck) {
            self.client.tell_game(told.game, said);
        }
    }

    /// Whether `game` doesn't answer, and you're still to say what to do. In its own window it
    /// asks there.
    pub(super) fn asks_about_your_game(&self, game: GameId) -> bool {
        self.client.game_is_busy(game) && self.game_inside.real.waits != Some(game)
    }

    pub(super) fn wait_for_your_game(&mut self, game: GameId, cx: &mut Context<Self>) {
        self.game_inside.real.waits = Some(game);
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn shown_picture(&self) -> Option<yapp_client_core::game_inside::PictureId> {
        self.game_inside.real.picture.as_ref()?.shows
    }
}

/// The place that is `size` large, on a screen with so many pixels to the point.
fn place(size: gpui::Size<Pixels>, scale: f32) -> Option<Place> {
    let whole = |side: Pixels| f64::from((f32::from(side) * scale).round() / scale);
    Place::new(whole(size.width), whole(size.height), f64::from(scale))
}
