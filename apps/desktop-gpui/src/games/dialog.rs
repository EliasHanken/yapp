//! "Play a game": the server's games to choose from with the arrows, and below them what can
//! be done with the chosen one. Before you press, it says who will see that you play.

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::game_inside::Place;
use yapp_client_core::{
    ClientError, ClientHandle, GameList, GameNow, GamePlace, GameStop, GameWindow,
};
use yapp_domain::{ChannelId, GameId, Presence, WorkspaceId};
use yapp_protocol::games::GameDto;

use super::showing::{Showing, Spot};
use super::{LABEL, about};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::MODAL_TOP;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::grid::{Grid, GridKey, Step, Went};
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;

/// The highest the list gets, and what's around it in the dialog.
const LIST_HIGH: f32 = 320.0;
const AROUND: f32 = 244.0;
/// How much more is said of a game with a program, where there's room for that.
const LONGER: f32 = 60.0;
/// Nobody is at its table yet.
const WAITS: &str = "You wait there for somebody.";
/// One game, at least.
const LIST_LOW: f32 = 56.0;

/// What the list asks of the window it's over.
#[derive(Clone, Copy, Debug)]
pub(super) enum Asks {
    Dismiss,
    /// You may have to say first who you are to the game's program: [`GamesDialog::play_in`]
    /// comes after that.
    PlayIn(GamePlace),
    /// Ask the people there to play it.
    AskPeople(GamePlace),
    /// This game was started, to be seen in that channel or by nobody else.
    Began(GameId, Option<ChannelId>),
    /// It doesn't start: the server or this app refused.
    Refused(GameId),
    /// Bring it to the front.
    Show(GameId),
}

/// What can be done with the chosen game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Play it, and nobody sees it.
    JustMe,
    /// Ask the people there to it, with a message.
    AskIn(ChannelId),
    /// Play it where others see it.
    PlayIn(ChannelId),
    Show,
    Stop,
    /// It goes on, and nobody sees it any more.
    KeepToMyself,
    DeleteSaves,
}

/// The buttons under the list, the last one the main one. A game that `needs_table` can't be
/// played by yourself, or kept to yourself.
fn acts(now: GameNow, showing: &Showing, seen: bool, needs_table: bool) -> Vec<Act> {
    let play_in = match showing {
        Showing::In(spot) => Some(Act::PlayIn(spot.channel)),
        Showing::Unknown | Showing::Not(_) => None,
    };
    if now.is_on() {
        let keep = (seen && !needs_table).then_some(Act::KeepToMyself);
        // Open without a table it has nobody to talk to.
        let play_in = play_in.filter(|_| needs_table && !seen);
        return (keep.into_iter())
            .chain([Act::Stop, Act::Show])
            .chain(play_in)
            .collect();
    }
    // It would only stop again.
    let full = now == GameNow::Stopped(GameStop::TooFull);
    (full.then_some(Act::DeleteSaves).into_iter())
        .chain((!needs_table).then_some(Act::JustMe))
        .chain(play_in)
        .collect()
}

/// How the chosen game opens, `inside` YAPP or not, and where what it saves is.
pub(super) fn opens_how(has_program: bool, inside: bool, low: bool) -> String {
    let opens = match inside {
        true => "It opens beside the chat",
        false => "It opens in its own window",
    };
    let rest = match has_program {
        true if low => {
            ". What it saves stays here. If it knows you, its program also keeps things for you."
        }
        true => {
            ", without internet. What it saves stays on this computer. If it knows you, its \
             program also keeps things for you, and they're there on your other computers."
        }
        false => ", without internet. What it saves stays on this computer.",
    };
    format!("{opens}{rest}")
}

/// The server's games.
pub(super) struct GamesDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    window: GameWindow,
    /// Whether a game started here can be seen where you are.
    showing: Showing,
    /// Where the game you're seen playing was shown as this opened.
    shown: Option<Spot>,
    /// The community it was opened in: some games are only in those that added them.
    community: Option<WorkspaceId>,
    chosen: Option<GameId>,
    /// The game that was started here: once it's open the list has done its work.
    pressed: Option<GameId>,
    error: Option<String>,
    /// The game that is in YAPP's own window.
    inside: Option<GameId>,
    /// Where a game started here goes in it, unless it gets a window of its own.
    place: Option<Place>,
    /// People can be asked to a game where you are, with a message.
    may_ask: bool,
    focus: FocusHandle,
    list: Grid,
    scroll: ScrollHandle,
    _look: Task<()>,
}

impl EventEmitter<Asks> for GamesDialog {}

impl GamesDialog {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        window: GameWindow,
        (showing, shown, community): (Showing, Option<Spot>, Option<WorkspaceId>),
        chosen: Option<GameId>,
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
        let scroll = ScrollHandle::new();
        let at = (client.games_in(community).iter()).position(|g| Some(g.id) == chosen);
        if let Some(ix) = at {
            scroll.scroll_to_item(ix);
        }
        GamesDialog {
            theme,
            rt,
            client,
            window,
            showing,
            shown,
            community,
            chosen,
            pressed: None,
            error: None,
            inside: None,
            place: None,
            may_ask: false,
            focus: cx.focus_handle(),
            list: Grid::new(scroll.clone(), cx),
            scroll,
            _look: look,
        }
    }

    /// Whether people can be asked to a game with a message, where you are.
    pub fn may_ask(mut self, may: bool) -> Self {
        self.may_ask = may;
        self
    }

    /// The window of `game` is there.
    pub fn opened(&mut self, game: GameId, cx: &mut Context<Self>) {
        if self.pressed == Some(game) {
            cx.emit(Asks::Dismiss);
        }
    }

    /// The games to choose from here.
    fn games(&self) -> GameList {
        self.client.games_in(self.community)
    }

    /// `game` is in YAPP's own window, and no other; the next one gets `place` there.
    pub fn is_inside(
        &mut self,
        game: Option<GameId>,
        place: Option<Place>,
        cx: &mut Context<Self>,
    ) {
        (self.inside, self.place) = (game, place);
        cx.notify();
    }

    /// The chosen game: the first until you choose, or when that one went.
    fn chosen(&self) -> Option<GameDto> {
        let games = self.games();
        let chosen = games.iter().find(|g| Some(g.id) == self.chosen);
        chosen.or(games.first()).cloned()
    }

    /// Whether others see that you play `game`, or will once it's open.
    fn is_shown(&self, game: GameId) -> bool {
        self.client.shown_game().is_some_and(|p| p.game == game)
    }

    /// Where `game` is seen, if it is and that's known here.
    fn seen_at(&self, game: GameId) -> Option<&Spot> {
        let place = self.client.shown_game().filter(|p| p.game == game)?;
        let here = match &self.showing {
            Showing::In(spot) => Some(spot),
            Showing::Unknown | Showing::Not(_) => None,
        };
        let known = here.into_iter().chain(&self.shown);
        known.into_iter().find(|spot| spot.channel == place.channel)
    }

    fn acts_for(&self, game: &GameDto) -> Vec<Act> {
        let now = self.client.game_now(game.id);
        let mut acts = acts(
            now,
            &self.showing,
            self.is_shown(game.id),
            super::needs_table(game),
        );
        if let (true, Showing::In(spot)) = (self.may_ask && !now.is_on(), &self.showing)
            && super::asking::for_more_than_one(game)
        {
            // Beside the main one, which is the last.
            acts.insert(acts.len().saturating_sub(1), Act::AskIn(spot.channel));
        }
        acts
    }

    /// Whether somebody else plays `game` in `channel`, or waits there.
    fn others_play(&self, game: GameId, channel: ChannelId) -> bool {
        let me = self.client.user_id();
        let games = self.client.games_played_in(channel);
        let mut here = games.iter().filter(|here| here.game.id == game);
        here.any(|here| here.players.iter().any(|player| *player != me))
    }

    /// Play it where others see it.
    pub fn play_in(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        let GamePlace { game, channel } = place;
        self.pressed = Some(game);
        cx.emit(Asks::Began(game, Some(channel)));
        let games = self.window.clone();
        let playing = (self.client).begin_game(game, Some(channel), self.place, games);
        self.run(playing, Some(game), cx);
    }

    fn act(&mut self, act: Act, game: GameId, window: &mut Window, cx: &mut Context<Self>) {
        let (client, games) = (self.client.clone(), self.window.clone());
        match act {
            Act::JustMe => {
                self.pressed = Some(game);
                cx.emit(Asks::Began(game, None));
                let playing = client.begin_game(game, None, self.place, games);
                self.run(playing, Some(game), cx);
            }
            Act::Show => {
                self.pressed = Some(game);
                cx.emit(Asks::Show(game));
            }
            Act::PlayIn(channel) => {
                cx.emit(Asks::PlayIn(GamePlace { game, channel }));
            }
            Act::AskIn(channel) => {
                // That dialog comes in this one's place, and has the keys.
                return cx.emit(Asks::AskPeople(GamePlace { game, channel }));
            }
            Act::Stop => client.stop_game(game),
            Act::KeepToMyself => client.keep_game_to_yourself(),
            Act::DeleteSaves => self.run(
                async move { client.forget_saves(game, &games).await },
                None,
                cx,
            ),
        }
        // The button may be gone in a moment, and the keys with it.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Do `job`, which `starts` a game if that's said, and say it here if it fails.
    fn run(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        starts: Option<GameId>,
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
                if let Some(game) = starts {
                    cx.emit(Asks::Refused(game));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Keys with nothing pressed first: the arrows choose, Enter is the main button. On
    /// another button Enter is that button's.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on_the_list = self.focus.is_focused(window) || self.list.has_keys(window);
        match e.keystroke.key.as_str() {
            // Held down it would press what comes next, too.
            "enter" if on_the_list && !e.is_held => self.do_main(window, cx),
            "up" => self.go(Step::Up, window, cx),
            "down" => self.go(Step::Down, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn list_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => self.go(*step, window, cx),
            // It's chosen already. Enter is the dialog's; Space mustn't start a game.
            GridKey::Pick => cx.propagate(),
        }
    }

    fn do_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(game) = self.chosen()
            && let Some(main) = self.acts_for(&game).last()
            // What deletes is only pressed on purpose.
            && *main != Act::DeleteSaves
        {
            self.act(*main, game.id, window, cx);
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
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (id, name) = (game.id, SharedString::from(game.name.to_string()));
        let now = self.client.game_now(id);
        let about = match now == GameNow::Open && self.inside == Some(id) {
            true => "Open in YAPP".to_owned(),
            false => about(game, now),
        };
        let row = div()
            .id(("game", ix))
            .debug_selector(|| format!("game-{name}"))
            .role(Role::RadioButton)
            .aria_label(name.clone())
            .aria_toggled(chosen.into())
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
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
            .child(
                div()
                    .id(("game-about", ix))
                    .role(Role::Status)
                    .aria_label(format!("{name}: {about}"))
                    .text_color(c.muted)
                    .child(about),
            );
        self.list.cell(ix, row, window, &t).into_any_element()
    }

    /// Who sees that you play the chosen game, or would.
    fn who_sees(&self, game: &GameDto) -> Option<String> {
        if !self.client.server_has_games_together() {
            return None;
        }
        let invisible = self.client.my_presence() == Presence::Invisible;
        if self.client.game_now(game.id).is_on() {
            return self.who_sees_it_open(game.id, invisible);
        }
        let needs_table = super::needs_table(game);
        match &self.showing {
            Showing::Unknown => needs_table.then(|| "Open a channel to play it there.".to_owned()),
            Showing::In(spot) if needs_table && !self.others_play(game.id, spot.channel) => {
                Some(format!("{} {WAITS}", spot.who_sees(invisible)))
            }
            Showing::In(spot) => Some(spot.who_sees(invisible)),
            Showing::Not(why) => Some(why.clone()),
        }
    }

    /// Who sees that you play `game`, which is open: that nobody does only if it's certain.
    fn who_sees_it_open(&self, game: GameId, invisible: bool) -> Option<String> {
        if self.is_shown(game) {
            return Some(match self.seen_at(game) {
                Some(spot) => spot.who_sees(invisible),
                None => "You're seen playing it somewhere else.".to_owned(),
            });
        }
        if self.client.plays_on_another_device() {
            return Some("You're seen playing on another of your devices.".to_owned());
        }
        // A seat of yours at another game, or on its way out, is still seen.
        let seen = self.client.game_of(self.client.user_id()).is_some();
        (!seen).then(|| "Nobody else sees that you play.".to_owned())
    }

    fn label(&self, act: Act) -> String {
        match (act, &self.showing) {
            (Act::PlayIn(_), Showing::In(spot)) => spot.play_label(),
            (Act::PlayIn(_), _) => "Play here".to_owned(),
            (Act::AskIn(_), Showing::In(spot)) => spot.ask_label(),
            (Act::AskIn(_), _) => "Ask…".to_owned(),
            (Act::JustMe, _) => "Just me".to_owned(),
            (Act::Show, _) => "Show".to_owned(),
            (Act::Stop, _) => "Stop".to_owned(),
            (Act::KeepToMyself, _) => "Keep it to myself".to_owned(),
            (Act::DeleteSaves, _) => "Delete saves".to_owned(),
        }
    }

    /// What can be done with the chosen game: said of it by name to a screen reader, as the
    /// list is somewhere else.
    fn render_foot(&self, game: &GameDto, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let (id, name) = (game.id, &game.name);
        let acts = self.acts_for(game);
        let main = acts.iter().rposition(|act| *act != Act::DeleteSaves);
        let buttons = acts.into_iter().enumerate().map(|(i, act)| {
            let label = self.label(act);
            let spoken = match act {
                Act::DeleteSaves => format!("Delete what {name} saved"),
                Act::KeepToMyself => format!("Keep {name} to myself"),
                Act::Show | Act::Stop => format!("{label} {name}"),
                Act::JustMe | Act::PlayIn(_) | Act::AskIn(_) => format!("{label}: {name}"),
            };
            let at = ("game-act", i);
            let button: Stateful<Div> = match Some(i) == main {
                true => primary_button(at, label, true, &t),
                false => secondary_button(at, label, &t),
            };
            let press = cx.listener(move |this, _, window, cx| this.act(act, id, window, cx));
            button.aria_label(spoken).on_click(press)
        });
        div()
            .debug_selector(|| "games-foot".to_owned())
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(Theme::space(2))
            .children(buttons)
    }
}

impl Focusable for GamesDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GamesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let games = self.games();
        let chosen = self.chosen();
        self.list.holds(games.len());
        // The list may have changed around the chosen one.
        if let Some(ix) = games
            .iter()
            .position(|g| Some(g.id) == chosen.as_ref().map(|c| c.id))
        {
            self.list.light(ix);
        }
        let rows: Vec<_> = (games.iter().enumerate())
            .map(|(ix, game)| {
                let is_chosen = Some(game.id) == chosen.as_ref().map(|c| c.id);
                self.render_game(ix, game, is_chosen, window, cx)
            })
            .collect();
        let who_sees = chosen.as_ref().and_then(|game| self.who_sees(game));
        // In a low window the list scrolls: who sees it and the buttons stay in view.
        let room = window.viewport_size().height - px(MODAL_TOP + AROUND);
        let has_program = chosen.as_ref().is_some_and(|game| game.program.is_some());
        let low = room < px(LIST_LOW + LONGER);
        let room = match has_program && !low {
            true => room - px(LONGER),
            false => room,
        };
        form::trap_focus(div().id("games"), &self.focus)
            .role(Role::Dialog)
            .aria_label(LABEL)
            .on_key_down(cx.listener(Self::key_down))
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
                Some(opens_how(has_program, self.place.is_some(), low).into()),
                icon_button("games-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Asks::Dismiss))),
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
                self.list
                    .frame(
                        div().id("games-list").aria_label("Games"),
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
            .children(who_sees.map(|who| {
                div()
                    .id("games-who-sees")
                    .role(Role::Status)
                    .aria_label(who.clone())
                    .text_color(c.muted)
                    .child(who)
            }))
            .children(chosen.map(|game| self.render_foot(&game, cx)))
    }
}
