//! The top line of the chat while people play there: who plays what, and Play too. Your own
//! game says there how it goes. Where there's more to do than fits, a list has all of it.
//!
//! What it says is [`words`](super::words)'; a screen reader hears of a game as it starts,
//! once, and not of each person who comes and goes.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use yapp_client_core::{ClientError, ConnectionState, GameNow, GamePlace, GameWindow, NotShown};
use yapp_domain::{ChannelId, ChannelUse, GameId, Presence, UserId};
use yapp_protocol::games::GameKind;

use super::showing::Showing;
pub(super) use super::words::Act;
use super::words::{Button, Joining, Line, Player, Says, Yours, says};
use super::{Games, Sitting, cant_play, needs_table};
use crate::errors;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, secondary_button};
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem};
use crate::watch_and_talk::Chat;

/// Under this many points there's room for the words and one button.
const NARROW: f32 = 400.0;
/// How long it's said who sees you play after all: long enough to read, and to act on it.
const SAID_FOR: std::time::Duration = std::time::Duration::from_secs(12);
pub(super) const GONE: &str = "This server doesn't have the game any more";
/// Wide enough for a game's line in the list.
const LIST_WIDTH: f32 = 260.0;

/// What the row keeps between draws.
pub(crate) struct GameRow {
    /// The list, open for this channel.
    list: ContextMenu<ChannelId>,
    heard: Heard,
    /// Finding out whether a game's program knows you, or whose it is, before a question.
    pub(super) asks: Option<Task<()>>,
}

/// What a screen reader was told of.
#[derive(Default)]
struct Heard {
    /// The channel you look at, and the games that went on there when last looked.
    channel: Option<ChannelId>,
    games: HashSet<GameId>,
    /// The last thing said.
    said: Option<SharedString>,
}

impl GameRow {
    pub fn new(cx: &mut App) -> Self {
        GameRow {
            list: ContextMenu::new(cx),
            heard: Heard::default(),
            asks: None,
        }
    }
}

impl Shell {
    /// Everyone's games in `channel`, yours first.
    fn game_lines(&self, channel: ChannelId, cx: &App) -> Vec<Line> {
        let me = self.client.user_id();
        let mine = self.client.shown_game().filter(|p| p.channel == channel);
        let elsewhere = self.client.plays_on_another_device();
        let mut lines: Vec<Line> = Vec::new();
        for here in self.client.games_played_in(channel) {
            let (you, others): (Vec<UserId>, Vec<UserId>) =
                here.players.iter().partition(|p| **p == me);
            let score = |who: &UserId| here.scores.get(who).map(|s| s.as_str().to_owned());
            let player = |id| Player {
                id,
                name: self.name_in_call(id),
                score: score(&id),
            };
            lines.push(Line {
                game: here.game.id,
                name: here.game.name.to_string(),
                others: others.into_iter().map(player).collect(),
                yours: (elsewhere && !you.is_empty()).then_some(Yours::Elsewhere),
                your_score: score(&me),
                no_room: false,
                knows_you: None,
                joining: self.joining(channel, here.game.kind, cx),
            });
        }
        if let Some(place) = mine {
            self.add_yours(place, &mut lines, cx);
        }
        // Nobody else sees that one, so it's no part of what they play.
        if let Some(game) = self.played_alone_in(channel)
            && let (Some(yours), Some(name)) = (self.how_yours_goes(game, cx), self.game_name(game))
        {
            lines.push(Line {
                game,
                name,
                others: Vec::new(),
                yours: Some(yours),
                your_score: None,
                // By yourself it's at no table.
                no_room: false,
                knows_you: None,
                joining: Joining::Can,
            });
        }
        // Your seat here is on its way out: that's no more to say.
        lines.retain(|line| line.yours.is_some() || !line.others.is_empty());
        lines.sort_by_key(|line| line.yours.is_none());
        for line in &mut lines {
            let there = self.client.program_at(GamePlace {
                game: line.game,
                channel,
            });
            line.knows_you = there.map(|there| self.client.is_known_to(there));
        }
        lines
    }

    /// How it goes with `game`, which this device plays; `None` if there's no more to say.
    fn how_yours_goes(&self, game: GameId, cx: &App) -> Option<Yours> {
        let open = self.where_it_is(game, cx)?;
        match self.client.game_now(game) {
            GameNow::Fetching | GameNow::Opening => Some(Yours::OnItsWay),
            GameNow::Open => Some(open),
            GameNow::Stopped(stop) => Some(Yours::Stopped(stop)),
            GameNow::Closed => None,
        }
    }

    /// How it goes with the game this device shows there.
    fn add_yours(&self, place: GamePlace, lines: &mut Vec<Line>, cx: &App) {
        let Some(yours) = self.how_yours_goes(place.game, cx) else {
            return;
        };
        let no_room = self.client.game_waits_for_room(place.game);
        if let Some(line) = lines.iter_mut().find(|line| line.game == place.game) {
            line.yours = Some(yours);
            line.no_room = no_room;
        } else if let Some(name) = self.game_name(place.game) {
            lines.push(Line {
                game: place.game,
                name,
                others: Vec::new(),
                yours: Some(yours),
                your_score: None,
                no_room,
                knows_you: None,
                joining: Joining::Can,
            });
        }
    }

    /// Whether you could play a game of `kind` in `channel`.
    fn joining(&self, channel: ChannelId, kind: GameKind, cx: &App) -> Joining {
        if let Some(why) = cant_play(cx) {
            return Joining::Cannot(Some(why));
        }
        match self.showing_in(channel) {
            // What keeps you from writing is said where you'd write.
            Showing::Unknown | Showing::Not(_) => Joining::Cannot(None),
            Showing::In(_) if kind != GameKind::Web => {
                Joining::Cannot(Some("Update YAPP to play it".to_owned()))
            }
            Showing::In(_) => Joining::Can,
        }
    }

    /// Whether the row says that `game` stopped, so nothing else has to.
    pub(super) fn row_says_it_stopped(&self, game: GameId) -> bool {
        let place = self.client.shown_game();
        let here = place.is_some_and(|p| p.game == game && Some(p.channel) == self.channel);
        let alone = self.channel.and_then(|here| self.played_alone_in(here));
        (here || alone == Some(game)) && !self.channel_covered()
    }

    /// Who plays where changed.
    pub(crate) fn game_seats_changed(&mut self, cx: &mut Context<Self>) {
        self.hear_of_games(cx);
        // The cards on messages say who's there.
        cx.notify();
        self.redraw_modal(cx);
    }

    /// Tell a screen reader of a game that started in the channel you look at. What went on
    /// when you came there is read with the rest of it.
    fn hear_of_games(&mut self, cx: &App) {
        let lines = self.channel.map(|channel| self.game_lines(channel, cx));
        let lines = lines.unwrap_or_default();
        let came = self.game_row.heard.channel != self.channel;
        let away = !matches!(self.connection, ConnectionState::Online);
        // Everyone's seat is forgotten with the connection: nobody starts anew after it.
        if lines.is_empty() && away && !came {
            return;
        }
        let heard = &mut self.game_row.heard;
        let new = lines
            .iter()
            .find(|line| line.yours.is_none() && !heard.games.contains(&line.game));
        match (came, new) {
            (true, _) => heard.said = None,
            (false, Some(line)) => heard.said = Some(line.started().into()),
            (false, None) => {}
        }
        heard.channel = self.channel;
        heard.games = lines.iter().map(|line| line.game).collect();
    }

    /// You aren't seen playing at `place` after all: say so, and why.
    pub(crate) fn game_not_shown(
        &mut self,
        place: GamePlace,
        why: &NotShown,
        cx: &mut Context<Self>,
    ) {
        if *why == NotShown::NoPlace {
            return self.no_place_there(place, cx);
        }
        let said = match why {
            NotShown::Paused => self.was_paused(place),
            why => {
                let why = self.why_not_there(place, why);
                errors::sentence(&format!("Nobody sees that you play: {why}"))
            }
        };
        self.show_toast_for(said, None, Some(SAID_FOR), cx);
        self.redraw_modal(cx);
    }

    /// The game you played at `place` was paused there. Its window stays open.
    fn was_paused(&self, place: GamePlace) -> String {
        let game = self.game_name(place.game);
        let game = game.unwrap_or_else(|| "The game".to_owned());
        let spot = self.spot(place.channel);
        let there = spot.map_or_else(|| "there".to_owned(), |spot| spot.place());
        format!("{game} is paused {there}. What you have open is only yours now.")
    }

    /// Why you have no place at `place`, in the middle of a sentence.
    pub(super) fn why_not_there(&self, place: GamePlace, why: &NotShown) -> String {
        let spot = self.spot(place.channel);
        let there = spot.map_or_else(|| "there".to_owned(), |spot| spot.place());
        match why {
            NotShown::OnlySome(ChannelUse::Post) => format!("only some roles may write {there}"),
            NotShown::OnlySome(_) => format!("only some roles may start games {there}"),
            NotShown::MayNotWrite => format!("you may not write {there}"),
            NotShown::TimedOut => "you're timed out by the moderators".to_owned(),
            NotShown::Paused => "this game is paused here".to_owned(),
            NotShown::Gone => "the channel or the game isn't there any more".to_owned(),
            NotShown::Full | NotShown::NoPlace => format!("too many people play {there} already"),
            NotShown::TooFast { .. } => {
                "you changed games often just now. Try again in a minute".to_owned()
            }
            NotShown::NoAnswer => "the server didn't answer. Try again".to_owned(),
            NotShown::Other(why) => why.clone(),
        }
    }

    /// You chose to look offline: say so if a game shows you all the same.
    pub(crate) fn say_if_seen_playing(&mut self, cx: &mut Context<Self>) {
        let Some(seat) = self.client.game_of(self.client.user_id()) else {
            return;
        };
        let spot = self.spot(seat.channel_id);
        let place = spot.map_or_else(|| "somewhere".to_owned(), |spot| spot.place());
        let said = format!("You're still seen playing {} {place}.", seat.game.name);
        self.show_toast_for(said, None, Some(SAID_FOR), cx);
    }

    /// With each draw, before the row's.
    pub(crate) fn settle_game_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.game_row.heard.channel != self.channel {
            self.hear_of_games(cx);
        }
        let open_for = self.game_row.list.target().copied();
        let gone = open_for.is_some_and(|channel| {
            Some(channel) != self.channel || self.game_lines(channel, cx).is_empty()
        });
        if gone {
            self.game_row.list.dismiss();
        }
        self.game_row.list.settle(window, cx);
    }

    /// How wide the chat is.
    fn chat_width(&self) -> f32 {
        let room = self.room_of_the_channel();
        match self.chat_is() {
            Some(Chat::Beside(width)) => width,
            _ if self.what_is_beside().is_some() => {
                room - self.width_beside_the_chat().unwrap_or_default()
            }
            _ => room,
        }
    }

    /// The row, over the messages of the open channel; nothing where nobody plays.
    pub(crate) fn render_game_row(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let channel = self.channel.filter(|_| !self.fixture)?;
        let mut lines = self.game_lines(channel, cx);
        // Large, the bar over it says the same.
        let large = self.large_game_here();
        lines.retain(|line| line.yours.is_none() || Some(line.game) != large);
        let Says {
            words,
            under,
            faces,
            buttons,
        } = says(&lines, self.chat_width() < NARROW)?;
        let t = self.theme;
        let c = t.colors;
        let people: Vec<_> = (faces.iter())
            .filter_map(|id| self.client.known_user(*id))
            .collect();
        let faces = (!people.is_empty()).then(|| self.render_faces(&people, c.panel, cx));
        let whole: SharedString = match &under {
            Some(under) => format!("{words}. {under}").into(),
            None => words.clone().into(),
        };
        // Where no button opens it, a right-click does.
        let has_list = buttons.iter().any(|(button, _)| *button == Button::List);
        let list = (!has_list).then(|| self.render_game_list(&lines, cx));
        let buttons: Vec<AnyElement> = (buttons.into_iter().enumerate())
            .map(|(i, (button, label))| {
                self.render_game_button(i, button, label, channel, &lines, cx)
            })
            .collect();
        // Kept as it was said, so it isn't said again as others come and go.
        let said = self.game_row.heard.said.clone().map(|said| {
            div()
                .id("game-started")
                .role(Role::Status)
                .aria_label(said)
                .absolute()
                .size(px(1.0))
        });
        Some(
            div()
                .id("game-row")
                .role(Role::Group)
                .aria_label(whole)
                .debug_selector(|| "game-row".to_owned())
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.panel)
                .border_b_1()
                .border_color(c.line)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                        let list = &mut this.game_row.list;
                        list.right_clicked(channel, press, window, cx);
                        cx.notify();
                    }),
                )
                .children(said)
                .child(icon(Icon::Game, t.layout.icon, c.accent_text))
                .children(faces)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(t.size.body))
                                .font_weight(FontWeight::MEDIUM)
                                .child(words),
                        )
                        .children(under.map(|under| {
                            div()
                                .truncate()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child(under)
                        })),
                )
                .children(buttons)
                .children(list.flatten())
                .into_any_element(),
        )
    }

    fn render_game_button(
        &self,
        i: usize,
        button: Button,
        label: String,
        channel: ChannelId,
        lines: &[Line],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let id = ("game-row-button", i);
        let small = |button: Stateful<gpui::Div>| {
            button
                .flex_none()
                .py(px(3.0))
                .text_size(px(t.size.small))
                .debug_selector({
                    let label = label.clone();
                    move || format!("game-row-{label}")
                })
        };
        match button {
            Button::Do(game, act) => {
                let name = lines.iter().find(|line| line.game == game);
                let spoken = name.map_or_else(|| label.clone(), |line| act.of(&line.name));
                let look = match act {
                    Act::Leave | Act::Close => ghost_button(id, label.clone(), &t),
                    _ => secondary_button(id, label.clone(), &t),
                };
                // Another channel may be on screen by the time it's pressed.
                let place = GamePlace { game, channel };
                let press = cx
                    .listener(move |this, _, window, cx| this.do_with_game(act, place, window, cx));
                small(look)
                    .aria_label(spoken)
                    .on_click(press)
                    .into_any_element()
            }
            Button::List => {
                let press = cx.listener(move |this, click: &ClickEvent, window, cx| {
                    let list = &mut this.game_row.list;
                    list.button_clicked(channel, click, window, cx);
                    cx.notify();
                });
                let spoken = match lines {
                    [one] => format!("What you can do with {}", one.name),
                    _ => "Games here".to_owned(),
                };
                let open = self.game_row.list.target().is_some();
                div()
                    .relative()
                    .flex_none()
                    .child(
                        small(secondary_button(id, label.clone(), &t))
                            .aria_label(spoken)
                            .aria_expanded(open)
                            .on_click(press),
                    )
                    .children(self.render_game_list(lines, cx))
                    .into_any_element()
            }
        }
    }

    /// Every game here with all there is to do, while it's open.
    fn render_game_list(&self, lines: &[Line], cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut menu = Menu::new("game-list", "Games here");
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                menu = menu.separator();
            }
            let about = line.in_list();
            let acts = line.acts();
            // Who plays it is worth reading where you can't.
            if acts.is_empty() && line.more().is_none() {
                let nothing = MenuItem::new((line.game, Act::Show), line.name.clone());
                menu = menu.item(
                    nothing
                        .icon(Icon::Game)
                        .detail(about.clone())
                        .enabled(false),
                );
            }
            for (n, act) in acts.iter().enumerate() {
                let item = MenuItem::new((line.game, *act), act.of(&line.name));
                menu = menu.item(match n {
                    0 => item.icon(Icon::Game).detail(about.clone()),
                    _ if *act == Act::PutBack => item.icon(Icon::PutBack),
                    _ => item.icon(Icon::Close),
                });
            }
            if let Some(more) = line.more() {
                let item = MenuItem::new((line.game, more), more.of(&line.name));
                menu = menu.item(match more {
                    Act::Forget => item.icon(Icon::Delete).danger(),
                    _ => item.icon(Icon::Profile),
                });
            }
        }
        self.game_row.list.render(
            menu.width(LIST_WIDTH),
            |this: &mut Self| &mut this.game_row.list,
            |this, event, window, cx| {
                let chosen = match event {
                    MenuEvent::Opened(_) => return,
                    MenuEvent::Chose(chosen) => Some(chosen),
                    MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => None,
                };
                let channel = this.game_row.list.close(window, cx);
                if let (Some((game, act)), Some(channel)) = (chosen, channel) {
                    this.do_with_game(act, GamePlace { game, channel }, window, cx);
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }

    pub(super) fn do_with_game(
        &mut self,
        act: Act,
        place: GamePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let game = place.game;
        let yours = self.is_your_game(game);
        match act {
            Act::PlayAgain
                if self.played_alone_in(place.channel) == Some(game)
                    && self
                        .client
                        .games()
                        .iter()
                        .any(|g| g.id == game && !needs_table(g)) =>
            {
                self.play_unseen(place, cx)
            }
            Act::PlayToo | Act::PlayHere | Act::PlayAgain => {
                if self.client.my_presence() == Presence::Invisible {
                    return self.ask_before_showing(place, window, cx);
                }
                self.play_in_channel(place, window, cx);
            }
            Act::Show => self.show_game(game, window, cx),
            Act::PutBack => self.put_game_back(window, cx),
            // They ask first, and give the keys back themselves.
            Act::LetKnow => return self.let_know(place, window, cx),
            Act::Forget => return self.ask_to_be_forgotten(place, window, cx),
            Act::Stop | Act::Leave | Act::Close if yours => self.leave_your_game(window, cx),
            Act::Stop | Act::Leave => self.client.stop_game(game),
            Act::Close => self.client.keep_game_to_yourself(),
        }
        // The button goes with what it did, or becomes another: the keys go where you write, or
        // stay in the game's place if you're there.
        let in_place = act == Act::PlayAgain && self.stay_in_its_place(game, window, cx);
        let elsewhere = matches!(act, Act::Show | Act::PutBack);
        if !elsewhere && !in_place {
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    /// The list of games with `place`'s chosen, to play there or by yourself. It says who'd
    /// see you, though you're invisible.
    fn ask_before_showing(
        &mut self,
        place: GamePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.game_name(place.game) {
            Some(_) => self.open_games_on(Some(place.game), Some(place.channel), window, cx),
            None => self.show_toast(errors::sentence(GONE), None, cx),
        }
    }

    /// Play `place`'s game where the channel's readers see it.
    pub(super) fn start_in_channel(&mut self, sitting: impl Into<Sitting>, cx: &mut Context<Self>) {
        let Sitting { place, card } = sitting.into();
        let Some(games) = self.game_window(cx) else {
            return;
        };
        let GamePlace { game, channel } = place;
        let inside = self.place_for_a_game(cx);
        match card {
            Some(message) => {
                match self.client.ask_for_place(place, message, &games) {
                    Ok(None) => {}
                    Ok(Some(asked)) => return self.begin_once_given(place, asked, cx),
                    Err(e) => {
                        let failed = errors::user_message(&e, "the server");
                        return self.show_toast(errors::sentence(&failed), None, cx);
                    }
                }
                let playing = (self.client).begin_game_by_card(place, message, inside, games);
                self.game_begins(place, cx);
                self.start_game(game, playing, cx);
            }
            None => {
                let playing = (self.client).begin_game(game, Some(channel), inside, games);
                self.game_begins(place, cx);
                self.start_game(game, playing, cx);
            }
        }
    }

    /// What a game opens with now. If none can, that's said: the button was there before.
    pub(super) fn game_window(&mut self, cx: &mut Context<Self>) -> Option<GameWindow> {
        if let Some(why) = cant_play(cx) {
            self.show_toast(errors::sentence(&why), None, cx);
        }
        cx.try_global::<Games>().map(|Games(games)| games.clone())
    }

    /// Run `playing`, which starts `game`, and say why if it can't.
    pub(super) fn start_game(
        &self,
        game: GameId,
        playing: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(playing);
        cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(ClientError::NotFound)) => GONE.to_owned(),
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                this.game_refused(game);
                this.show_toast(errors::sentence(&failed), None, cx);
            });
        })
        .detach();
    }
}
