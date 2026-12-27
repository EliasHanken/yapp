//! A game inside YAPP: one more thing that can be large in a channel or a call
//! (`watch_and_talk.rs`), with the chat beside it, and one of your call's tiles. It stands in
//! the channel you began it in. Elsewhere it's put away and not closed, and there again when
//! you come back. How it looks is in [`view`].
//!
//! Nobody has it yet ([`Offered`]): its picture is a stand-in until the real one comes from
//! the game's own program (#804), and that window is what everyone plays in.

use gpui::{App, Context, FocusHandle, Global, Window};
use yapp_client_core::call::ChatPlace;
use yapp_client_core::{ClientHandle, GameNow, GamePlace};
use yapp_domain::{ChannelId, GameId};

use super::words::Yours;
use super::{Games, GamesDialog};
use crate::shell::{ModalKind, Shell};
use crate::stage::{Brings, InGame, Kind, Shown, TileId};

mod view;

/// Games open inside YAPP. Nothing in a release sets it.
#[cfg_attr(
    not(any(test, all(debug_assertions, feature = "drawing-bench"))),
    expect(dead_code, reason = "until the real picture comes")
)]
pub(super) struct Offered;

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
}

#[derive(Clone, Copy, Debug)]
struct Yourself {
    place: GamePlace,
    stand: Stand,
}

/// What the shell keeps of it.
pub(crate) struct GameInside {
    it: Option<Yourself>,
    /// You left this one, and its program hasn't ended yet.
    leaving: Option<GameId>,
    /// You like games in a window of their own.
    out: bool,
    /// The game's own place, under our bar.
    area: FocusHandle,
    /// You gave the game your keys: they're its own while they're on its place.
    given: bool,
    /// It has them now, as of this draw.
    hears: bool,
}

impl GameInside {
    pub(crate) fn new(client: &ClientHandle, cx: &mut App) -> Self {
        GameInside {
            it: None,
            leaving: None,
            out: client.games_go_out(),
            area: cx.focus_handle().tab_stop(true),
            given: false,
            hears: false,
        }
    }

    /// The game that stands inside, wherever that is.
    pub(super) fn game(&self) -> Option<GameId> {
        let it = self.it.filter(|it| it.stand != Stand::Out)?;
        Some(it.place.game)
    }

    /// Whether the keys are on the game's place.
    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        self.area.is_focused(window)
    }
}

impl Shell {
    /// You start `place`'s game, or start it again: it stands in that channel, or has its own
    /// window if you like that better. One game at a time stands in YAPP: another one goes on
    /// in a window of its own.
    pub(crate) fn game_begins(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        if !cx.has_global::<Offered>() {
            return;
        }
        let before = self.game_inside.game().filter(|game| *game != place.game);
        if let Some(before) = before {
            self.client.take_game_out(before);
        }
        let stand = match self.game_inside.out {
            true => Stand::Out,
            false => Stand::Large,
        };
        self.game_inside.leaving = None;
        self.stand_game(place, stand, cx);
    }

    fn stand_game(&mut self, place: GamePlace, stand: Stand, cx: &mut Context<Self>) {
        self.game_inside.it = Some(Yourself { place, stand });
        self.game_inside.given = false;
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
        let here = it.stand != Stand::Out && Some(it.place.channel) == self.channel;
        let there = self.client.game_now(it.place.game) != GameNow::Closed;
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
        if let Some(it) = &mut self.game_inside.it {
            it.stand = Stand::Away;
        }
        self.game_inside.given = false;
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
        window.focus(&self.game_inside.area, cx);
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
        self.keys_to_the_chat(window, cx);
    }

    /// From its own window back into YAPP, and so do games from now on.
    pub(super) fn put_game_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.like_games_out(false);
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
        match self.client.game_now(game).is_on() {
            true => {
                self.game_inside.leaving = Some(game);
                self.client.stop_game(game);
            }
            // It stopped by itself: that's no more to say.
            false if self.is_seen(game) => self.client.keep_game_to_yourself(),
            false => {}
        }
        self.game_inside.given = false;
        self.tell_games_dialog(cx);
        self.keys_to_the_chat(window, cx);
        cx.notify();
    }

    /// The keys go to where you write, if that's in sight.
    fn keys_to_the_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.channel_covered() {
            self.focus_composer(window, cx);
        }
    }

    /// The keys go back to the game, if you had given them to it. Whether they do.
    pub(crate) fn focus_game(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let its = self.game_inside.given && self.large_game_here().is_some();
        if its {
            window.focus(&self.game_inside.area, cx);
        }
        its
    }

    /// Whether others see that you play `game`, or will once it's open.
    fn is_seen(&self, game: GameId) -> bool {
        self.client.shown_game().is_some_and(|p| p.game == game)
    }

    /// Your game in `channel` that nobody else sees.
    pub(super) fn played_alone_in(&self, channel: ChannelId) -> Option<GameId> {
        let place = self.game_inside.it?.place;
        (place.channel == channel && !self.is_seen(place.game)).then_some(place.game)
    }

    /// Play `place`'s game there, and nobody else sees it.
    pub(super) fn play_unseen(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        let Some(Games(games)) = cx.try_global::<Games>() else {
            return;
        };
        let playing = self.client.play_game(place.game, games.clone());
        self.start_game(playing, cx);
        self.game_begins(place, cx);
    }

    /// What the row over the chat says of `game`, which is on; `None` once you left it.
    pub(super) fn where_it_is(&self, game: GameId) -> Option<Yours> {
        if self.game_inside.leaving == Some(game) {
            return None;
        }
        let it = self.game_inside.it.filter(|it| it.place.game == game);
        Some(match it.map(|it| it.stand) {
            Some(Stand::Large | Stand::Away) => Yours::PutAway,
            Some(Stand::Out) => Yours::PoppedOut,
            None => Yours::Open,
        })
    }

    /// How it goes with `game` changed.
    pub(super) fn game_inside_changed(&mut self, game: GameId, cx: &mut Context<Self>) {
        let now = self.client.game_now(game);
        let inside = &mut self.game_inside;
        if !now.is_on() && inside.leaving == Some(game) {
            inside.leaving = None;
        }
        if now == GameNow::Closed && inside.it.is_some_and(|it| it.place.game == game) {
            inside.it = None;
        }
        self.tell_games_dialog(cx);
        cx.notify();
    }

    /// The list of games says where yours is.
    pub(super) fn tell_games_dialog(&self, cx: &mut Context<Self>) {
        let inside = self.game_inside.game();
        if let Some(dialog) = self.modal_view::<GamesDialog>(ModalKind::Games) {
            dialog.update(cx, |dialog, cx| dialog.is_inside(inside, cx));
        }
    }

    /// Before each draw: the game loses the keys once they're elsewhere. What lies over the
    /// window has them only meanwhile.
    pub(crate) fn settle_game_inside(&mut self, window: &Window) {
        let game = self.large_game_here().filter(|_| !self.page_open());
        let open = game.is_some_and(|game| self.client.game_now(game) == GameNow::Open);
        let over = self.window_covered() || self.tile_menu.target().is_some();
        let on = self.game_inside.has_keys(window);
        let inside = &mut self.game_inside;
        inside.given &= open && (on || over);
        inside.hears = inside.given && on;
    }

    /// What your game brings to its tile and its menu.
    pub(crate) fn game_brings(&self, bare: Brings) -> Option<Brings> {
        let it = self.game_here()?;
        let in_the_call = self.client.voice_here() == self.channel;
        let now = match self.chat_is() {
            Some(crate::watch_and_talk::Chat::Beside(_)) => ChatPlace::Beside,
            _ => ChatPlace::Below,
        };
        let on = self.client.game_now(it.place.game).is_on();
        Some(Brings {
            kind: Kind::Game,
            name: self.game_name(it.place.game)?,
            shown: match it.stand {
                Stand::Large => Shown::Large,
                Stand::Away | Stand::Out => Shown::Small,
            },
            pops_out: on,
            game: Some(InGame {
                ended: !on,
                // In a call its button and the empty stage have that.
                chat: (!in_the_call).then(|| self.chat_chosen().unwrap_or(now)),
            }),
            ..bare
        })
    }
}

#[cfg(test)]
mod shell_tests;
