//! "Play a game…" in the + menu, and `/play` (`games.card.v1`,
//! docs/plans/2026-12-30-play-from-chat.md): one small dialog that asks the people in a channel
//! to a game. It says who sees that you play, as asking opens the game for you and waits there.

use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientHandle, GamePlace};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ClientMessageId, GameId, MessageId, Presence,
    WorkspaceId,
};
use yapp_protocol::games::GameDto;

use super::card_words::for_how_many;
use super::showing::{Showing, Spot};
use super::{Games, Sitting};
use crate::composer::ComposeTarget;
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell, input_colors, modal_top};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;

/// The highest the list gets, what's around it in the dialog, and one game at least.
const LIST_HIGH: f32 = 220.0;
const AROUND: f32 = 300.0;
const LIST_LOW: f32 = 44.0;

/// Whether anybody can join `game`: the server refuses to ask for one that one person plays.
pub(super) fn for_more_than_one(game: &GameDto) -> bool {
    for_how_many(game.places).is_some()
}

/// The game that `typed` after `/play` begins with, by its name or the start of it, and the
/// rest: what to say. Without one, all of it is.
fn game_in<'a>(typed: &'a str, games: &[GameDto]) -> (Option<GameId>, &'a str) {
    let typed = typed.trim();
    let after = |name: &str| {
        let mut rest = typed.char_indices();
        let same = name.chars().all(|c| {
            (rest.next()).is_some_and(|(_, typed)| typed.to_lowercase().eq(c.to_lowercase()))
        });
        let rest = &typed[rest.offset()..];
        let ends = rest.is_empty() || rest.starts_with(char::is_whitespace);
        (same && ends).then_some(rest)
    };
    // The longest: "Chess Night" isn't "Chess" with a word after it.
    let whole = (games.iter())
        .filter_map(|game| Some((game.id, after(game.name.as_str())?)))
        .min_by_key(|(_, rest)| rest.len());
    if let Some((game, rest)) = whole {
        return (Some(game), rest.trim_start());
    }
    let (word, rest) = typed.split_once(char::is_whitespace).unwrap_or((typed, ""));
    let word = word.to_lowercase();
    let begins = |game: &&GameDto| game.name.as_str().to_lowercase().starts_with(&word);
    match games.iter().find(begins).filter(|_| !word.is_empty()) {
        Some(game) => (Some(game.id), rest.trim_start()),
        None => (None, typed),
    }
}

/// What the dialog asks of the window it's over.
#[derive(Clone, Copy, Debug)]
pub(super) enum AskingEvent {
    Dismiss,
    /// They're asked, with this message.
    Asked(GamePlace, MessageId),
}

pub(super) struct AskToPlay {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    spot: Spot,
    community: Option<WorkspaceId>,
    chosen: Option<GameId>,
    /// One for each game and what was said with it, so that asking the same again after an answer
    /// that got lost asks once.
    keys: HashMap<(GameId, String), ClientMessageId>,
    words: Entity<TextInput>,
    /// The game is known already: what's left is to say something, or not.
    named: bool,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    list: Grid,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<AskingEvent> for AskToPlay {}

impl AskToPlay {
    fn new(
        (rt, client, theme): (crate::job::Jobs, ClientHandle, Theme),
        (spot, community): (Spot, Option<WorkspaceId>),
        chosen: Option<GameId>,
        words: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let words = cx.new(|cx| {
            TextInput::new("One before dinner?", colors, cx)
                .multiline(3)
                .with_text(words)
        });
        let subs = vec![
            cx.subscribe(&words, |this, _, _: &Submit, cx| this.ask(cx)),
            cx.subscribe(&words, |_, _, _: &Cancel, cx| cx.emit(AskingEvent::Dismiss)),
            cx.subscribe(&words, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        let scroll = ScrollHandle::new();
        let mut dialog = AskToPlay {
            theme,
            rt,
            client,
            spot,
            community,
            named: chosen.is_some(),
            chosen,
            keys: HashMap::new(),
            words,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            list: Grid::new(scroll.clone(), cx),
            scroll,
            _subs: subs,
            _task: None,
        };
        let games = dialog.games();
        dialog.chosen = chosen.or(games.first().map(|game| game.id));
        dialog.named |= games.len() == 1;
        if let Some(ix) = games.iter().position(|g| Some(g.id) == dialog.chosen) {
            dialog.scroll.scroll_to_item(ix);
        }
        dialog
    }

    /// The games people can be asked to here.
    fn games(&self) -> Vec<GameDto> {
        let games = self.client.games_in(self.community);
        (games.iter().filter(|g| for_more_than_one(g)))
            .cloned()
            .collect()
    }

    /// The chosen game. None once that one went: which else is yours to say.
    fn chosen(&self) -> Option<GameDto> {
        let mut games = self.games().into_iter();
        games.find(|game| Some(game.id) == self.chosen)
    }

    /// What asking to `game` with `words` is known by: the same as long as both are.
    pub(super) fn key(&mut self, game: GameId, words: &str) -> ClientMessageId {
        let asks = self.keys.entry((game, words.to_owned()));
        *asks.or_insert_with(ClientMessageId::new)
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(game) = self.chosen().filter(|_| !self.busy) else {
            return;
        };
        let place = GamePlace {
            game: game.id,
            channel: self.spot.channel,
        };
        let words = self.words.read(cx).text().trim().to_owned();
        let key = self.key(game.id, &words);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move {
            (client.ask_to_play(place.channel, key, place.game, &words)).await
        });
        (self.busy, self.error) = (true, None);
        self._task = Some(cx.spawn(async move |this, cx| {
            let asked = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let failed = match asked {
                    Ok(Ok(message)) => return cx.emit(AskingEvent::Asked(place, message)),
                    Ok(Err(e)) => errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                this.error = Some(errors::sentence(&failed));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// In the list the arrows choose and Enter asks, as in the list of games.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) && !self.list.has_keys(window) {
            return;
        }
        match e.keystroke.key.as_str() {
            "enter" if !e.is_held => self.ask(cx),
            "up" => self.go(Step::Up, window, cx),
            "down" => self.go(Step::Down, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn list_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            // It's one column, and a row of choices goes on sideways too.
            GridKey::Go(Step::Right) => self.go(Step::Down, window, cx),
            GridKey::Go(Step::Left) => self.go(Step::Up, window, cx),
            GridKey::Go(step) => self.go(*step, window, cx),
            // It's chosen already. Enter is the dialog's.
            GridKey::Pick => cx.propagate(),
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.list.enter(window, cx)
            && let Went::To(ix) = self.list.step(step)
        {
            self.chosen = self.games().get(ix).map(|g| g.id);
        }
        cx.notify();
    }

    fn render_game(
        &self,
        ix: usize,
        game: &GameDto,
        chosen: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (id, name) = (game.id, SharedString::from(game.name.to_string()));
        let many = for_how_many(game.places).unwrap_or_default();
        let row = div()
            .id(("ask-game", ix))
            .debug_selector(|| format!("ask-game-{name}"))
            .role(Role::RadioButton)
            .aria_label(format!("{name}, {}", many.to_lowercase()))
            .aria_toggled(chosen.into())
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(if chosen { c.accent } else { c.bg })
            .when(chosen, |d| d.bg(c.selected))
            .hover(|s| s.bg(c.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.chosen = Some(id);
                this.list.light(ix);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(div().flex_none().text_color(c.muted).child(many));
        self.list.cell(ix, row, window, &t).into_any_element()
    }
}

impl Focusable for AskToPlay {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.named {
            true => self.words.focus_handle(cx),
            false => self.focus.clone(),
        }
    }
}

impl Render for AskToPlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let games = self.games();
        let chosen = self.chosen().map(|game| game.id);
        self.list.holds(games.len());
        if let Some(ix) = games.iter().position(|g| Some(g.id) == chosen) {
            self.list.light(ix);
        }
        let rows: Vec<_> = (games.iter().enumerate())
            .map(|(ix, game)| self.render_game(ix, game, Some(game.id) == chosen, window, cx))
            .collect();
        let invisible = self.client.my_presence() == Presence::Invisible;
        let who_sees = format!(
            "{} The game opens for you, and others can join for an hour.",
            self.spot.who_sees(invisible)
        );
        let title: SharedString = self.spot.ask_title().into();
        let does = if self.busy { "Asking…" } else { "Ask" };
        let room = window.viewport_size().height - modal_top(window) - px(AROUND);
        form::trap_focus(div().id("ask-to-play"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .debug_selector(|| "ask-to-play".to_owned())
            .on_key_down(cx.listener(Self::key_down))
            .w(px(400.0))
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
                title,
                None,
                icon_button("ask-to-play-close", Icon::Close, "Close (Esc)", &t)
                    .focusable()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AskingEvent::Dismiss))),
                &t,
            ))
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(c.muted)
                        .child("There are no games here any more."),
                )
            })
            .child(
                self.list
                    .frame(
                        div().id("ask-to-play-games").aria_label("Games"),
                        window,
                        cx.listener(Self::list_key),
                    )
                    .role(Role::RadioGroup)
                    .max_h(room.clamp(px(LIST_LOW), px(LIST_HIGH)))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows)
                    .scrolls_with(&self.scroll, &t),
            )
            .child(form::field(
                "Add a message (optional)",
                &self.words,
                &t,
                window,
                cx,
            ))
            .child(
                div()
                    .id("ask-to-play-who-sees")
                    .role(Role::Status)
                    .aria_label(who_sees.clone())
                    .text_color(c.muted)
                    .child(who_sees),
            )
            .children(self.error.clone().map(|e| problem(e, &t)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        secondary_button("ask-to-play-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AskingEvent::Dismiss))),
                    )
                    .child(
                        primary_button("ask-to-play-ask", does, chosen.is_some() && !self.busy, &t)
                            .debug_selector(|| "ask-to-play-ask".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.ask(cx))),
                    ),
            )
    }
}

impl Shell {
    /// Whether people can be asked to a game where `target` writes: the open channel, not a
    /// thread.
    pub(crate) fn may_ask_to_play_in(&self, target: ComposeTarget, cx: &App) -> bool {
        target == ComposeTarget::Channel
            && (self.channel).is_some_and(|channel| self.may_ask_to_play_at(channel, cx))
    }

    /// Whether you may ask the people in `channel` to a game: a community's, where you may write
    /// and play, on a server that has it, with a game this computer can play.
    pub(super) fn may_ask_to_play_at(&self, channel: ChannelId, cx: &App) -> bool {
        !self.fixture
            && cx.has_global::<Games>()
            && self.client.server_has_games()
            && self.client.server_has_play_cards()
            && self.channel_summary(channel).is_some_and(|c| {
                matches!(c.medium, ChannelMedium::Text | ChannelMedium::Voice)
                    && matches!(c.kind, ChannelKind::Public | ChannelKind::Private)
            })
            && self.client.room(channel).is_none()
            && matches!(self.showing_in(channel), Showing::In(_))
            && (self.client.games_in(self.workspace_of(channel)).iter()).any(for_more_than_one)
    }

    /// The dialog that asks the people in the open channel, `typed` after `/play`.
    pub(crate) fn ask_to_play(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let games = self.client.games_in(self.workspace_of(channel));
        let games: Vec<_> = (games.iter().filter(|g| for_more_than_one(g)))
            .cloned()
            .collect();
        let (game, words) = game_in(typed, &games);
        self.open_asking(channel, game, words.to_owned(), window, cx);
    }

    /// The same for `channel`, with `game` chosen and `words` to say.
    pub(super) fn open_asking(
        &mut self,
        channel: ChannelId,
        game: Option<GameId>,
        words: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_ask_to_play_at(channel, cx) {
            return;
        }
        let Some(spot) = self.spot(channel) else {
            return;
        };
        let there = (spot, self.workspace_of(channel));
        let kept = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| AskToPlay::new(kept, there, game, words, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let AskingEvent::Asked(place, message) = *event {
                this.wait_at_the_board(place, message, window, cx);
            }
        });
        self.open_modal(ModalKind::AskToPlay, dialog, sub, window, cx);
    }

    /// You asked people to `place`'s game with `message`: sit down and wait for them. Not if you
    /// sit at it there already, or play something else: then Play on the message is yours to
    /// press.
    pub(super) fn wait_at_the_board(
        &mut self,
        place: GamePlace,
        message: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let playing = (self.client.shown_game()).filter(|p| self.client.game_now(p.game).is_on());
        match playing {
            Some(there) if there == place => {}
            Some(_) => {
                let said = "They're asked. Press Play on your message once you're ready.";
                self.show_toast(said, None, cx);
            }
            // Who sees it was said before you asked.
            None => {
                let card = Some(message);
                self.play_in_channel(Sitting { place, card }, window, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::shell_tests::game;
    use super::*;

    #[test]
    fn whats_typed_after_play_names_the_game_and_the_rest_is_said() {
        let games = ["Chess", "Chess Night", "2048"].map(game);
        let read = |typed| {
            let (found, rest) = game_in(typed, &games);
            let name = found.and_then(|id| games.iter().find(|g| g.id == id));
            (name.map(|g| g.name.to_string()), rest)
        };
        let is = |name: &str| Some(name.to_owned());
        assert_eq!(read(""), (None, ""));
        assert_eq!(read(" chess "), (is("Chess"), ""));
        assert_eq!(read("ch"), (is("Chess"), ""));
        assert_eq!(read("ch one more?"), (is("Chess"), "one more?"));
        assert_eq!(read("CHESS night  @bo?"), (is("Chess Night"), "@bo?"));
        assert_eq!(read("2048 go"), (is("2048"), "go"));
        assert_eq!(read("Chessboard?"), (None, "Chessboard?"));
        assert_eq!(read("who plays?"), (None, "who plays?"));
        assert_eq!(read("é"), (None, "é"));
    }
}
