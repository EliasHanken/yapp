//! How a game inside YAPP looks: our bar, where no game can draw, its place, and a line that
//! says who has your keys. One surface with the chat beside it: a hairline between them, and
//! no frame or title of its own.

use gpui::{
    AnyElement, App, Bounds, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, ModifiersChangedEvent, MouseButton, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use yapp_client_core::{GameNow, GamePlace};
use yapp_domain::GameId;
use yapp_protocol::http::UserDto;

use super::super::row::Act;
use super::super::why;
use crate::call_button::Tip;
use crate::details::STACKED;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::room_row::all_of;
use crate::shell::{CloseTopmost, Shell};
use crate::stage::{Brings, MenuOf, TileAction, TileId, named};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::icon_button::IconButton;
use crate::ui::keycap::keycap;
use crate::ui::menu::{Edge, Opener};
use crate::ui::problem::alert;

/// The line under the game keeps its height, whatever it says.
const FOOT: f32 = 31.0;
/// Round the stand-in.
const AROUND: f32 = 16.0;
/// A player's picture in the bar, the ring that cuts it out of the next, and how far one lies
/// over the other.
const FACE: f32 = 22.0;
const RING: f32 = 2.0;
const CLOSE_BY: f32 = 3.0;

/// How it goes with it, in its place, while there's no picture of it.
fn in_its_place(name: &str, now: GameNow, picture: bool) -> Option<String> {
    match now {
        GameNow::Fetching => Some("Getting it…".to_owned()),
        GameNow::Opening => Some(format!("Opening {name}…")),
        // From its own window back into YAPP.
        GameNow::Open if !picture => Some(format!("Opening {name}…")),
        GameNow::Stopped(stop) => Some(why(stop)),
        GameNow::Closed => Some("It closed".to_owned()),
        GameNow::Open => None,
    }
}

/// Where the game's own picture will be: squares, the same on every system.
fn stand_in(one: Hsla, other: Hsla) -> Div {
    let squares = canvas(
        |_, _, _| {},
        move |room, _, window, _| {
            let side = (room.size.width.min(room.size.height) / 8.0).floor();
            let corner = room.center() - point(side, side) * 4.0;
            for nth in 0..64 {
                let (column, row) = (nth % 8, nth / 8);
                let colour = if (column + row) % 2 == 0 { one } else { other };
                let at = corner + point(side * column as f32, side * row as f32);
                window.paint_quad(fill(Bounds::new(at, size(side, side)), colour));
            }
        },
    );
    div()
        .debug_selector(|| "game-stand-in".into())
        .size_full()
        .child(squares.size_full())
}

impl Shell {
    fn picture_of_the_game(&self) -> Div {
        let c = self.theme.colors;
        stand_in(c.muted.opacity(0.35), c.muted.opacity(0.15))
    }

    /// Your game on its tile: small, or its sign when there's no picture of it.
    pub(crate) fn render_small_game(&self, cx: &App) -> AnyElement {
        let game = self.game_here().map(|it| it.place.game);
        let now = game.map(|game| self.client.game_now(game));
        match now {
            // The real one is as large as its place, and in one place at a time.
            Some(GameNow::Open) if super::real::is_stand_in(cx) => {
                (self.picture_of_the_game().p(px(6.0))).into_any_element()
            }
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Game, 28.0, self.theme.colors.muted))
                .into_any_element(),
        }
    }

    /// Your game, filling the main area.
    pub(crate) fn render_large_game(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let place = self.game_here()?.place;
        let brings = self.brings(TileId::Game(self.client.user_id()))?;
        let now = self.client.game_now(place.game);
        let no_picture = !self.has_a_picture(place.game, cx);
        let says = in_its_place(&brings.name, now, !no_picture);
        let c = self.theme.colors;
        let name = SharedString::from(brings.name.clone());
        let players = self.players_at(place);
        let names: Vec<String> = players.iter().map(|p| p.display_name.clone()).collect();
        let view = div()
            .id("large-game")
            .debug_selector(|| "large-game".into())
            .role(Role::Region)
            .aria_label(SharedString::from(format!("{name}, the game")))
            .when(!names.is_empty(), |d| {
                d.aria_description(SharedString::from(format!("At it: {}", all_of(&names))))
            });
        let view = self
            .large_with_menu(view, &brings, cx)
            .on_action(
                cx.listener(|this, _: &CloseTopmost, window, cx| this.escape_in_game(window, cx)),
            )
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .child(self.render_game_bar(&brings, &name, &players, now, cx))
            .child(match says {
                Some(says) => self.render_no_game(place, &name, says, now, cx),
                None => self.render_game_area(&name, cx).into_any_element(),
            })
            .child(match self.asks_about_your_game(place.game) {
                true => self.render_game_question(place.game, &name, cx),
                false => self.render_game_foot(now, no_picture),
            });
        Some(view.into_any_element())
    }

    /// Who sits at `place`'s game, as far as their names are known.
    fn players_at(&self, place: GamePlace) -> Vec<UserDto> {
        let games = self.client.games_played_in(place.channel).into_iter();
        let players = games
            .filter(|here| here.game.id == place.game)
            .flat_map(|here| here.players);
        players
            .filter_map(|id| self.client.known_user(id))
            .collect()
    }

    /// Escape in our bar or in the game: first the keys come back, then it's put away.
    fn escape_in_game(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.take_keys_back(window, cx) {
            return;
        }
        self.escape_outside_composer(window, cx);
        // From a button of our bar, which isn't there any more.
        if self.large_game_here().is_none() {
            self.keys_after_you_closed(window, cx);
        }
    }

    /// The first few of those at it, as their pictures are beside a message, close together.
    fn render_players(&mut self, players: &[UserDto], cx: &mut Context<Self>) -> Div {
        let faces: Vec<AnyElement> = (players.iter().take(STACKED).enumerate())
            .map(|(i, player)| {
                div()
                    .rounded(px(FACE * 0.3 + RING))
                    .border_2()
                    .border_color(self.theme.colors.bg)
                    .when(i > 0, |d| d.ml(px(-CLOSE_BY - 2.0 * RING)))
                    .child(self.render_avatar(player, FACE, cx))
                    .into_any_element()
            })
            .collect();
        div().flex_none().mx(px(-RING)).flex().children(faces)
    }

    fn render_game_bar(
        &mut self,
        brings: &Brings,
        name: &SharedString,
        players: &[UserDto],
        now: GameNow,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let id = TileId::Game(self.client.user_id());
        let alone = self.picture_alone();
        let faces = (!players.is_empty()).then(|| self.render_players(players, cx));
        // Nothing else says so while it has the window to itself.
        let call = (alone && self.client.voice_here().is_some()).then(|| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .children(self.render_small_sign())
        });
        let microphone = call
            .is_some()
            .then(|| self.render_microphone("game-voice", Tip::Tooltip, cx));
        let stop = self.stop_yours("game-stop", cx).filter(|_| alone);
        let button = |at, glyph, action, keys: Option<&'static str>, cx: &mut Context<Self>| {
            let (_, words) = named(action);
            let button = IconButton::new(at, glyph, words);
            let button = match keys {
                Some(keys) => button.shortcut(keys),
                None => button,
            };
            button.build(&t).on_click(
                cx.listener(move |this, _, window, cx| this.tile_does(id, action, window, cx)),
            )
        };
        let out = now.is_on().then(|| {
            let (glyph, _) = named(TileAction::PopOut);
            button("game-out", glyph, TileAction::PopOut, None, cx)
        });
        let (glyph, action) = match alone {
            true => (Icon::Shrink, TileAction::TheRestToo),
            false => (Icon::Enlarge, TileAction::OnlyThis),
        };
        let only = keys::ONLY_PICTURE.shown();
        let only = button("game-only", glyph, action, Some(only), cx);
        let leave = match now.is_on() {
            true => "Leave",
            false => "Close",
        };
        div()
            .id("game-bar")
            .debug_selector(|| "game-bar".into())
            .role(Role::Toolbar)
            .aria_label(SharedString::from(format!("{name}, what you can do")))
            .flex_none()
            .h(px(t.layout.header_height))
            .pl(px(14.0))
            .pr(px(10.0))
            .flex()
            .items_center()
            .gap(px(9.0))
            .border_b_1()
            .border_color(c.line)
            .bg(c.bg)
            .child(icon(Icon::Game, t.layout.icon, c.accent_text))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .children(faces)
            .children(call)
            .child(div().flex_1())
            .children(stop)
            .children(microphone)
            .children(out)
            .child(only)
            .child(self.render_game_more(brings, cx))
            .child(
                secondary_button("game-leave", leave, &t)
                    .debug_selector(|| "game-leave".into())
                    .aria_label(SharedString::from(format!("{leave} {name}")))
                    .flex_none()
                    .on_click(cx.listener(|this, _, window, cx| this.leave_your_game(window, cx))),
            )
    }

    /// More, which opens its menu under itself: also what has no button here.
    fn render_game_more(&self, brings: &Brings, cx: &mut Context<Self>) -> Div {
        let of = MenuOf::tile(brings);
        let by_it = self.tile_menu.opener() == Some(Opener::Button);
        let menu = by_it.then(|| self.render_tile_menu_along(Edge::Right, brings, cx));
        div()
            .debug_selector(|| "game-more".into())
            .flex_none()
            .relative()
            .child(
                IconButton::new("game-more", Icon::More, "More")
                    .build(&self.theme)
                    .on_click(cx.listener(move |this, click, window, cx| {
                        this.tile_menu.button_clicked(of.clone(), click, window, cx);
                        cx.notify();
                    })),
            )
            .children(menu.flatten())
    }

    /// The game's own place. A click or Enter on it gives the game your keys.
    fn render_game_area(&mut self, name: &SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = self.theme.colors;
        let hears = self.game_inside.hears;
        let real = self.render_real_game(cx);
        div()
            .id("game-area")
            .debug_selector(|| "game-area".into())
            .role(Role::Application)
            .aria_label(SharedString::from(format!(
                "{name}. A screen reader finds nothing in it"
            )))
            .aria_description("Enter gives it your keys, and Escape gives them back.")
            .track_focus(&self.game_inside.area)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    // Every press there is the game's.
                    cx.stop_propagation();
                    this.give_keys(window, cx);
                }),
            )
            .on_key_down(cx.listener(|this, press: &KeyDownEvent, window, cx| {
                let keys = press.keystroke.modifiers;
                match this.game_inside.hears {
                    // Those YAPP keeps ([`crate::keys::GAME_HAS_THEM`]).
                    true if keys.secondary(cx) => this.game_hears_key(),
                    true => {
                        cx.stop_propagation();
                        this.game_hears_key();
                    }
                    false if press.keystroke.key == "enter" && !keys.modified() => {
                        cx.stop_propagation();
                        this.give_keys(window, cx);
                    }
                    false => {}
                }
            }))
            .on_key_up(cx.listener(|this, _, _, _| this.game_hears_key_up()))
            .on_modifiers_changed(cx.listener(|this, held: &ModifiersChangedEvent, _, _| {
                this.game_hears_modifiers(held.modifiers)
            }))
            .relative()
            .flex_1()
            .min_h_0()
            .when(real.is_none(), |d| d.p(px(AROUND - 1.0)))
            // Only by Tab: once it has your keys, the line under it says so.
            .border_1()
            .border_color(gpui::transparent_black())
            .when(!hears, |d| {
                d.focus_visible(|s| s.border_color(c.focus_ring))
            })
            .child(match real {
                Some(real) => real,
                None if super::real::is_stand_in(cx) => {
                    self.picture_of_the_game().into_any_element()
                }
                None => {
                    let says = "Its picture can't be shown here. Pop it out to see it.";
                    let said = alert(says).text_color(c.muted).child(says);
                    said.into_any_element()
                }
            })
            .child(self.measure_its_place(cx))
    }

    /// In its place while there's no picture: how it goes, and once it stopped, a way on.
    fn render_no_game(
        &self,
        place: GamePlace,
        name: &SharedString,
        says: String,
        now: GameNow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let again = (!now.is_on()).then(|| {
            primary_button("game-again", "Play again", true, &t)
                .aria_label(SharedString::from(format!("Play {name} again")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.do_with_game(Act::PlayAgain, place, window, cx)
                }))
        });
        let c = t.colors;
        div()
            .id("game-says-how")
            // The keys stay here when it ends: Play again is one Tab further.
            .role(Role::Group)
            .aria_label(name.clone())
            .track_focus(&self.game_inside.area)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|s| s.border_color(c.focus_ring))
            .relative()
            .flex_1()
            .min_h_0()
            .px(Theme::space(4))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(3))
            .text_center()
            .text_color(t.colors.soft)
            .child(
                div()
                    .id("game-says")
                    .role(Role::Status)
                    .aria_label(SharedString::from(says.clone()))
                    .max_w(px(420.0))
                    .child(says),
            )
            .children(again)
            .child(self.measure_its_place(cx))
            .into_any_element()
    }

    /// The line under the game: ours, whatever the game shows.
    fn game_foot(&self) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        div()
            .id("game-foot")
            .debug_selector(|| "game-foot".into())
            .flex_none()
            .h(px(FOOT))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .border_t_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_size(px(t.size.small))
            .text_color(c.muted)
    }

    /// It doesn't answer: whether to wait for it or to close it.
    fn render_game_question(
        &self,
        game: GameId,
        name: &SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let small =
            |button: Stateful<Div>| button.flex_none().py(px(2.0)).text_size(px(t.size.small));
        let asks = SharedString::from(format!("{name} doesn't answer."));
        self.game_foot()
            .child(
                alert(asks.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(t.colors.text)
                    .child(asks),
            )
            .child(
                small(secondary_button("game-wait", "Wait", &t))
                    .aria_label(SharedString::from(format!("Wait for {name}")))
                    .on_click(cx.listener(move |this, _, _, cx| this.wait_for_your_game(game, cx))),
            )
            .child(
                small(secondary_button("game-close", "Close it", &t))
                    .aria_label(SharedString::from(format!("Close {name}")))
                    .on_click(cx.listener(|this, _, window, cx| this.leave_your_game(window, cx))),
            )
    }

    /// Who has your keys.
    fn render_game_foot(&self, now: GameNow, no_picture: bool) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let esc = || keycap(keys::CLOSE.shown(), &t).text_color(c.text);
        let says = |words: &'static str| div().min_w_0().truncate().child(words);
        let foot = self.game_foot();
        if no_picture {
            return foot;
        }
        match (now, self.game_inside.hears) {
            (GameNow::Open, true) => foot
                .role(Role::Status)
                .aria_label("Your keys go to the game. Escape gives them back.")
                .child(div().debug_selector(|| "keys-to-game".into()))
                .child(says("Your keys go to the game."))
                .child(esc())
                .child(says("gives them back.")),
            (GameNow::Open, false) => foot.child(says("Click the game to give it your keys.")),
            _ => foot,
        }
    }

    /// Whether `game` says in its own place how it ended.
    pub(in crate::games) fn its_place_says_it(&self, game: GameId) -> bool {
        self.large_game_here() == Some(game) && !self.page_open() && !self.window_covered()
    }
}
