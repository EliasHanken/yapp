//! A message that asks people to a game (`games.card.v1`,
//! docs/plans/2026-12-30-play-from-chat.md): the card on it, and Play. What it says is
//! [`card_words`](super::card_words)'; asking is [`asking`](super::asking)'s.
//!
//! The card is as high whatever it says, where its words fit on a line: people come and go at
//! the board while the messages under it are read. How a game ended, high scores and "again?"
//! have their place in it: a state, a line and a foot.

use std::cell::RefCell;
use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::cache::MessageView;
use yapp_client_core::play_cards::{CardAt, CardNow, CardState};
use yapp_client_core::{GameNow, GamePlace, NotShown, PlaceAsked, format};
use yapp_domain::{ChannelId, MessageId, Presence};
use yapp_protocol::games::GameKind;
use yapp_protocol::play_cards::{self as wire, PlayCardDto};

use super::card_words::{Foot, Who, Yours, done as word_of, foot, line};
use super::row::GONE;
use super::showing::Showing;
use super::{Sitting, cant_play};
use crate::channel_events::next_look::NextLook;
use crate::composer::ComposeTarget;
use crate::confirm::{Ask, Confirmation};
use crate::errors;
use crate::icons::{Icon, icon};
use crate::message_list::time_label;
use crate::message_row::RowMenu;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem};

/// The widest a card gets, as a poll's.
const CARD_WIDTH: f32 = 420.0;
/// The game's sign.
const SIGN: f32 = 44.0;
/// The same on a card that's one line.
const LOW_SIGN: f32 = 30.0;
/// A button's height, which words in its place have too.
const FOOT: f32 = 30.0;

const NO_PLACE: &str = "No place is free there: somebody was quicker, or it's over.";

/// What the cards keep between draws.
pub(crate) struct PlayCards {
    /// The card whose menu is open.
    menu: ContextMenu<MessageId>,
    /// When it's too late for a card on screen.
    next_look: NextLook,
    /// Those somebody could be reading at their full height, since this channel was opened.
    open: RefCell<(Option<ChannelId>, HashSet<MessageId>)>,
}

impl PlayCards {
    pub fn new(cx: &mut App) -> Self {
        PlayCards {
            menu: ContextMenu::new(cx),
            next_look: NextLook::default(),
            open: RefCell::default(),
        }
    }

    fn is_open(&self, message: MessageId) -> bool {
        self.open.borrow().1.contains(&message)
    }
}

/// What a card's menu does: what's on the card, in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Play,
    Show,
    /// Ask people to it again.
    Again,
    /// There's nothing to do but read it.
    Nothing,
    Delete,
}

/// A card, with all that's said of it.
struct Card {
    at: CardAt,
    place: GamePlace,
    name: SharedString,
    now: CardNow,
    foot: Foot,
}

impl Shell {
    pub(crate) fn play_menu_open(&self) -> bool {
        self.play_cards.menu.target().is_some()
    }

    pub(crate) fn dismiss_play_menu(&mut self) {
        self.play_cards.menu.dismiss();
    }

    /// Before each draw: the closed menu of a card gives the keys back, and another channel's
    /// cards are looked at anew.
    pub(crate) fn settle_play_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.play_cards.open.get_mut();
        if open.0 != self.channel {
            *open = (self.channel, HashSet::new());
        }
        self.play_cards.menu.settle(window, cx);
    }

    /// The game `row` in `pane` asks people to, if it does.
    pub(crate) fn render_play_card(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let held = row.play.as_ref()?;
        let card = self.card_on(row, held, cx)?;
        let look = OffsetDateTime::now_utc();
        if !held.began && look < held.until {
            let again = |_: &mut Shell, cx: &mut Context<Shell>| cx.notify();
            (self.play_cards.next_look).at(held.until, look, again, cx);
        }
        let (t, message) = (self.theme, card.at.message);
        let c = t.colors;
        let until = time_label(unix_ms(held.until), &self.tz);
        let who = self.who_is_in(&card);
        let says = line(&card.now, &who, &until, held.game.places);
        // One that was done before you came is one line; one that ends under your eyes stays as
        // high, or what's under it would move. So does a low one while nobody knows who's there.
        let low = word_of(card.now.state, card.now.began);
        let low = low.filter(|_| !self.play_cards.is_open(message));
        let done = matches!(card.now.state, CardState::Over | CardState::TooLate);
        if !done && card.now.state != CardState::Unknown {
            self.play_cards.open.borrow_mut().1.insert(message);
        }
        let done = done || low.is_some();
        let name_color = if done { c.muted } else { c.text };
        let words = wire::words(&held.game.name, &row.body).map(|words| {
            let numbers = self.numbers_in(row);
            let menu = RowMenu::of_message(row.local_id, pane);
            div()
                .debug_selector(move || format!("play-words-{message}"))
                .text_size(px(t.size.body))
                .child(self.render_message_text(
                    format::rendered(words),
                    name_color,
                    menu,
                    numbers,
                    None,
                    cx,
                ))
        });
        let spoken = match &card.foot {
            Foot::Says(why) if !why.is_empty() => {
                format!(
                    "Asks to play {}: {}. {why}",
                    card.name,
                    says.trim_end_matches('.')
                )
            }
            _ => format!("Asks to play {}: {says}", card.name),
        };
        // What becomes of a game you're in is said as it changes; of the others', it's there to
        // be read.
        let yours = card.now.you || card.at.asker == self.client.user_id();
        let more = self.render_card_menu(row, &card, cx);
        let foot = self.render_card_foot(&card, cx);
        let sign = if low.is_some() { LOW_SIGN } else { SIGN };
        let name = div()
            .min_w_0()
            .line_clamp(2)
            .text_size(px(t.size.body))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(name_color)
            .child(card.name.clone());
        let first = div().flex().items_start().gap(Theme::space(2));
        let (first, foot_beside) = match low {
            Some(_) => (first.min_h(px(LOW_SIGN)).items_center().child(name), true),
            None => (first.child(name.flex_1()), false),
        };
        // Words need the room under it, a button doesn't.
        let (beside, under) = match (foot_beside, &card.foot) {
            (true, Foot::Says(why)) if why.is_empty() => (None, None),
            (false, _) | (true, Foot::Says(_)) => (None, Some(foot)),
            (true, _) => (Some(div().flex_none().mt(px(-4.0)).child(foot)), None),
        };
        let low = low.map(|word| {
            div()
                .flex_none()
                .text_size(px(t.size.small))
                .text_color(c.soft)
                .child(format!("· {word}"))
        });
        let status = low.is_none().then(|| {
            div()
                .id(SharedString::from(format!("play-says-{message}")))
                .when(yours, |d| d.role(Role::Status).aria_label(says.clone()))
                .text_size(px(t.size.small))
                .text_color(c.soft)
                .child(says)
        });
        Some(
            div()
                .id(SharedString::from(format!("play-{message}")))
                .debug_selector(move || format!("play-{message}"))
                .role(Role::Group)
                .aria_label(SharedString::from(spoken))
                .mt(Theme::space(1))
                .w_full()
                .max_w(px(CARD_WIDTH))
                .p(Theme::space(3))
                .flex()
                .items_start()
                .gap(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                        // Not the message's menu too: that's beside the card.
                        cx.stop_propagation();
                        (this.play_cards.menu).right_clicked(message, press, window, cx);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex_none()
                        .size(px(sign))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(t.radius.sm))
                        .bg(if done { c.hover } else { c.accent_pill })
                        .child(icon(
                            Icon::Game,
                            sign * 0.55,
                            if done { c.muted } else { c.accent_text },
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(1))
                        .child(
                            match low {
                                Some(done) => {
                                    first.child(done).child(div().flex_1()).children(beside)
                                }
                                None => first,
                            }
                            // Higher than the name, and it mustn't push the words down.
                            .child(div().flex_none().my(px(-4.0)).child(more)),
                        )
                        .children(words)
                        .children(status)
                        .children(under),
                )
                .into_any_element(),
        )
    }

    /// The card `held` on `row` as it stands.
    fn card_on(&self, row: &MessageView, held: &PlayCardDto, cx: &App) -> Option<Card> {
        let at = CardAt {
            channel: self.channel?,
            message: row.id?,
            asker: row.author.id,
        };
        let place = GamePlace {
            game: held.game.id,
            channel: at.channel,
        };
        let now = self.client.play_card_now(at, held);
        let foot = match self.fixture {
            true => Foot::Says(String::new()),
            false => foot(&now, &self.yours_of(at, place, held.game.kind, &now, cx)),
        };
        Some(Card {
            at,
            place,
            name: held.game.name.to_string().into(),
            now,
            foot,
        })
    }

    fn yours_of(
        &self,
        at: CardAt,
        place: GamePlace,
        kind: GameKind,
        card: &CardNow,
        cx: &App,
    ) -> Yours {
        let now = self.client.game_now(place.game);
        // Off the server only a reason that's known all the same: one that comes and goes with
        // the connection would move what's under the card.
        let offline = card.state == CardState::Unknown;
        let hidden = offline && matches!(self.showing_in(at.channel), Showing::Unknown);
        // One that stopped by itself can be played again.
        let stopped = matches!(now, GameNow::Stopped(_));
        Yours {
            here: now.is_on() && self.client.shown_game() == Some(place),
            pressed: !stopped && self.client.play_pressed_on() == Some(at.message),
            cannot: self.why_not_play(place, kind, cx).filter(|_| !hidden),
            may_ask: self.may_ask_to_play_at(at.channel, cx),
        }
    }

    /// Why you couldn't play `place`'s game, of this `kind`, on this computer or there.
    fn why_not_play(&self, place: GamePlace, kind: GameKind, cx: &App) -> Option<String> {
        if let Some(why) = cant_play(cx) {
            return Some(errors::sentence(&why));
        }
        // None at all: they weren't read yet.
        let games = self.client.games();
        if !games.is_empty() && games.iter().all(|game| game.id != place.game) {
            return Some(errors::sentence(GONE));
        }
        match self.showing_in(place.channel) {
            Showing::In(_) if kind != GameKind::Web => Some("Update YAPP to play it.".to_owned()),
            Showing::In(_) => None,
            Showing::Not(why) => Some(why),
            Showing::Unknown => Some("This server doesn't show who plays.".to_owned()),
        }
    }

    fn who_is_in(&self, card: &Card) -> Who {
        let me = self.client.user_id();
        let others = card.now.players.iter().filter(|user| **user != me);
        Who {
            asker: (card.at.asker != me).then(|| self.name_in_call(card.at.asker)),
            players: others.map(|user| self.name_in_call(*user)).collect(),
        }
    }

    /// The button, or words where there's none: as high either way.
    fn render_card_foot(&self, card: &Card, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (at, place) = (card.at, card.place);
        let message = at.message;
        let id = SharedString::from(format!("play-go-{message}"));
        let selector = id.to_string();
        let low = |button: gpui::Stateful<gpui::Div>| {
            (button.py(px(3.0)).text_size(px(t.size.small))).debug_selector(move || selector)
        };
        let inside = match &card.foot {
            Foot::Play => low(primary_button(id, "Play", true, &t))
                .aria_label(format!("Play {}", card.name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.press_card(at, place, window, cx);
                }))
                .into_any_element(),
            Foot::OnItsWay => low(secondary_button(id, "Opening…", &t))
                .aria_label(format!("{} is opening", card.name))
                .cursor_default()
                .opacity(0.6)
                .into_any_element(),
            Foot::Show => low(secondary_button(id, "Show", &t))
                .aria_label(format!("Show {}", card.name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_game(place.game, window, cx);
                    cx.notify();
                }))
                .into_any_element(),
            Foot::Again => low(secondary_button(id, "Play again", &t))
                .aria_label(format!("Play {} again", card.name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_again(place, window, cx);
                }))
                .into_any_element(),
            Foot::Says(why) if why.is_empty() => div().into_any_element(),
            Foot::Says(why) => div()
                .debug_selector(move || format!("play-why-{message}"))
                .min_w_0()
                .px(Theme::space(2))
                .py(px(4.0))
                .rounded(px(t.radius.sm))
                .bg(c.hover)
                .text_size(px(t.size.small))
                .text_color(c.soft)
                .child(why.clone())
                .into_any_element(),
        };
        div()
            .min_h(px(FOOT))
            .mt(Theme::space(1))
            .flex()
            .items_center()
            .child(inside)
            .into_any_element()
    }

    /// The ⋯ button of a card, and its menu while it's open: also after a right-click anywhere
    /// on the card.
    fn render_card_menu(
        &self,
        row: &MessageView,
        card: &Card,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (at, place) = (card.at, card.place);
        let message = at.message;
        let open = self.play_cards.menu.target() == Some(&message);
        let menu = open.then(|| {
            let mut menu = Menu::new(format!("play-menu-{message}"), "Game");
            menu = menu.item(
                match &card.foot {
                    Foot::Play => MenuItem::new(Act::Play, format!("Play {}", card.name)),
                    Foot::Show => MenuItem::new(Act::Show, format!("Show {}", card.name)),
                    Foot::Again => MenuItem::new(Act::Again, format!("Play {} again…", card.name)),
                    Foot::OnItsWay => {
                        MenuItem::new(Act::Nothing, format!("{} is opening", card.name))
                            .enabled(false)
                    }
                    Foot::Says(why) => {
                        let item = MenuItem::new(Act::Nothing, format!("Play {}", card.name));
                        let item = match why.is_empty() {
                            true => item,
                            false => item.detail(why.clone()),
                        };
                        item.enabled(false)
                    }
                }
                .icon(Icon::Game),
            );
            if self.may_delete(row) {
                let delete = match at.asker == self.client.user_id() {
                    true => "Take it back",
                    false => "Delete",
                };
                menu = menu.separator().item(
                    MenuItem::new(Act::Delete, delete)
                        .icon(Icon::Delete)
                        .danger(),
                );
            }
            let row = row.clone();
            self.play_cards.menu.render(
                menu,
                |this: &mut Self| &mut this.play_cards.menu,
                move |this, event, window, cx| {
                    let chosen = match event {
                        MenuEvent::Opened(_) => return,
                        MenuEvent::Chose(act) => Some(act),
                        MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => None,
                    };
                    this.play_cards.menu.close(window, cx);
                    match chosen {
                        Some(Act::Play) => this.press_card(at, place, window, cx),
                        Some(Act::Again) => this.ask_again(place, window, cx),
                        Some(Act::Show) => this.show_game(place.game, window, cx),
                        Some(Act::Delete) => this.delete_row(&row, window, cx),
                        Some(Act::Nothing) | None => {}
                    }
                    cx.notify();
                },
                &t,
                cx,
            )
        });
        let selector = format!("play-more-{message}");
        div()
            .relative()
            .flex_none()
            .when(open, |d| d.occlude())
            .child(
                IconButton::new(
                    SharedString::from(selector.clone()),
                    Icon::More,
                    "Game options",
                )
                .look(Look::open(open))
                .build(&t)
                .aria_label(format!("Options for {}", card.name))
                .debug_selector(move || selector)
                .on_click(cx.listener(move |this, click, window, cx| {
                    (this.play_cards.menu).button_clicked(message, click, window, cx);
                    cx.notify();
                })),
            )
            .children(menu.flatten())
            .into_any_element()
    }

    /// Ask the people there to the same game with a new message.
    fn ask_again(&mut self, place: GamePlace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_asking(place.channel, Some(place.game), String::new(), window, cx);
    }

    /// Play on the card at `at`: a place at its table, and the board in front of you.
    pub(super) fn press_card(
        &mut self,
        at: CardAt,
        place: GamePlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sitting = Sitting {
            place,
            card: Some(at.message),
        };
        if self.client.my_presence() != Presence::Invisible {
            self.play_in_channel(sitting, window, cx);
            // The button becomes another, and the keys would go with it.
            self.focus_composer(window, cx);
            return cx.notify();
        }
        let Some(spot) = self.spot(place.channel) else {
            return;
        };
        let ask = Ask {
            title: "Play where people see it?".to_owned(),
            detail: spot.who_sees(true),
            action: "Play",
        };
        let sure = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            this.play_in_channel(sitting, window, cx);
            this.focus_composer(window, cx);
        });
        self.ask(sure.harmless(), window, cx);
    }

    /// You're at another game, which goes on until you were given the place that's `asked` for.
    /// Only then does the game at `place` begin.
    pub(super) fn begin_once_given(
        &mut self,
        place: GamePlace,
        asked: impl Future<Output = PlaceAsked> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let asked = self.rt.spawn(asked);
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Ok(Some(given))) => {
                    let Some(games) = this.game_window(cx) else {
                        // Turned off since: the place is somebody else's again.
                        return this.client.keep_game_to_yourself();
                    };
                    let inside = this.place_for_a_game(cx);
                    this.game_begins(place, cx);
                    let playing = this.client.begin_game_at(given, inside, games);
                    this.start_game(place.game, playing, cx);
                }
                // Something else was pressed meanwhile.
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(why)) => this.stay_where_you_are(place, &why, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// You have no place at `place`, and are where you were.
    fn stay_where_you_are(&mut self, place: GamePlace, why: &NotShown, cx: &mut Context<Self>) {
        let said = match why {
            NotShown::NoPlace => NO_PLACE.to_owned(),
            why => {
                let why = self.why_not_there(place, why);
                errors::sentence(&format!("You have no place there: {why}"))
            }
        };
        self.show_toast(said, None, cx);
        self.redraw_modal(cx);
        cx.notify();
    }

    /// There was no place to have at the table Play led to: the card says why. A game that's
    /// only played at a table has none here, so it closes again.
    pub(super) fn no_place_there(&mut self, place: GamePlace, cx: &mut Context<Self>) {
        let elsewhere = self.client.shown_game() != Some(place);
        let games = self.client.games();
        let mut games = games.iter();
        if elsewhere && games.any(|g| g.id == place.game && super::needs_table(g)) {
            self.client.stop_game(place.game);
        }
        self.show_toast(NO_PLACE, None, cx);
        self.redraw_modal(cx);
    }
}

fn unix_ms(at: OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}
