//! Games (`games.v1`, ADR-0021): "Play a game" with the server's list ([`dialog`]), and
//! playing together (`games.together.v1`): the row over the chat that says who plays what
//! there ([`row`]), and its small signs elsewhere ([`signs`]). Asking people to a game
//! (`games.card.v1`): the dialog ([`asking`]) and the card on the message ([`cards`]).
//! A game opens in a window of a program of its own, `yapp-game`; YAPP never runs its page. On a
//! Mac that program's picture can come into a place inside YAPP ([`inside`]), which only
//! developers switch on so far.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, AppContext as _, Context, Global, Window};
use tokio::sync::watch;
use yapp_client_core::games_held::{System, Word};
use yapp_client_core::updater::this_build_source;
use yapp_client_core::{
    ClientHandle, GameNow, GamePlace, GameStop, GameWindow, GamesWord, MayOpen, OLDEST_MACOS,
};
use yapp_domain::{ChannelId, GameId, MessageId, WorkspaceId};
use yapp_protocol::games::GameDto;

use crate::shell::{ModalKind, Shell};
use dialog::{Asks, GamesDialog};
use showing::Showing;

mod asking;
mod card_words;
pub(crate) mod cards;
mod dialog;
pub(crate) mod inside;
pub(crate) mod knowing;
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

/// A game to play in a channel, where others see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sitting {
    place: GamePlace,
    /// Play was pressed on this message: at the table it leads to.
    card: Option<MessageId>,
}

impl From<GamePlace> for Sitting {
    fn from(place: GamePlace) -> Sitting {
        Sitting { place, card: None }
    }
}

/// Said wherever a game would open while games are turned off, by [`ClientError::GamesOff`] too.
const OFF: &str = "Games are turned off for now. They come back by themselves";

/// Whether `game` is played only at a table: its program sits there, and by yourself there's none.
fn needs_table(game: &GameDto) -> bool {
    game.program.is_some()
}

/// The game window this app has. Where it isn't set, nothing of games is shown.
struct Games(GameWindow);

impl Global for Games {}

/// Why this app can't play games. Who plays what is shown all the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoGames {
    /// The walls don't hold on this system yet, or there are none.
    #[cfg_attr(
        all(
            target_os = "macos",
            not(any(test, all(debug_assertions, feature = "drawing-bench")))
        ),
        expect(
            dead_code,
            reason = "a Mac has walls, and only `pretend_none` says it hasn't"
        )
    )]
    System,
    /// This macOS is older than those they held on.
    #[cfg_attr(
        not(any(target_os = "macos", test)),
        expect(dead_code, reason = "only a Mac")
    )]
    OldMacos,
    /// Our server hasn't said that they hold in any web view of this system's, or not for a while.
    Waits,
    /// Our server turned games off on this system.
    Off,
}

impl Global for NoGames {}

impl NoGames {
    fn words(self) -> String {
        match self {
            NoGames::System if ON_WINDOWS => "Games run on Macs and Windows for now".to_owned(),
            NoGames::System => "Games run on Macs for now".to_owned(),
            NoGames::OldMacos => format!("Games need macOS {OLDEST_MACOS} or newer"),
            NoGames::Waits => {
                "Games are being tried with this version of Windows. They come by themselves"
                    .to_owned()
            }
            NoGames::Off => OFF.to_owned(),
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

/// Whether this app has games on Windows at all. With this, our server says in which web views
/// (ADR-0021, "When a system gets games"); without it, nothing it says turns them on.
const ON_WINDOWS: bool = true;

/// The system, if games are built in for it. On Linux there are no walls.
fn built_in() -> Result<System, NoGames> {
    #[cfg(target_os = "macos")]
    {
        let system = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
        match system.majorVersion >= OLDEST_MACOS {
            true => Ok(System::Macos),
            false => Err(NoGames::OldMacos),
        }
    }
    #[cfg(not(target_os = "macos"))]
    match cfg!(windows) && ON_WINDOWS {
        true => Ok(System::Windows),
        false => Err(NoGames::System),
    }
}

/// The web views a game may open in, at `now`, as far as our server has said a `word` of it. A
/// Mac's comes with the system and is tried before: there only "off" counts.
fn allowed(system: System, word: Option<&Word>, now: Duration) -> Result<Vec<u32>, NoGames> {
    if word.is_some_and(|word| word.is_off(system)) {
        return Err(NoGames::Off);
    }
    match (system, word.map_or(&[][..], |word| word.held(now))) {
        (System::Macos, _) => Ok(Vec::new()),
        (System::Windows, []) => Err(NoGames::Waits),
        (System::Windows, held) => Ok(held.to_vec()),
    }
}

/// Offer games from now on, if the game window came with this app and they're safe here.
pub(crate) fn install(rt: &crate::job::Jobs, data_dir: PathBuf, cx: &mut App) {
    let system = match built_in() {
        Ok(system) => system,
        Err(why) => return cx.set_global(why),
    };
    let app = std::env::current_exe().ok();
    let program = app.map(|app| app.with_file_name(PROGRAM));
    let Some(program) = program.filter(|p| p.is_file()) else {
        return;
    };
    let window = GameWindow {
        program,
        data_dir: data_dir.clone(),
        may_open: MayOpen::default(),
    };
    let file = data_dir.join("games-word.json");
    // What's off is off from the first moment, not only once somebody has answered.
    heard(system, &window, GamesWord::kept(&file).as_ref(), cx);
    let Some(Ok((source, keys))) = this_build_source() else {
        return;
    };
    let host = crate::updates::asking(source, keys);
    let (say, mut words) = watch::channel(None);
    rt.spawn(async move {
        match GamesWord::open(host, file).await {
            Ok(word) => word.follow(say).await,
            Err(e) => log::warn!("can't ask where games may be played: {e}"),
        }
    });
    cx.spawn(async move |cx| {
        while words.changed().await.is_ok() {
            let word = words.borrow_and_update().clone();
            cx.update(|cx| heard(system, &window, word.as_ref(), cx));
        }
    })
    .detach();
}

/// Offers games or takes them away, by what our server said last. One that's open stays open.
fn heard(system: System, window: &GameWindow, word: Option<&Word>, cx: &mut App) {
    // A clock from before 1970 is no time at which any word counts.
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    match allowed(system, word, now.unwrap_or_default()) {
        Ok(web_views) => {
            window.may_open.turn_on(web_views);
            cx.set_global(Games(window.clone()));
        }
        Err(why) => {
            match why {
                NoGames::Off => window.may_open.turn_off(),
                // Its window says so itself: it opens in none.
                _ => window.may_open.turn_on(Vec::new()),
            }
            if cx.has_global::<Games>() {
                cx.remove_global::<Games>();
            }
            cx.set_global(why);
        }
    }
    cx.refresh_windows();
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
    cx.set_global(Games(GameWindow {
        program,
        data_dir,
        may_open: MayOpen::default(),
    }));
}

/// Games stand inside YAPP, with a stand-in for their picture.
#[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
pub(crate) fn pretend_inside(cx: &mut App) {
    pretend_window(cx);
    cx.set_global(inside::Offered(inside::Shows::StandIn));
}

/// Whether games can be inside YAPP here, so that there's a switch that keeps them out.
pub(crate) fn can_be_inside(cx: &App) -> bool {
    inside::real::can_be(cx)
}

/// They do, with the picture of their own program, as on a Mac.
#[cfg(test)]
pub(crate) fn pretend_real_inside(cx: &mut App) {
    pretend_window(cx);
    cx.set_global(inside::Offered(inside::Shows::Real));
}

/// They don't, as on Windows.
#[cfg(test)]
pub(crate) fn pretend_not_inside(cx: &mut App) {
    cx.remove_global::<inside::Offered>();
}

/// This system can't play games.
#[cfg(any(test, all(debug_assertions, feature = "drawing-bench")))]
pub(crate) fn pretend_none(cx: &mut App) {
    if cx.has_global::<Games>() {
        cx.remove_global::<Games>();
    }
    cx.set_global(NoGames::System);
}

/// Whether there's a game to play in `community`, or in a conversation for `None`.
pub(crate) fn offered(client: &ClientHandle, community: Option<WorkspaceId>, cx: &App) -> bool {
    cx.has_global::<Games>() && client.server_has_games() && !client.games_in(community).is_empty()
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
            "Games need Microsoft's WebView2 Runtime, which isn't on this computer. \
             Microsoft has it to download"
        }
        GameStop::OldWebView => {
            "Games need a newer WebView2 Runtime, the part of Windows that shows web pages. \
             It updates itself after a restart, or get the newest from Microsoft"
        }
        GameStop::Untried => {
            "Games haven't been tried with this computer's newest web view yet. \
             They come back by themselves"
        }
        GameStop::TurnedOff => OFF,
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
        let community = channel.and_then(|channel| self.workspace_of(channel));
        if !offered(&self.client, community, cx) {
            return;
        }
        let showing = channel.map_or(Showing::Unknown, |channel| self.showing_in(channel));
        let shown = (self.client.shown_game()).and_then(|place| self.spot(place.channel));
        let Games(games) = cx.global::<Games>();
        let games = games.clone();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let places = (showing, shown, community);
        let asks = channel.is_some_and(|channel| self.may_ask_to_play_at(channel, cx));
        let dialog =
            cx.new(|cx| GamesDialog::new(rt, client, theme, games, places, game, cx).may_ask(asks));
        let sub = cx.subscribe_in(&dialog, window, |this, _, asks: &Asks, window, cx| {
            this.games_dialog_asks(*asks, window, cx)
        });
        self.open_modal(ModalKind::Games, dialog, sub, window, cx);
        self.tell_games_dialog(cx);
    }

    fn games_dialog_asks(&mut self, asks: Asks, window: &mut Window, cx: &mut Context<Self>) {
        match asks {
            Asks::Dismiss => self.close_modal(window, cx),
            Asks::PlayIn(place) => self.play_in_channel(place, window, cx),
            Asks::AskPeople(place) => {
                self.open_asking(place.channel, Some(place.game), String::new(), window, cx)
            }
            Asks::Began(game, channel) => {
                // By yourself, it stands where you are.
                let channel = channel.or(self.channel.filter(|_| !self.page_open()));
                if let Some(channel) = channel {
                    self.game_begins(GamePlace { game, channel }, cx);
                }
            }
            Asks::Refused(game) => self.game_refused(game),
            Asks::Show(game) => {
                if self.game_inside.game() == Some(game) {
                    self.close_modal(window, cx);
                }
                self.show_game(game, window, cx);
            }
        }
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
        self.game_inside_changed(game, cx);
        let dialog = self.modal_view::<GamesDialog>(ModalKind::Games);
        match (self.client.game_now(game), dialog) {
            (GameNow::Open, Some(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.opened(game, cx))
            }
            (GameNow::Stopped(stop), None)
                if !self.its_place_says_it(game) && !self.row_says_it_stopped(game) =>
            {
                if let Some(name) = self.game_name(game) {
                    self.show_toast(ended(&name, stop), None, cx);
                }
            }
            _ => {}
        }
        self.redraw_modal(cx);
    }

    /// The name of `game`, while the server has it.
    pub(super) fn game_name(&self, game: GameId) -> Option<String> {
        let games = self.client.games();
        let found = games.iter().find(|g| g.id == game)?;
        Some(found.name.to_string())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::errors;

    /// The list says a refusal of the client's, the rest what's here.
    #[test]
    fn off_is_said_in_the_same_words_everywhere() {
        let refused = errors::user_message(&yapp_client_core::ClientError::GamesOff, "");
        assert_eq!(refused, errors::sentence(OFF));
        assert_eq!(why(GameStop::TurnedOff), OFF);
    }

    /// A list that's open and a game that goes on have a copy of the window from before.
    #[gpui::test]
    fn a_new_word_reaches_the_windows_handed_out_before(cx: &mut gpui::TestAppContext) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let window = GameWindow {
            program: "/nowhere/yapp-game".into(),
            data_dir: "/nowhere".into(),
            may_open: MayOpen::default(),
        };
        let copy = window.clone();
        let hears = |off, held| {
            cx.update(|cx| {
                heard(System::Windows, &window, Some(&word_of(now, off, held)), cx);
                copy.may_open.web_views()
            })
        };
        for (off, held, may) in [
            ("", "158,159", Some(vec![158, 159])),
            ("", "159", Some(vec![159])),
            (r#""windows""#, "159", None),
            ("", "", Some(vec![])),
            ("", "159", Some(vec![159])),
        ] {
            assert_eq!(hears(off, held), may, "{off} {held}");
        }
    }

    const NOW: Duration = Duration::from_secs(1_800_000_000);

    fn word(off: &str, held: &str) -> Word {
        word_of(NOW, off, held)
    }

    fn word_of(made: Duration, off: &str, held: &str) -> Word {
        let walls = yapp_client_core::games_held::WALLS;
        let made = made.as_secs();
        let text =
            format!(r#"{{"v":1,"made":{made},"off":[{off}],"windows":{{"{walls}":[{held}]}}}}"#);
        Word::read(text.as_bytes()).unwrap()
    }

    #[test]
    fn windows_has_games_only_where_our_server_says_so() {
        let on = word("", "158,159");
        let windows = |word: Option<&Word>, now| allowed(System::Windows, word, now);
        assert_eq!(windows(Some(&on), NOW), Ok(vec![158, 159]));
        assert_eq!(windows(None, NOW), Err(NoGames::Waits));
        assert_eq!(windows(Some(&word("", "")), NOW), Err(NoGames::Waits));
        let later = NOW + Duration::from_secs(8 * 24 * 60 * 60);
        assert_eq!(windows(Some(&on), later), Err(NoGames::Waits));
        let off = word(r#""windows""#, "159");
        assert_eq!(windows(Some(&off), NOW), Err(NoGames::Off));
    }

    #[test]
    fn a_mac_has_them_until_they_are_turned_off_there() {
        let mac = |word: Option<&Word>| allowed(System::Macos, word, NOW);
        assert_eq!(mac(None), Ok(vec![]));
        assert_eq!(mac(Some(&word(r#""windows""#, ""))), Ok(vec![]));
        assert_eq!(mac(Some(&word(r#""macos""#, "159"))), Err(NoGames::Off));
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod together_tests;

#[cfg(test)]
mod cards_tests;
