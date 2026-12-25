//! Games (`games.v1`, ADR-0021): "Play a game" with the server's list ([`dialog`]), and
//! playing together (`games.together.v1`): the row over the chat that says who plays what
//! there ([`row`]), and its small signs elsewhere ([`signs`]).
//! A game opens in a window of a program of its own, `yapp-game`; YAPP never shows its page.

use std::path::PathBuf;

use gpui::{App, AppContext as _, Context, Global, Window};
use yapp_client_core::{ClientHandle, GameNow, GameStop, GameWindow, OLDEST_MACOS};
use yapp_domain::{ChannelId, GameId};
use yapp_protocol::games::GameDto;

use crate::shell::{ModalKind, Shell};
use dialog::{Dismiss, GamesDialog};
use showing::Showing;

mod dialog;
pub(crate) mod row;
mod showing;
pub(crate) mod signs;
mod words;

/// What the action is called in the palettes and in the call's More.
pub(crate) const LABEL: &str = "Play a game";

/// The game window's file, beside the app.
const PROGRAM: &str = if cfg!(windows) {
    "yapp-game.exe"
} else {
    "yapp-game"
};

/// The game window this app has. Where it isn't set, nothing of games is shown.
struct Games(GameWindow);

impl Global for Games {}

/// Why this app can't play games. Who plays what is shown all the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoGames {
    /// The walls don't hold on this system yet, or there are none.
    System,
    /// This macOS is older than those they held on.
    OldMacos,
}

impl Global for NoGames {}

impl NoGames {
    fn words(self) -> String {
        match self {
            NoGames::System => "Games run on Macs for now".to_owned(),
            NoGames::OldMacos => format!("Games need macOS {OLDEST_MACOS} or newer"),
        }
    }
}

/// Why no game can be played in this app, if that's so.
fn cant_play(cx: &App) -> Option<String> {
    if cx.has_global::<Games>() {
        return None;
    }
    let why = cx.try_global::<NoGames>().map(|why| why.words());
    Some(why.unwrap_or_else(|| "This YAPP came without its games window".to_owned()))
}

/// Whether the walls round a game were attacked on this system and held
/// (apps/game-window/trial).
#[cfg(target_os = "macos")]
fn walls_hold() -> bool {
    let system = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    system.majorVersion >= OLDEST_MACOS
}

/// They're written for Windows, but haven't held there yet. On Linux there are none.
#[cfg(not(target_os = "macos"))]
fn walls_hold() -> bool {
    false
}

/// Offer games from now on, if the game window came with this app.
pub(crate) fn install(data_dir: PathBuf, cx: &mut App) {
    if !walls_hold() {
        cx.set_global(match cfg!(target_os = "macos") {
            true => NoGames::OldMacos,
            false => NoGames::System,
        });
        return;
    }
    let app = std::env::current_exe().ok();
    let program = app.map(|app| app.with_file_name(PROGRAM));
    let Some(program) = program.filter(|p| p.is_file()) else {
        return;
    };
    cx.set_global(Games(GameWindow { program, data_dir }));
}

/// This app has a game window, one that's never there to be started.
#[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
pub(crate) fn pretend_window(cx: &mut App) {
    if !cx.has_global::<Games>() {
        stand_in("/nowhere/yapp-game".into(), "/nowhere".into(), cx);
    }
}

/// Games are played by `program`, which does what their window says it does.
#[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
pub(crate) fn stand_in(program: PathBuf, data_dir: PathBuf, cx: &mut App) {
    cx.set_global(Games(GameWindow { program, data_dir }));
}

/// This system can't play games.
#[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
pub(crate) fn pretend_none(cx: &mut App) {
    if cx.has_global::<Games>() {
        cx.remove_global::<Games>();
    }
    cx.set_global(NoGames::System);
}

/// Whether there's a game to play.
pub(crate) fn offered(client: &ClientHandle, cx: &App) -> bool {
    cx.has_global::<Games>() && client.server_has_games() && !client.games().is_empty()
}

/// Delete what games kept for accounts that aren't here any more: when the app starts, and
/// when one signed out.
pub(crate) fn forget_lost(rt: &crate::job::Jobs, cx: &App) {
    let Some(Games(window)) = cx.try_global::<Games>() else {
        return;
    };
    let window = window.clone();
    rt.spawn(async move {
        if let Err(e) = window.forget_lost().await {
            log::warn!("couldn't look for what games left behind: {e}");
        }
    });
}

/// Why it ended, after its name or alone.
fn why(stop: GameStop) -> String {
    let why = match stop {
        GameStop::Stuck => "Stopped, as it didn't answer any more",
        GameStop::TooBig => "Stopped, as it took too much memory",
        GameStop::TooFull => "Stopped, as it saved too much on this computer",
        GameStop::Crashed => "Stopped by itself",
        GameStop::OldSystem if cfg!(target_os = "macos") => {
            return format!("Games need macOS {OLDEST_MACOS} or newer");
        }
        GameStop::OldSystem => "Games need a newer version of Windows",
        GameStop::NoWebView => {
            "Games need Microsoft's WebView2 Runtime, which isn't on this computer or is too old. \
             Microsoft has it to download"
        }
        GameStop::NotFetched => "Couldn't get it from the server",
        GameStop::NotOpened => "Couldn't open its window",
    };
    why.to_owned()
}

/// That `game` ended without anybody closing it, and why.
fn ended(game: &str, stop: GameStop) -> String {
    let why = why(stop);
    match why.strip_prefix("Stopped") {
        Some(how) => format!("{game} stopped{how}"),
        None => format!("{game}: {why}"),
    }
}

/// Under a game's name: how it goes, or else who made it and what it is.
fn about(game: &GameDto, now: GameNow) -> String {
    match now {
        GameNow::Fetching => "Getting it…".into(),
        GameNow::Opening => "Opening…".into(),
        GameNow::Open => "Open in its own window".into(),
        GameNow::Stopped(stop) => why(stop),
        GameNow::Closed => {
            let keyboard = if game.by_keyboard {
                " · Works by keyboard"
            } else {
                ""
            };
            format!(
                "By {} · {} · {}{keyboard}",
                game.maker, game.version, game.licence
            )
        }
    }
}

impl Shell {
    /// The list of games, to play where you are.
    pub(crate) fn open_games(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.channel.filter(|_| !self.page_open());
        self.open_games_for(here, window, cx);
    }

    /// The list of games, to play in `channel` or by yourself.
    pub(crate) fn open_games_for(
        &mut self,
        channel: Option<ChannelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_games_on(None, channel, window, cx);
    }

    /// The same with `game` chosen.
    fn open_games_on(
        &mut self,
        game: Option<GameId>,
        channel: Option<ChannelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !offered(&self.client, cx) {
            return;
        }
        let showing = channel.map_or(Showing::Unknown, |channel| self.showing_in(channel));
        let shown = (self.client.shown_game()).and_then(|place| self.spot(place.channel));
        let Games(games) = cx.global::<Games>();
        let games = games.clone();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let places = (showing, shown);
        let dialog = cx.new(|cx| GamesDialog::new(rt, client, theme, games, places, game, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, _: &Dismiss, window, cx| {
            this.close_modal(window, cx)
        });
        self.open_modal(ModalKind::Games, dialog, sub, window, cx);
    }

    /// The server's list changed: what this computer has of games that are gone goes.
    pub(crate) fn games_changed(&mut self, cx: &mut Context<Self>) {
        self.redraw_modal(cx);
        let Some(Games(window)) = cx.try_global::<Games>() else {
            return;
        };
        let (client, window) = (self.client.clone(), window.clone());
        self.rt.spawn(async move {
            if let Err(e) = client.forget_gone_games(&window).await {
                log::warn!("couldn't delete what a removed game left: {e}");
            }
        });
    }

    /// How it goes with `game` changed. Its window is there: the list is out of the way when
    /// you come back. It stopped by itself: that's said, in the list or without it.
    pub(crate) fn game_now_changed(&mut self, game: GameId, cx: &mut Context<Self>) {
        let dialog = self.modal_view::<GamesDialog>(ModalKind::Games);
        match (self.client.game_now(game), dialog) {
            (GameNow::Open, Some(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.opened(game, cx))
            }
            (GameNow::Stopped(stop), None) if !self.row_says_it_stopped(game, cx) => {
                if let Some(name) = self.game_name(game) {
                    self.show_toast(ended(&name, stop), None, cx);
                }
            }
            _ => {}
        }
        self.redraw_modal(cx);
    }

    /// The name of `game`, while the server has it.
    fn game_name(&self, game: GameId) -> Option<String> {
        let games = self.client.games();
        let found = games.iter().find(|g| g.id == game)?;
        Some(found.name.to_string())
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod together_tests;
