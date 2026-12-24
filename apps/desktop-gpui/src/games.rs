//! "Play a game" (`games.v1`, ADR-0021): the server's games, and Play, Show and Stop for each.
//! A game opens in a window of a program of its own, `yapp-game`; YAPP never shows its page.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::{ClientError, ClientHandle, GameNow, GameStop, GameWindow, OLDEST_MACOS};
use yapp_domain::GameId;
use yapp_protocol::games::GameDto;

use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;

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

/// Whether the walls round a game were attacked on this system and held (the window's
/// trial/run.py).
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
        return;
    }
    let beside = || Some(std::env::current_exe().ok()?.with_file_name(PROGRAM));
    let Some(program) = being_built().or_else(beside).filter(|p| p.is_file()) else {
        return;
    };
    cx.set_global(Games(GameWindow { program, data_dir }));
}

/// The window's program somewhere else, for trying one that's being built.
fn being_built() -> Option<PathBuf> {
    match cfg!(debug_assertions) {
        true => std::env::var_os("YAPP_GAME_WINDOW").map(PathBuf::from),
        false => None,
    }
}

/// Whether there's a game to play.
pub(crate) fn offered(client: &ClientHandle, cx: &App) -> bool {
    cx.has_global::<Games>() && client.server_has_games() && !client.games().is_empty()
}

/// Delete what games kept for accounts that aren't here any more: when the app starts, and
/// when one signed out.
pub(crate) fn forget_lost(rt: &tokio::runtime::Handle, cx: &App) {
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
    pub(crate) fn open_games(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !offered(&self.client, cx) {
            return;
        }
        let Games(games) = cx.global::<Games>();
        let games = games.clone();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| GamesDialog::new(rt, client, theme, games, cx));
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
            (GameNow::Open, Some(dialog)) => dialog.update(cx, |dialog, cx| {
                if dialog.pressed == Some(game) {
                    cx.emit(Dismiss);
                }
            }),
            (GameNow::Stopped(stop), None) => {
                let games = self.client.games();
                if let Some(game) = games.iter().find(|g| g.id == game) {
                    self.show_toast(format!("{}: {}", game.name, why(stop)), None, cx);
                }
            }
            _ => {}
        }
        self.redraw_modal(cx);
    }
}

struct Dismiss;

/// The server's games.
struct GamesDialog {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    window: GameWindow,
    /// The game Play was pressed for here: once it's open the list has done its work.
    pressed: Option<GameId>,
    error: Option<String>,
    focus: FocusHandle,
    _look: Task<()>,
}

impl EventEmitter<Dismiss> for GamesDialog {}

impl GamesDialog {
    fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: GameWindow,
        cx: &mut Context<Self>,
    ) -> Self {
        let asked = client.clone();
        // What's known is shown meanwhile, and stays if this fails.
        let job = rt.spawn(async move { asked.fetch_games().await });
        let look = cx.spawn(async move |_, _| {
            if let Ok(Err(e)) = job.await {
                log::debug!("couldn't look for new games: {e}");
            }
        });
        GamesDialog {
            theme,
            rt,
            client,
            window,
            pressed: None,
            error: None,
            focus: cx.focus_handle(),
            _look: look,
        }
    }

    /// The game's first button: Play, or Show while it's open.
    fn play(&mut self, game: GameId, cx: &mut Context<Self>) {
        self.pressed = Some(game);
        let (client, window) = (self.client.clone(), self.window.clone());
        self.run(async move { client.play_game(game, window).await }, cx);
    }

    /// Do `job`, and say it here if it fails.
    fn run(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let job = self.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                this.error = Some(errors::sentence(&failed));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The way out for a game that saved too much: it would only stop again.
    fn forget_saves(&mut self, game: GameId, cx: &mut Context<Self>) {
        let (client, window) = (self.client.clone(), self.window.clone());
        self.run(async move { client.forget_saves(game, &window).await }, cx);
    }

    fn render_game(&self, ix: usize, game: &GameDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let now = self.client.game_now(game.id);
        let (id, name) = (game.id, &game.name);
        let press = match now {
            GameNow::Closed => "Play",
            GameNow::Stopped(_) => "Play again",
            GameNow::Fetching | GameNow::Opening | GameNow::Open => "Show",
        };
        let about = about(game, now);
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name.to_string()),
                    )
                    .child(
                        div()
                            .id(("game-about", ix))
                            .role(Role::Status)
                            .aria_label(format!("{name}: {about}"))
                            .text_color(t.colors.muted)
                            .child(about),
                    ),
            )
            .when(now.is_on(), |row| {
                row.child(
                    secondary_button(("game-stop", ix), "Stop", &t)
                        .aria_label(format!("Stop {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.client.stop_game(id);
                            cx.notify();
                        })),
                )
            })
            .when(now == GameNow::Stopped(GameStop::TooFull), |row| {
                row.child(
                    secondary_button(("game-forget", ix), "Delete saves", &t)
                        .aria_label(format!("Delete what {name} saved"))
                        .on_click(cx.listener(move |this, _, _, cx| this.forget_saves(id, cx))),
                )
            })
            .child(
                primary_button(("game-play", ix), press, true, &t)
                    .aria_label(format!("{press} {name}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.play(id, cx))),
            )
            .into_any_element()
    }
}

impl Focusable for GamesDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GamesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let games = self.client.games();
        let rows: Vec<_> = (games.iter().enumerate())
            .map(|(ix, game)| self.render_game(ix, game, cx))
            .collect();
        form::trap_focus(div().id("games"), &self.focus)
            .role(Role::Dialog)
            .aria_label(LABEL)
            .w(px(440.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                LABEL,
                Some(
                    "It opens in its own window, without internet. What it saves stays on this \
                     computer."
                        .into(),
                ),
                icon_button("games-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismiss))),
                &t,
            ))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(c.muted)
                        .child("There are no games here any more."),
                )
            })
            .child(
                div()
                    .id("games-list")
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;
