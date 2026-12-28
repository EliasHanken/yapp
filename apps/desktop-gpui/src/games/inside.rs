//! A game inside YAPP: one more thing that can be large in a channel or a call
//! (`watch_and_talk.rs`), with the chat beside it, and one of your call's tiles. It stands in
//! the channel you began it in. Elsewhere it's put away and not closed, and there again when
//! you come back. How it looks is in [`view`].
//!
//! Its picture and its keys go to and from the game's own program: [`real`]. Where that can't
//! show its picture here, every game has a window of its own (#804).

use gpui::{App, Context, FocusHandle, Global, Window};
use yapp_client_core::call::ChatPlace;
use yapp_client_core::{ClientHandle, GameNow, GamePlace};
use yapp_domain::{ChannelId, GameId};

use super::GamesDialog;
use super::words::Yours;
use crate::shell::{ModalKind, Shell};
use crate::stage::{Brings, InGame, Kind, Shown, TileId};

mod hands;
pub(super) mod real;
mod view;

/// Games open inside YAPP, says a test or a picture of the app. For everyone else it goes by
/// the system ([`real::offered`]).
pub(super) struct Offered(pub(super) Shows);

/// What a game's place shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shows {
    /// Squares, the same on every system, and no program behind them.
    StandIn,
    /// The picture of the game's own program.
    Real,
}

impl Global for Offered {}

/// Where your game is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stand {
    /// It fills the main area of its channel.
    Large,
    /// Put away: in its channel's row, and on its tile in a call.
    Away,
    /// In a window of its own, as you like it.
    Out,
    /// The same, as it couldn't be here.
    Fell,
}

impl Stand {
    fn is_inside(self) -> bool {
        matches!(self, Stand::Large | Stand::Away)
    }
}

#[derive(Clone, Copy, Debug)]
struct Yourself {
    place: GamePlace,
    stand: Stand,
    /// It closed by itself while it was large: its place says so until you go on.
    over: bool,
    /// Others see that you play it, or saw it until it was over.
    seen: bool,
}

/// Whose the keys are, as far as the game goes. What lies over the window (a dialog, a card,
/// a menu) takes them from the game. Once it's gone they're on the game's place, and not the
/// game's until you give them again: it may have closed by itself while you typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Keys {
    #[default]
    Elsewhere,
    /// On its place, but not its own: you haven't given them, or it has ended.
    OnPlace,
    /// You gave them to the game.
    Given,
}

/// What the shell keeps of it.
pub(crate) struct GameInside {
    it: Option<Yourself>,
    /// You began this one, and it takes the place once it's there.
    coming: Option<GamePlace>,
    /// You left this one, and its program hasn't ended yet.
    leaving: Option<GameId>,
    /// You like games in a window of their own.
    out: bool,
    /// The game's own place, under our bar.
    area: FocusHandle,
    keys: Keys,
    /// The game has your keys now, as of this draw.
    hears: bool,
    real: real::Real,
}

impl GameInside {
    pub(crate) fn new(client: &ClientHandle, cx: &mut App) -> Self {
        GameInside {
            it: None,
            coming: None,
            leaving: None,
            out: client.games_go_out(),
            area: cx.focus_handle().tab_stop(true),
            keys: Keys::Elsewhere,
            hears: false,
            real: real::Real::default(),
        }
    }

    /// The game that stands inside, wherever that is.
    pub(super) fn game(&self) -> Option<GameId> {
        let it = self.it.filter(|it| it.stand.is_inside())?;
        Some(it.place.game)
    }

    /// Whether the keys are on the game's place.
    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        self.area.is_focused(window)
    }

    /// Whether the game has your keys, so that only a few are still YAPP's
    /// ([`crate::keys::GAME_HAS_THEM`]).
    pub(crate) fn hears(&self) -> bool {
        self.hears
    }

    /// You pressed something, wherever that was.
    pub(crate) fn you_did_something(&mut self) {
        self.real.you_went_on();
    }

    /// You go on by Tab.
    pub(crate) fn you_went_on(&mut self) {
        self.keys = Keys::Elsewhere;
    }
}

impl Shell {
    /// You start `place`'s game, or start it again: it stands in that channel, or has its own
    /// window if you like that better. One game at a time stands in YAPP: another one goes on
    /// in a window of its own, but only once this one is open. It may be refused, or come to
    /// nothing.
    pub(crate) fn game_begins(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        if real::offered(&self.client, cx).is_none() {
            return;
        }
        self.game_inside.real.begins(place.game);
        if self.client.starts_afresh_at(place) {
            // It closes first: what begins then takes the place.
            self.game_inside.coming = Some(place);
            return;
        }
        // Begun where others see it, say: it was open in a window of its own.
        let open = self.client.game_now(place.game) == GameNow::Open;
        if open && self.game_inside.game() != Some(place.game) && !self.game_inside.out {
            self.wait_for_its_picture(place.game, cx);
        }
        self.game_inside.coming = Some(place);
        self.let_the_game_in(cx);
    }

    /// The game you began doesn't come, or needn't any more: what stands there stays.
    pub(super) fn game_refused(&mut self, game: GameId) {
        let coming = &mut self.game_inside.coming;
        coming.take_if(|place| place.game == game);
    }

    /// The game you began takes the place, if it's far enough.
    fn let_the_game_in(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.game_inside.coming else {
            return;
        };
        let now = self.client.game_now(place.game);
        let standing = self
            .game_inside
            .game()
            .filter(|game| *game != place.game && self.client.game_now(*game).is_on());
        match standing {
            Some(_) if self.fell_out(place.game, cx) => {
                self.game_inside.coming = None;
                return self.it_has_its_own_window(place.game, cx);
            }
            // It's on its way in.
            Some(_) if now == GameNow::Open && !self.comes_in(place.game, cx) => return,
            Some(before) if now == GameNow::Open => self.client.take_game_out(before),
            Some(_) => {
                if matches!(now, GameNow::Stopped(_)) {
                    self.game_inside.coming = None;
                }
                return;
            }
            // What stood here fell out while this one was on its way, and so did this one.
            None if self.fell_out(place.game, cx) => {
                self.game_inside.coming = None;
                self.stand_game(place, Stand::Fell, cx);
                return self.it_has_its_own_window(place.game, cx);
            }
            // Nobody has said yet whether it may.
            None if now == GameNow::Closed && !self.is_your_game(place.game) => return,
            None => {}
        }
        self.game_inside.coming = None;
        let stand = match self.game_inside.out {
            true => Stand::Out,
            false => Stand::Large,
        };
        self.game_inside.leaving = None;
        self.stand_game(place, stand, cx);
    }

    fn stand_game(&mut self, place: GamePlace, stand: Stand, cx: &mut Context<Self>) {
        let over = self.game_inside.it.is_some_and(|it| {
            it.over && it.place.game == place.game && !self.client.game_now(place.game).is_on()
        });
        self.game_inside.it = Some(Yourself {
            place,
            stand,
            over,
            seen: self.is_seen(place.game),
        });
        // Another game doesn't get what you gave to this one.
        if self.game_inside.keys == Keys::Given {
            self.game_inside.keys = Keys::OnPlace;
        }
        if stand == Stand::Large && self.client.voice_here() == Some(place.channel) {
            self.none_large_in_the_call();
        }
        self.tell_games_dialog(cx);
        cx.notify();
    }

    /// Something else in your call gets large: a game there is put away.
    pub(crate) fn puts_the_game_away(&mut self) {
        let call = self.client.voice_here();
        if let Some(it) = &mut self.game_inside.it
            && it.stand == Stand::Large
            && call == Some(it.place.channel)
        {
            it.stand = Stand::Away;
        }
    }

    /// Your game in the open channel, large or put away, if it's inside YAPP.
    fn game_here(&self) -> Option<Yourself> {
        let it = self.game_inside.it?;
        let here = it.stand.is_inside() && Some(it.place.channel) == self.channel;
        let there = it.over || self.client.game_now(it.place.game) != GameNow::Closed;
        (here && there).then_some(it)
    }

    /// The game that fills the main area of the open channel.
    pub(crate) fn large_game_here(&self) -> Option<GameId> {
        let it = self.game_here().filter(|it| it.stand == Stand::Large)?;
        Some(it.place.game)
    }

    /// Its tile in your call, if you play in the call's channel.
    pub(crate) fn game_tile_in(&self, call: ChannelId) -> Option<TileId> {
        self.game_here().filter(|it| it.place.channel == call)?;
        Some(TileId::Game(self.client.user_id()))
    }

    /// Escape, or the way back to the chat: it waits, put away.
    pub(crate) fn put_game_away(&mut self, cx: &mut Context<Self>) {
        // One that's over has nothing to come back to.
        self.game_inside.it.take_if(|it| it.over);
        if let Some(it) = &mut self.game_inside.it {
            it.stand = Stand::Away;
        }
        self.game_inside.keys = Keys::Elsewhere;
        cx.notify();
    }

    /// Bring your game back, in its channel, with the keys on its place. They're the game's
    /// only once you give them.
    pub(crate) fn show_your_game(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Yourself { mut place, .. }) = self.game_inside.it else {
            return;
        };
        match (self.spot(place.channel), self.channel) {
            // That channel is gone.
            (None, Some(here)) => place.channel = here,
            _ if self.channel != Some(place.channel) || self.page_open() => {
                self.select_channel(place.channel, cx)
            }
            _ => {}
        }
        // Back to its tile afterwards, and else to where you write.
        let on = window.focused(cx);
        if on
            .as_ref()
            .is_some_and(|keys| self.stage_look.tile_with(keys).is_some())
        {
            self.keep_for_later(on, cx);
        }
        self.stand_game(place, Stand::Large, cx);
        self.keys_on_its_place(window, cx);
    }

    fn keys_on_its_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.you_came_here();
        self.game_inside.keys = Keys::OnPlace;
        window.focus(&self.game_inside.area, cx);
        cx.notify();
    }

    /// You're at the game now and no longer where you were writing, so nothing takes you back
    /// there but you. Its tile is still where you came from.
    fn you_came_here(&mut self) {
        self.keys_before_enlarged
            .take_if(|before| !before.was_a_tile());
    }

    /// You click it, or press Enter on it: your keys are the game's.
    fn give_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keys_on_its_place(window, cx);
        self.game_inside.keys = Keys::Given;
    }

    /// Escape takes them back, if the game had them. Whether it did.
    fn take_keys_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.game_inside.keys != Keys::Given {
            return false;
        }
        self.keys_on_its_place(window, cx);
        self.keys_to_the_chat(window, cx);
        true
    }

    /// You pressed Play again in its place, and are there still.
    pub(super) fn stay_in_its_place(
        &mut self,
        game: GameId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let here = self.large_game_here() == Some(game);
        if here {
            self.keys_on_its_place(window, cx);
        }
        here
    }

    /// Bring `game` to the front: here, or its own window.
    pub(super) fn show_game(&mut self, game: GameId, window: &mut Window, cx: &mut Context<Self>) {
        match self.game_inside.game() == Some(game) {
            true => self.show_your_game(window, cx),
            false => self.client.show_game(game),
        }
    }

    /// It goes on in a window of its own, and so do games from now on.
    pub(crate) fn pop_game_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(it) = self.game_inside.it else {
            return;
        };
        self.like_games_out(true);
        self.client.take_game_out(it.place.game);
        self.stand_game(it.place, Stand::Out, cx);
        self.game_inside.keys = Keys::Elsewhere;
        self.keys_after_you_closed(window, cx);
    }

    /// From its own window back into YAPP, and so do games from now on.
    pub(super) fn put_game_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.like_games_out(false);
        if let Some(it) = self.game_inside.it {
            self.ask_it_in(it.place.game, cx);
        }
        self.show_your_game(window, cx);
    }

    fn like_games_out(&mut self, out: bool) {
        self.game_inside.out = out;
        self.client.keep_games_out(out);
    }

    /// Whether `game` is inside YAPP, or was popped out of it.
    pub(super) fn is_your_game(&self, game: GameId) -> bool {
        self.game_inside.it.is_some_and(|it| it.place.game == game)
    }

    /// Close it, and get up from where others see you play.
    pub(crate) fn leave_your_game(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(it) = self.game_inside.it.take() else {
            return;
        };
        let game = it.place.game;
        // If it was closing to begin anew, it doesn't come.
        self.game_refused(game);
        match self.client.game_now(game).is_on() {
            true => {
                self.game_inside.leaving = Some(game);
                self.client.stop_game(game);
            }
            // It stopped by itself: that's no more to say.
            false if self.is_seen(game) => self.client.keep_game_to_yourself(),
            false => {}
        }
        self.game_inside.keys = Keys::Elsewhere;
        self.tell_games_dialog(cx);
        self.keys_after_you_closed(window, cx);
        cx.notify();
    }

    /// The keys go to where you write, if that's in sight.
    pub(crate) fn keys_to_the_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.channel_covered() {
            self.focus_composer(window, cx);
        }
    }

    /// The keys go back to the game's place, if you were there. Whether they do.
    pub(crate) fn focus_game(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let its = self.game_inside.keys != Keys::Elsewhere && self.large_game_here().is_some();
        if its {
            window.focus(&self.game_inside.area, cx);
        }
        its
    }

    /// Whether its program knows you again next time: what the row's list has for it, and it
    /// asks as there.
    pub(crate) fn be_known_to_your_game(
        &mut self,
        known: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (self.game_here(), known) {
            (Some(it), true) => self.let_know(it.place, window, cx),
            (Some(it), false) => self.ask_to_be_forgotten(it.place, window, cx),
            (None, _) => {}
        }
    }

    /// Whether others see that you play `game`, or will once it's open.
    fn is_seen(&self, game: GameId) -> bool {
        self.client.shown_game().is_some_and(|p| p.game == game)
    }

    /// Your game in `channel` that nobody else sees.
    pub(super) fn played_alone_in(&self, channel: ChannelId) -> Option<GameId> {
        let Yourself {
            place, over, seen, ..
        } = self.game_inside.it?;
        // Nobody is seen at one that closed, so there it's as it was.
        let seen = self.is_seen(place.game) || (over && seen);
        (place.channel == channel && !seen).then_some(place.game)
    }

    /// Play `place`'s game there, and nobody else sees it.
    pub(super) fn play_unseen(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        let Some(games) = self.game_window(cx) else {
            return;
        };
        let inside = self.place_for_a_game(cx);
        let playing = (self.client).begin_game(place.game, None, inside, games);
        self.game_begins(place, cx);
        self.start_game(place.game, playing, cx);
    }

    /// What the row over the chat says of `game`, which is on; `None` once you left it.
    pub(super) fn where_it_is(&self, game: GameId, cx: &App) -> Option<Yours> {
        if self.game_inside.leaving == Some(game) {
            return None;
        }
        let it = self.game_inside.it.filter(|it| it.place.game == game);
        Some(match it.map(|it| it.stand) {
            Some(Stand::Large | Stand::Away) => Yours::PutAway,
            Some(Stand::Out) if real::offered(&self.client, cx).is_some() => Yours::PoppedOut,
            Some(Stand::Out | Stand::Fell) | None => Yours::Open,
        })
    }

    /// How it goes with `game` changed.
    pub(super) fn game_inside_changed(&mut self, game: GameId, cx: &mut Context<Self>) {
        let now = self.client.game_now(game);
        let in_sight = self.large_game_here_or_closed();
        self.its_picture_came(game);
        if self.game_inside.game() == Some(game) && self.fell_out(game, cx) {
            self.it_has_its_own_window(game, cx);
        }
        let inside = &mut self.game_inside;
        if !now.is_on() && inside.leaving == Some(game) {
            inside.leaving = None;
        }
        if let Some(it) = &mut inside.it
            && it.place.game == game
        {
            it.over = now == GameNow::Closed;
            if it.over && in_sight != Some(game) {
                inside.it = None;
            }
        }
        if (inside.coming).is_some_and(|place| place.game == game) {
            self.let_the_game_in(cx);
        }
        self.tell_games_dialog(cx);
        cx.notify();
    }

    /// The list of games says where yours is.
    pub(super) fn tell_games_dialog(&self, cx: &mut Context<Self>) {
        let inside = self.game_inside.game();
        let place = self.place_for_a_game(cx);
        if let Some(dialog) = self.modal_view::<GamesDialog>(ModalKind::Games) {
            dialog.update(cx, |dialog, cx| dialog.is_inside(inside, place, cx));
        }
    }

    /// The game that stands large in the open channel, also if it closed just now.
    fn large_game_here_or_closed(&self) -> Option<GameId> {
        let it = self.game_inside.it?;
        let here = it.stand == Stand::Large && Some(it.place.channel) == self.channel;
        here.then_some(it.place.game)
    }

    /// Before each draw, once whatever closes by itself has closed: whose the keys are
    /// ([`Keys`]).
    pub(crate) fn settle_game_inside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let large = self.large_game_here();
        if large.is_none() {
            // You went on from what was over.
            self.game_inside.it.take_if(|it| it.over);
        }
        if let Some(it) = self.game_inside.it
            && self.client.game_now(it.place.game).is_on()
        {
            let seen = self.is_seen(it.place.game);
            self.game_inside.it = Some(Yourself { seen, ..it });
        }
        let game = large.filter(|_| !self.page_open());
        let open = game.is_some_and(|game| {
            self.client.game_now(game) == GameNow::Open && self.has_a_picture(game, cx)
        });
        let on = self.game_inside.has_keys(window);
        let writing = self.writing_somewhere(window, cx);
        if on && game.is_some() && self.game_inside.keys == Keys::Elsewhere {
            // By Tab.
            self.you_came_here();
        }
        let inside = &mut self.game_inside;
        inside.keys = match inside.keys {
            _ if game.is_none() || writing => Keys::Elsewhere,
            Keys::Given if !open || !on => Keys::OnPlace,
            Keys::Elsewhere if on => Keys::OnPlace,
            keys => keys,
        };
        inside.hears = inside.keys == Keys::Given && on;
        self.settle_real_game(window, cx);
    }

    /// What your game brings to its tile and its menu.
    pub(crate) fn game_brings(&self, bare: Brings) -> Option<Brings> {
        let it = self.game_here()?;
        let in_the_call = self.client.voice_here() == self.channel;
        let now = match self.chat_is() {
            Some(crate::watch_and_talk::Chat::Beside(_)) => ChatPlace::Beside,
            _ => ChatPlace::Below,
        };
        let how = self.client.game_now(it.place.game);
        let on = how.is_on();
        let program = (self.client.program_at(it.place)).filter(|_| how == GameNow::Open);
        Some(Brings {
            kind: Kind::Game,
            name: self.game_name(it.place.game)?,
            shown: match it.stand {
                Stand::Large => Shown::Large,
                Stand::Away | Stand::Out | Stand::Fell => Shown::Small,
            },
            pops_out: on,
            game: Some(InGame {
                ended: !on,
                // In a call its button and the empty stage have that.
                chat: (!in_the_call).then(|| self.chat_chosen().unwrap_or(now)),
                knows_you: program.map(|there| self.client.is_known_to(there)),
            }),
            ..bare
        })
    }
}

#[cfg(test)]
mod shell_tests;
