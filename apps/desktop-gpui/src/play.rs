//! "Try a game" (Settings › Developer): plays a Play box game from a file, alone, without a
//! server (ADR-0019, docs/plans/2026-12-24-play-box.md). In development builds only, and
//! with `YAPP_PLAY_BOX` naming the box's program, `yapp-play`.
//!
//! The game runs in that program. Here is only what it asks to have drawn ([`board`]), and
//! what is YAPP's own: its name, its controls, and how it ended.

mod board;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use tokio::sync::mpsc;
use uuid::Uuid;
use yapp_box_game::link::{Draw, End, MAX_HAPPENED, Open, Table};
use yapp_box_game::package::Package;
use yapp_box_game::pieces::{Game, Note, RULES};
use yapp_client_core::play_box::{BoxNews, Playing};

use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::{outcome, problem};
use board::{Board, BoardEvent};

pub(crate) const LABEL: &str = "Try a game…";

/// The box's program. Where it isn't set, there is nothing to try a game with.
struct PlayBox(PathBuf);

impl Global for PlayBox {}

/// Have games to try from now on, if this was given the box.
pub(crate) fn install(cx: &mut App) {
    if let Some(program) = given().filter(|p| p.is_file()) {
        cx.set_global(PlayBox(program));
    }
}

#[cfg(debug_assertions)]
fn given() -> Option<PathBuf> {
    std::env::var_os("YAPP_PLAY_BOX").map(PathBuf::from)
}

/// A release never starts a program that its environment names.
#[cfg(not(debug_assertions))]
fn given() -> Option<PathBuf> {
    None
}

/// Whether there's something to try a game with. Never in a release: there nothing of this
/// is built in, as everything here is behind it.
pub(crate) fn offered(cx: &App) -> bool {
    cfg!(debug_assertions) && cx.has_global::<PlayBox>()
}

/// The game in the file at `path`, or why it isn't one.
fn load(path: &Path) -> Result<Game, String> {
    let unread = |e: std::io::Error| format!("Couldn't read the file: {e}");
    let size = std::fs::metadata(path).map_err(unread)?.len();
    if size > RULES.max_bytes {
        return Err("This file is larger than a game can be".into());
    }
    let bytes = std::fs::read(path).map_err(unread)?;
    let package = Package::read(bytes, &RULES).map_err(|e| format!("This isn't a game: {e}"))?;
    Game::read(&package).map_err(|e| format!("This isn't a game: {e}"))
}

/// A number nobody can guess, for a game's chance.
fn chance() -> u64 {
    // The second half of one is random but for two bits.
    Uuid::now_v7().as_u64_pair().1
}

/// Why the game called `name` is over.
fn why(name: &str, end: End) -> Option<String> {
    Some(match end {
        End::Closed => return None,
        End::NoWall => "Games can't be played safely on this computer".into(),
        End::NotAGame => format!("{name} isn't a game this YAPP can play"),
        End::NotReady => format!("{name} didn't start"),
        End::Stuck => format!("{name} stopped answering"),
        End::TooMuch => format!("{name} ended: it asked for too much"),
        End::TooBig => format!("{name} ran out of memory"),
        End::Broke => format!("{name} ended: something in it went wrong"),
        End::Crashed => format!("{name} stopped by itself"),
    })
}

impl Shell {
    /// Ask for a game's file and play it.
    pub(crate) fn try_a_game(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !offered(cx) {
            return;
        }
        let picked = crate::file_dialog::one("Play", cx);
        let rt = self.rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await else { return };
            let loaded = rt.spawn_blocking(move || load(&path)).await;
            let game = loaded.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update_in(cx, |this, window, cx| match game {
                Ok(game) => this.open_from_modal(window, cx, |this, window, cx| {
                    this.play_alone(game, window, cx)
                }),
                Err(why) => this.show_toast(why, None, cx),
            });
        })
        .detach();
    }

    fn play_alone(&mut self, game: Game, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PlayBox(program)) = cx.try_global::<PlayBox>() else {
            return;
        };
        let program = program.clone();
        let table = Table {
            name: self.client.user().display_name.clone(),
            dark: crate::appearance::is_dark(window, cx),
            calm: cx.reduce_motion(),
        };
        let (rt, theme) = (self.rt.clone(), self.theme);
        let dialog = cx.new(|cx| PlayDialog::new(rt, theme, program, game, table, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, _: &Dismiss, window, cx| {
            this.close_modal(window, cx)
        });
        self.open_modal(ModalKind::Play, dialog, sub, window, cx);
    }
}

/// How often what a game says aloud can change.
const SAYS_EACH: Duration = Duration::from_secs(1);

/// What the game had said to who can't see it.
#[derive(Default)]
struct Aloud {
    said: Option<SharedString>,
    /// The newest since then, for when [`SAYS_EACH`] is over.
    next: Option<SharedString>,
    rests: Option<Task<()>>,
}

struct Dismiss;

/// How it goes with the game.
enum Now {
    Starting,
    Playing,
    Ended(End),
}

/// One game, played alone. It ends when this is closed.
struct PlayDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    program: PathBuf,
    game: Rc<Game>,
    table: Table,
    now: Now,
    board: Entity<Board>,
    playing: Option<Playing>,
    asked: Instant,
    aloud: Aloud,
    focus: FocusHandle,
    _hearing: Task<()>,
    _sub: Subscription,
}

impl EventEmitter<Dismiss> for PlayDialog {}

impl PlayDialog {
    fn new(
        rt: crate::job::Jobs,
        theme: Theme,
        program: PathBuf,
        game: Game,
        table: Table,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = cx.new(|cx| Board::new(theme, game.note.clone(), window, cx));
        let sub = cx.subscribe(&board, |_, _, _: &BoardEvent, cx| cx.notify());
        let mut dialog = PlayDialog {
            theme,
            rt,
            program,
            game: Rc::new(game),
            table,
            now: Now::Starting,
            board,
            playing: None,
            asked: Instant::now(),
            aloud: Aloud::default(),
            focus: cx.focus_handle(),
            _hearing: Task::ready(()),
            _sub: sub,
        };
        dialog.start(window, cx);
        dialog
    }

    fn name(&self) -> &str {
        self.game.note.name.as_str()
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let game = Open {
            rules: self.game.rules.clone(),
            screen: self.game.screen.clone(),
            ticks: self.game.note.ticks,
            seeds: [chance(), chance()],
            table: self.table.clone(),
        };
        let (tell, mut told) = mpsc::unbounded_channel();
        let program = self.program.clone();
        let playing = Playing::start(&self.rt, program, game, move |news| {
            let _ = tell.send(news);
        });
        self.now = Now::Starting;
        self.aloud = Aloud::default();
        self.playing = Some(playing);
        // What had the keys, "Play again" or the game, goes or waits now.
        self.take_keys_back(window, cx);
        self.board.update(cx, |board, cx| board.clear(cx));
        self._hearing = cx.spawn_in(window, async move |this, cx| {
            while let Some(news) = told.recv().await {
                let heard = this.update_in(cx, |this, window, cx| this.hear(news, window, cx));
                if heard.is_err() {
                    return;
                }
            }
        });
        cx.notify();
    }

    fn hear(&mut self, news: BoxNews, window: &mut Window, cx: &mut Context<Self>) {
        match news {
            BoxNews::Opened => {
                self.now = Now::Playing;
                self.asked = Instant::now();
                // Only from this dialog: in a list opened over it someone may be typing.
                if self.focus.contains_focused(window, cx) {
                    self.give_keys(window, cx);
                }
                self.ask_when_drawn(window, cx);
                cx.notify();
            }
            BoxNews::Picture(picture) => {
                for line in picture.log {
                    log::info!("{} says: {line}", self.name());
                }
                if let Some(aloud) = picture.aloud {
                    self.say(aloud, cx);
                }
                if !picture.changes.is_empty() {
                    let drawn = self
                        .board
                        .update(cx, |board, cx| board.change(picture.changes, cx));
                    match drawn {
                        Ok(0) => {}
                        Ok(left_out) => {
                            log::info!("{}: {left_out} things weren't drawn", self.name());
                        }
                        Err(e) => {
                            log::warn!("{} is ended: {e}", self.name());
                            return self.over(End::TooMuch, window, cx);
                        }
                    }
                }
                self.ask_when_drawn(window, cx);
            }
            BoxNews::Why(lines) => {
                for line in lines {
                    log::warn!("{} ends: {line}", self.name());
                }
            }
            BoxNews::Ended(end) => self.over(end, window, cx),
        }
    }

    /// Dropping what plays it ends the box as well, if it's still there.
    fn over(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        self.now = Now::Ended(end);
        self.playing = None;
        self.take_keys_back(window, cx);
        cx.notify();
    }

    fn give_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.board
            .update(cx, |board, cx| board.take_keys(window, cx));
    }

    /// To the dialog itself, from whatever in it has them. Elsewhere they stay.
    fn take_keys_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
    }

    /// Enter gives the game the keys from the dialog itself, too, as it says there.
    fn key_down(&mut self, press: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &press.keystroke;
        let playing = matches!(self.now, Now::Playing);
        if playing
            && self.focus.is_focused(window)
            && key.key == "enter"
            && !key.modifiers.modified()
        {
            self.give_keys(window, cx);
            cx.stop_propagation();
        }
    }

    /// Have `line` said to who can't see the game, as the game's words.
    fn say(&mut self, line: String, cx: &mut Context<Self>) {
        self.aloud.next = Some(format!("{} says: {line}", self.name()).into());
        if self.aloud.rests.is_none() {
            self.say_next(cx);
        }
    }

    fn say_next(&mut self, cx: &mut Context<Self>) {
        self.aloud.rests = None;
        let Some(next) = self.aloud.next.take() else {
            return;
        };
        self.aloud.said = Some(next);
        self.aloud.rests = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAYS_EACH).await;
            let _ = this.update(cx, |this, cx| this.say_next(cx));
        }));
        cx.notify();
    }

    /// Ask for a picture as the window is about to be drawn. A window nobody sees isn't
    /// drawn, so there the game stands still.
    fn ask_when_drawn(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.ask(cx));
        });
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(playing) = &self.playing else {
            return;
        };
        let passed = self.asked.elapsed().as_millis();
        self.asked = Instant::now();
        let happened = self
            .board
            .update(cx, |board, _| board.happened(MAX_HAPPENED));
        playing.draw(Draw {
            passed: u32::try_from(passed).unwrap_or(u32::MAX),
            happened,
        });
    }
}

impl Focusable for PlayDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What each control's keys are, in words: "Up: ↑ or W".
fn controls(note: &Note) -> String {
    let each = note.controls.iter().map(|control| {
        let keys = control.keys.iter().map(|key| match key.as_str() {
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "space" => "Space".into(),
            other => other.to_uppercase(),
        });
        let keys: Vec<String> = keys.collect();
        format!("{}: {}", control.name, keys.join(" or "))
    });
    each.collect::<Vec<_>>().join(" · ")
}

impl Render for PlayDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let name = self.name().to_owned();
        // As large as fits: a game is always twice 320 by 180.
        let wide = (window.viewport_size().width - px(96.0)).clamp(px(320.0), px(640.0));
        let keys = match self.board.read(cx).has_keys(window) {
            true => "Esc gives the keys back to YAPP".to_owned(),
            false => format!("Enter gives {name} the keys"),
        };
        let ended = match self.now {
            Now::Ended(end) => why(&name, end),
            _ => None,
        };
        form::trap_focus(div().id("play"), &self.focus)
            .role(Role::Dialog)
            .aria_label(name.clone())
            .on_key_down(cx.listener(Self::key_down))
            .p(Theme::space(4))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                name.clone(),
                Some(format!("By {}", self.game.note.maker).into()),
                icon_button("play-close", Icon::Close, "Stop", &t)
                    .aria_label(format!("Stop {name}"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismiss))),
                &t,
            ))
            .child(
                div()
                    .w(wide)
                    .h(wide * (360.0 / 640.0))
                    .child(self.board.clone()),
            )
            .map(|d| match (&self.now, ended) {
                (_, Some(why)) => d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(problem(why, &t))
                        .child(
                            primary_button("play-again", "Play again", true, &t).on_click(
                                cx.listener(|this, _, window, cx| this.start(window, cx)),
                            ),
                        ),
                ),
                (Now::Starting, _) => d.child(outcome(Ok("Starting…"), &t)),
                _ => d
                    .child(
                        div()
                            .id("play-controls")
                            .role(Role::Label)
                            .aria_value(controls(&self.game.note))
                            .text_color(c.muted)
                            .child(controls(&self.game.note)),
                    )
                    .child(div().text_color(c.muted).child(keys))
                    .children(
                        self.aloud
                            .said
                            .clone()
                            .map(|said| outcome(Ok(said), &t).max_w(wide).truncate()),
                    ),
            })
    }
}

#[cfg(test)]
pub(crate) mod tests;
