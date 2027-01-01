//! The tile of something shared in your call, a screen or a terminal, whoever shares it:
//! closed, with Watch; opened, its picture with its buttons over a corner; yours put away,
//! grey in its place with Show and Stop sharing. All of it from what the tile brings
//! ([`Brings`]); only the picture is its kind's own.

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::YourTerminal;

use super::kinds::{Brings, Kind, Shown, StaysIn, TileAction, TileId, WITH_SOUND};
use super::tile_menu::{MenuOf, named, pop_out_named};
use super::{Detail, LABEL_INSET, TileSize, tile_label};
use crate::icons::{Icon, icon};
use crate::one_sign::{LEAST, Said, says_it_all};
use crate::pop_out::Target;
use crate::share::PICKING;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::terminal_screen::{YOUR_TERMINAL, terminal_name};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button, secondary_button};
use crate::ui::focus::{keeps_focus, reachable};
use crate::ui::icon_button::IconButton;
use crate::ui::menu::Opener;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::watchers::{
    SHOWS_SHORT, Watchers, YOUR_NAME_SHOWS, render_beside, render_while_it_has_keys,
};

/// The tile of something shared, pointed at.
const SHARED: &str = "shared-tile";

/// What popping out a share you don't watch yet does.
const IN_ITS_OWN: &str = "Watch it in a window of its own";

/// Why a terminal stays in the call.
const NO_TERMINAL_OUT: &str = "A shared terminal can't be popped out yet.";

/// What your own share's tile says while you've hidden it.
pub(crate) const HIDDEN_FOR_YOU: &str = "Hidden for you. Others still see it.";

/// Said there where [`PICKING`] has no room.
const PICKING_SHORT: &str = "Picking…";

/// What a grey tile has room for: narrow ones lose the second button first, then the
/// sentence, the icon and the name. Under the smallest size with a button, a press on
/// the tile is that button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GreyTile {
    pub icon: bool,
    pub name: bool,
    pub sentence: bool,
    /// How many of its buttons.
    pub buttons: usize,
}

/// A tile of yours this wide has the button for its sound beside the others.
const ROOM_FOR_SOUND: f32 = 220.0;

/// How high a label is, with the gap over it.
const LABEL_HIGH: f32 = 26.0;

/// What `tile` says besides its name, over its label, which stands `inset` from the edges.
pub(crate) fn said_over(inset: f32, tile: &Brings, t: &Theme) -> Option<Div> {
    let each = |said: &Said| {
        div()
            .flex_none()
            .px(Theme::space(2))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .bg(t.colors.bg.opacity(0.9))
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::SEMIBOLD)
            .child(said.render(t))
    };
    let all = div()
        .absolute()
        .left(px(inset))
        .bottom(px(inset + LABEL_HIGH))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(2.0));
    (!tile.said.is_empty()).then(|| all.children(tile.said.iter().map(each)))
}

/// The button named `id` that pops `tile` out, or says why it can't be done now: there a
/// press says so too.
pub(crate) fn pop_out_button(id: impl Into<ElementId>, tile: &Brings) -> IconButton {
    let (glyph, label) = pop_out_named(tile);
    let button = IconButton::new(id, glyph, label);
    match (tile.stays_in, tile.shown) {
        (Some(stays), _) => button.hint(stays.why).not_yet(),
        (None, Shown::Closed) => button.hint(IN_ITS_OWN),
        (None, _) => button,
    }
}

impl GreyTile {
    /// `warned`: something may not be as you think, which needs the icon's room.
    pub(super) fn in_tile(size: TileSize, warned: bool) -> GreyTile {
        let (detail, high) = (size.detail(), size.height);
        let labelled = detail != Detail::Sign;
        GreyTile {
            icon: match labelled {
                true => high >= 96.0 && !warned,
                false => high > 40.0,
            },
            name: labelled && high >= 62.0,
            sentence: detail == Detail::All && high > 150.0 && !warned,
            // Where the line at the top is away for the tile, it has Stop.
            buttons: match (labelled, size.width >= LEAST.width) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            },
        }
    }
}

/// What the place of a share you still pick has room for: Cancel goes last, and the words get
/// short before they'd push it out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PickingTile {
    icon: bool,
    words: Option<&'static str>,
    cancel: bool,
}

impl PickingTile {
    /// `whole`: the words where there's room, [`PICKING`].
    fn in_tile(size: TileSize, whole: &'static str) -> PickingTile {
        let cancel = size.detail() != Detail::Sign;
        // A letter and a line of the words, Cancel, and what's around and between them.
        const LETTER: f32 = 6.6;
        const LINE: f32 = 20.0;
        const CANCEL: f32 = 28.0;
        const ICON: f32 = 26.0;
        let across = ((size.width - 14.0) / LETTER).max(1.0);
        let lines = |words: &str| (words.chars().count() as f32 / across * 1.15).ceil();
        let left = size.height - 14.0 - CANCEL;
        let words = [whole, PICKING_SHORT].into_iter();
        let words = words.filter(|words| cancel && lines(words) * LINE + 4.0 <= left);
        let words = words.max_by_key(|words| words.len());
        let taken = words.map_or(0.0, |words| lines(words) * LINE + 4.0);
        PickingTile {
            icon: !cancel || (words.is_some() && taken + ICON <= left),
            words,
            cancel,
        }
    }
}

impl Shell {
    /// What the tile `id` brings now; `None` if it isn't on the stage of your call.
    pub(crate) fn brings(&self, id: TileId) -> Option<Brings> {
        let me = self.client.user_id();
        let user = id.whose();
        // A person's menu is their own (`person_menu`), and it's what asks for a face.
        let menu_open = matches!(id, TileId::Person(_))
            || self.tile_menu.target().is_some_and(|open| open.is_of(id));
        let bare = Brings {
            quieter: self.client.quieter_shares(),
            bigger: self.stage_look.size_to_change(id),
            throws: self.can_throw_at(id),
            moves: self.stage_look.moves(id, menu_open),
            ..Brings::bare(id, user == me, self.picture_alone())
        };
        // It needs no call.
        if let TileId::Game(_) = id {
            return self.game_brings(bare);
        }
        let people = self.client.voice_in(self.client.voice_here()?);
        let shown = |large: bool, open: bool| match (open, large) {
            (true, true) => Shown::Large,
            (true, false) => Shown::Small,
            (false, _) if user == me => Shown::Hidden,
            (false, _) => Shown::Closed,
        };
        Some(match id {
            TileId::Share(id) => {
                let shares = self.share_tiles_in(&people).into_iter();
                let share = shares.into_iter().find(|share| share.id == id)?;
                let large = self.enlarged_share_here().is_some_and(|l| l.id == id);
                let out = Target::Share(id);
                // The second of two has no sound.
                let sounds = !id.slot.is_second();
                let sound = (share.yours && sounds).then(|| self.your_sound_switch());
                let heard = share.watching && !share.yours && sounds;
                Brings {
                    kind: Kind::Share,
                    name: self.share_title(share),
                    shown: match (self.popped_out(out), share.blocked) {
                        _ if share.picking => Shown::Picking,
                        (true, _) => Shown::Out,
                        (_, true) => Shown::Blocked,
                        _ => shown(large, share.watching),
                    },
                    pops_out: self.can_pop_out(out),
                    stays_in: self.stays_in(out),
                    another: (share.yours).then(|| self.another_share()).flatten(),
                    switches: share.yours && self.may_switch(id.slot),
                    said: match share.yours && !share.picking {
                        true => self.said_on_tile(id.slot, sound.as_ref().and_then(Option::as_ref)),
                        false => Vec::new(),
                    },
                    sound: sound.flatten(),
                    with_sound: share.with_sound && !share.blocked,
                    volume: heard.then(|| self.client.share_volume(user)),
                    // Nobody's picture is shown, so nothing is said of it either.
                    watched_by: (self.share_watched_by(id)).filter(|_| !share.blocked),
                    name_shows: self.client.says_who_watches(),
                    ..bare
                }
            }
            TileId::Terminal(_) => {
                self.terminal_tiles_in(&people)
                    .contains(&user)
                    .then_some(())?;
                let name = || terminal_name(&self.name_in_call(user));
                let watchers = match self.client.your_terminal() {
                    YourTerminal::On { watchers } if user == me => Some(watchers),
                    _ => None,
                };
                let large = self.opened_terminal_here() == Some(user);
                Brings {
                    kind: Kind::Terminal,
                    name: match user == me {
                        true => YOUR_TERMINAL.to_owned(),
                        false => name(),
                    },
                    shown: shown(large, self.has_open_terminal(user)),
                    stays_in: Some(StaysIn::always(NO_TERMINAL_OUT)),
                    watched_by: watchers.map(|users| {
                        Watchers::named(users.iter().map(|u| self.name_of_watcher(*u)).collect())
                    }),
                    ..bare
                }
            }
            // Said above.
            TileId::Game(_) => return None,
            TileId::Person(_) => {
                // Someone being called has one too.
                let there = people.iter().any(|seat| seat.user_id == user);
                (there || self.stage_look.has_tile(id)).then_some(())?;
                Brings {
                    kind: match self.drawn_cameras().contains(&user) {
                        true => Kind::Camera,
                        false => Kind::Face,
                    },
                    name: self.name_in_call(user),
                    shown: shown(self.enlarged_camera_here() == Some(user), true),
                    ..bare
                }
            }
        })
    }

    /// Whether `click` is the second of a double-click whose first made a tile large: the
    /// next one in the strip has come under the pointer.
    pub(crate) fn made_large_already(&self, click: &ClickEvent) -> bool {
        click.click_count() > 1 && self.large_tile().is_some()
    }

    /// What fills the main area of your call, if something does.
    pub(crate) fn large_tile(&self) -> Option<TileId> {
        let game = self.large_game_here();
        let game = game.map(|_| TileId::Game(self.client.user_id()));
        let share = || self.enlarged_share_here().map(|t| TileId::Share(t.id));
        let camera = || self.enlarged_camera_here().map(TileId::Person);
        let terminal = || self.opened_terminal_here().map(TileId::Terminal);
        game.or_else(share).or_else(camera).or_else(terminal)
    }

    /// The tile `id`, something shared.
    pub(super) fn render_shared_tile(
        &mut self,
        id: TileId,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tile) = self.brings(id) else {
            return div().into_any_element();
        };
        let drawn = match tile.shown {
            Shown::Out => return self.render_place_of(&tile, size, cx),
            Shown::Hidden => self.render_grey(&tile, size, cx),
            Shown::Picking => self.render_picking(&tile, size, cx),
            _ => self.render_shown(&tile, size, cx),
        };
        self.with_tile_menu(drawn, &tile, cx).into_any_element()
    }

    /// Where a share was that is in a window of its own now.
    fn render_place_of(&self, tile: &Brings, size: TileSize, cx: &mut Context<Self>) -> AnyElement {
        let TileId::Share(share) = tile.id else {
            return div().into_any_element();
        };
        let out = Target::Share(share);
        let name = div().min_w_0().truncate().child(tile.name.clone());
        let labelled = size.detail() != Detail::Sign;
        let label = labelled.then(|| tile_label(size, &self.theme).child(name));
        let place = self.render_popped_out(out, &tile.name, size, label, cx);
        self.with_place_menu(place, out, &tile.name, cx)
    }

    /// The bare tile: its size and place in the row of things to reach.
    fn frame(&self, id: TileId, size: TileSize) -> Stateful<Div> {
        div()
            .id(id.part("tile"))
            .debug_selector(move || match id {
                TileId::Share(share) if share.slot.is_second() => "second-share-tile".to_owned(),
                TileId::Share(_) => "share-tile".to_owned(),
                TileId::Terminal(user) => format!("terminal-{user}"),
                TileId::Person(user) => format!("tile-{user}"),
                TileId::Game(_) => "game-tile".to_owned(),
            })
            .relative()
            .w(px(size.width))
            .h(px(size.height))
            .rounded(px(self.theme.radius.md))
            .border_1()
            .border_color(self.theme.colors.line)
    }

    /// `frame`, which does what a press on `tile` does, if anything. Too small to say that
    /// your name will show, it opens its menu, which says so before Watch.
    fn pressed(
        &self,
        frame: Stateful<Div>,
        tile: &Brings,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let c = self.theme.colors;
        let id = tile.id;
        let Some((action, does)) = tile.press() else {
            return keeps_focus(self.stage_look.with_keys(frame, id))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{}, blocked", tile.name)));
        };
        let menu = (tile.asks_in_its_menu(size)).then(|| MenuOf::tile(tile));
        let does = match menu {
            Some(_) => "open its menu",
            None => does,
        };
        self.stage_look
            .with_keys(frame, id)
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{}, {does}", tile.name)))
            .when_some(tile.described(), |d, words| d.aria_description(words))
            .map(reachable)
            .cursor_pointer()
            .hover(|s| s.border_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, click, window, cx| {
                if this.made_large_already(click) {
                    return;
                }
                match &menu {
                    Some(of) => this.tile_menu_pressed(of.clone(), click, window, cx),
                    None => this.tile_does(id, action, window, cx),
                }
            }))
    }

    /// Someone's, or yours while you see it: its picture, or its sign and why there's none.
    fn render_shown(
        &mut self,
        tile: &Brings,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let detail = size.detail();
        let inside = match (tile.shown, tile.kind.readable_in(size)) {
            (Shown::Closed, _) => {
                let hint = tile.asks_for_your_name().then_some(SHOWS_SHORT);
                self.render_sign(tile.kind.sign(), Some("Watch"), hint, size)
            }
            (Shown::Blocked, _) => {
                self.render_sign(Icon::Block, Some("You blocked them"), None, size)
            }
            (_, false) => self.render_sign(tile.kind.sign(), None, None, size),
            // No room for why it isn't shown.
            _ if !size.roomy() && self.not_drawn_for_you(tile.id) => {
                self.render_sign(tile.kind.sign(), None, None, size)
            }
            (_, true) => self.render_shared_picture(tile, cx),
        };
        let over = (tile.kind == Kind::Share).then(|| self.over_picture(tile.id, Fit::Whole, cx));
        let frame = self
            .frame(tile.id, size)
            .overflow_hidden()
            .group(SHARED)
            .bg(t.colors.rail);
        let label = (detail != Detail::Sign).then(|| self.render_shared_label(tile, size));
        let by_keys = (tile.described()).map(|words| {
            let keys = self.stage_look.keys_of(tile.id);
            render_while_it_has_keys(words, keys, size, &t)
        });
        // Opened, its buttons have hints of their own, and its label says who watches.
        // And closed, nothing that stands on it already.
        let hint = tile.described().filter(|_| tile.shown == Shown::Closed);
        let hint = hint.filter(|words| words != YOUR_NAME_SHOWS || !size.has_a_line());
        self.pressed(frame, tile, size, cx)
            .when_some(hint, |d, words| d.tip(Tooltip::builder(words, t)))
            .child(inside)
            .children(over)
            .children(self.render_tile_buttons(tile, size, cx))
            .children(label)
            .children(
                size.roomy()
                    .then(|| said_over(LABEL_INSET, tile, &t))
                    .flatten(),
            )
            .children(by_keys)
    }

    /// Whether `id` is a share of yours that has YAPP in it, which would show itself over and
    /// over.
    fn not_drawn_for_you(&self, id: TileId) -> bool {
        match id {
            TileId::Share(share) => {
                share.user == self.client.user_id()
                    && self.client.your_share_shows_this_app(share.slot)
            }
            _ => false,
        }
    }

    /// What's shared, as its kind draws it.
    fn render_shared_picture(&mut self, tile: &Brings, cx: &mut Context<Self>) -> AnyElement {
        match tile.id {
            TileId::Terminal(user) => self.render_small_terminal(user, cx),
            TileId::Game(_) => self.render_small_game(cx),
            TileId::Share(share) => {
                self.render_share_video(share, tile.yours, &tile.name, true, cx)
            }
            // Drawn with the people (`camera_view.rs`).
            TileId::Person(_) => div().into_any_element(),
        }
    }

    /// `sign` in the middle of the tile, with `words` under it, and a `hint` under those,
    /// where there's room.
    fn render_sign(
        &self,
        sign: Icon,
        words: Option<&'static str>,
        hint: Option<&'static str>,
        size: TileSize,
    ) -> AnyElement {
        let t = self.theme;
        let high = if size.roomy() { 28.0 } else { 16.0 };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(2))
            .when(size.detail() != Detail::Sign, |d| d.pb(Theme::space(4)))
            .child(icon(sign, high, t.colors.muted))
            .children(words.filter(|_| size.roomy()).map(|words| {
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.colors.text)
                    .child(words)
            }))
            .children(hint.filter(|_| size.has_a_line()).map(|hint| {
                div()
                    .debug_selector(|| "your-name-shows".into())
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted)
                    .child(hint)
            }))
            .into_any_element()
    }

    /// Whose it is, whether it has sound, and who watches it.
    fn render_shared_label(&self, tile: &Brings, size: TileSize) -> Div {
        let t = self.theme;
        let place = match tile.kind {
            Kind::Terminal => "terminal-connection",
            _ => "share-connection",
        };
        let watchers = tile.watched_by.as_ref();
        let watchers = watchers.and_then(|by| render_beside(by, tile.yours, size.detail(), &t));
        tile_label(size, &t)
            .child(div().min_w_0().truncate().child(tile.name.clone()))
            .children(tile.with_sound.then(|| {
                div()
                    .id("with-sound")
                    .debug_selector(|| "with-sound".into())
                    .flex_none()
                    .child(icon(Icon::Sounds, 12.0, t.colors.muted))
                    .tip(Tooltip::builder(WITH_SOUND, t))
            }))
            .children(watchers)
            .children(self.connection_sign(place, tile.id.whose()))
    }

    /// The buttons over the picture, and More where there's room for all of them.
    fn render_tile_buttons(
        &self,
        tile: &Brings,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let t = self.theme;
        let id = tile.id;
        let detail = size.detail();
        let mut buttons = tile.buttons(detail);
        // On the narrowest with buttons its sound is only in the menu.
        buttons.retain(|action| {
            !matches!(action, TileAction::Sound(_)) || size.width >= ROOM_FOR_SOUND
        });
        let comes = tile.comes(size).map(|_| {
            let button = pop_out_button(id.part("Pop out"), tile);
            // Where nothing else is in its way, in words.
            let button = match (tile.shown, detail) {
                (Shown::Closed, Detail::All) => button.words("Pop out"),
                _ => button,
            };
            self.pops_out_by(button, tile, cx)
        });
        if buttons.is_empty() && comes.is_none() {
            return None;
        }
        let mut drawn: Vec<AnyElement> = Vec::new();
        for action in buttons {
            if let (TileAction::Sound(_), Some(sound)) = (action, &tile.sound) {
                let button = self.render_sound_switch(id.part("sound"), &sound.icon_alone(), cx);
                let button = button.tab_stop(self.stage_look.is_stop(id));
                drawn.push(button.into_any_element());
                continue;
            }
            if action == TileAction::PopOut {
                let button = pop_out_button(id.part("Pop out"), tile);
                drawn.push(self.pops_out_by(button, tile, cx).into_any_element());
                continue;
            }
            let (glyph, label) = named(action);
            let button = IconButton::new(id.part(label), glyph, label);
            let button = match action {
                TileAction::StopSharing => button.tint(t.colors.danger),
                _ => button,
            };
            let button = button
                .build(&t)
                .tab_stop(self.stage_look.is_stop(id))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.tile_does(id, action, window, cx)
                }));
            drawn.push(button.into_any_element());
        }
        if detail == Detail::All && tile.shown == Shown::Small {
            drawn.push(self.render_tile_more(tile, cx));
        }
        let backed = || {
            div()
                .flex()
                .gap(px(2.0))
                .rounded(px(t.radius.sm))
                .bg(t.colors.bg.opacity(0.9))
        };
        // Not seen, it can't be pressed either: a pointer on it is on the tile.
        let comes = comes.map(|button| {
            backed()
                .id(id.part("comes"))
                // Seen too while the keys are on what's in it.
                .focusable()
                .map(keeps_focus)
                .opacity(0.0)
                .group_hover(SHARED, |s| s.opacity(1.0))
                .in_focus(|s| s.opacity(1.0))
                .child(button)
        });
        Some(
            div()
                .absolute()
                .top(Theme::space(1))
                .right(Theme::space(1))
                .flex()
                .gap(px(2.0))
                // Pressed, not dragged.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(comes)
                .children((!drawn.is_empty()).then(|| backed().children(drawn))),
        )
    }

    /// `button`, on the tile of `tile`, pops it out.
    fn pops_out_by(
        &self,
        button: IconButton,
        tile: &Brings,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = tile.id;
        button
            .build(&self.theme)
            .tab_stop(self.stage_look.is_stop(id))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.tile_does(id, TileAction::PopOut, window, cx)
            }))
    }

    /// More, which opens the tile's menu under itself.
    fn render_tile_more(&self, tile: &Brings, cx: &mut Context<Self>) -> AnyElement {
        let of = MenuOf::tile(tile);
        let by_it = self.tile_menu.opener() == Some(Opener::Button);
        let menu = by_it.then(|| self.render_tile_menu(tile, cx)).flatten();
        div()
            .relative()
            .child(
                IconButton::new(tile.id.part("more"), Icon::More, "More")
                    .build(&self.theme)
                    .tab_stop(self.stage_look.is_stop(tile.id))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        cx.stop_propagation();
                        this.tile_menu.button_clicked(of.clone(), click, window, cx);
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    /// The place of yours while you pick what it is: where to do that, and Cancel.
    fn render_picking(
        &self,
        tile: &Brings,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let id = tile.id;
        let has = PickingTile::in_tile(size, PICKING);
        let words = has.words.map(|words| {
            div()
                .max_w_full()
                .text_size(px(t.size.caption))
                .text_color(c.text)
                .child(words)
        });
        let cancel = has.cancel.then(|| {
            secondary_button(id.part("cancel"), "Cancel", &t)
                .debug_selector(|| "cancel-picking".into())
                .tab_stop(self.stage_look.is_stop(id))
                .flex_none()
                .px(px(11.0))
                .py(px(3.0))
                .text_size(px(t.size.caption))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.tile_does(id, TileAction::CallOff, window, cx)
                }))
        });
        let says = format!("{}. {PICKING}", tile.name);
        let frame = self
            .stage_look
            .with_keys(self.frame(id, size), id)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .when(has.words != Some(PICKING), |d| {
                d.tip(Tooltip::builder(PICKING, t))
            });
        let frame = match has.cancel {
            true => keeps_focus(frame)
                .role(Role::Group)
                .aria_label(SharedString::from(says)),
            // Too small for a button: a press opens its menu, which has it.
            false => {
                let of = MenuOf::tile(tile);
                reachable(frame)
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{says}, open its menu")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, click, window, cx| {
                        this.tile_menu_pressed(of.clone(), click, window, cx)
                    }))
            }
        };
        frame
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(1))
            .p(px(6.0))
            .bg(c.hover)
            .border_dashed()
            .text_center()
            .children(has.icon.then(|| icon(Icon::Share, 22.0, c.muted)))
            .children(words)
            .children(cancel)
    }

    /// Yours while you've hidden it from yourself: grey, in its place, saying that others
    /// still see it, with Show and Stop sharing. Show only draws it for you again.
    fn render_grey(&self, tile: &Brings, size: TileSize, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let id = tile.id;
        // On a smaller one they'd push its name out, and the line at the top is there for them.
        let said = tile.said.iter().filter(|_| says_it_all(size));
        let said: Vec<_> = said.map(|said| said.render(&t)).collect();
        let has = GreyTile::in_tile(size, !said.is_empty());
        let small = |button: Stateful<Div>, action, cx: &mut Context<Self>| {
            button
                .tab_stop(self.stage_look.is_stop(id))
                .flex_none()
                .px(px(11.0))
                .py(px(3.0))
                .text_size(px(t.size.caption))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.tile_does(id, action, window, cx)
                }))
        };
        let show = primary_button(id.part("show"), "Show", true, &t);
        let stop = danger_button(id.part("stop"), "Stop sharing", &t);
        let buttons = [
            small(show, TileAction::Show, cx),
            small(stop, TileAction::StopSharing, cx),
        ];
        let frame = self
            .frame(id, size)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(1))
            .p(px(6.0))
            .bg(c.hover)
            .border_dashed()
            .text_center();
        let name = &tile.name;
        let frame = match has.buttons {
            // Too small for a button: the tile is Show.
            0 => self.pressed(frame, tile, size, cx),
            _ => keeps_focus(self.stage_look.with_keys(frame, id))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{name}. {HIDDEN_FOR_YOU}")))
                .when_some(tile.described(), |d, words| d.aria_description(words)),
        };
        frame
            .children(has.icon.then(|| icon(Icon::Hide, 22.0, c.muted)))
            .children(has.name.then(|| {
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(name.clone())
            }))
            .children(said)
            .children(has.sentence.then(|| {
                div()
                    .max_w_full()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(HIDDEN_FOR_YOU)
            }))
            .children((has.buttons > 0).then(|| {
                div()
                    .flex()
                    .justify_center()
                    .gap(Theme::space(2))
                    .pt(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(buttons.into_iter().take(has.buttons))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::PICKING_ON_EACH;

    #[test]
    fn the_place_of_one_being_picked_keeps_cancel_longest() {
        for whole in PICKING_ON_EACH {
            let tile = |width, height| PickingTile::in_tile(TileSize { width, height }, whole);
            let all = PickingTile {
                icon: true,
                words: Some(whole),
                cancel: true,
            };
            assert_eq!(tile(260.0, 146.0), all, "{whole}");
            // Lower: the icon goes first.
            assert_eq!(tile(220.0, 110.0), PickingTile { icon: false, ..all });
            for (width, height) in [(120.0, 68.0), (150.0, 84.0)] {
                let small = tile(width, height);
                assert_eq!((small.words, small.cancel), (Some(PICKING_SHORT), true));
                assert!(!small.icon);
            }
            for (width, height) in [(96.0, 54.0), (110.0, 62.0)] {
                let alone = tile(width, height);
                assert_eq!((alone.words, alone.icon, alone.cancel), (None, false, true));
            }
            let sign = PickingTile {
                icon: true,
                words: None,
                cancel: false,
            };
            assert_eq!(tile(72.0, 40.0), sign);
        }
    }

    #[test]
    fn a_grey_tile_keeps_its_buttons_longest() {
        let tile = |width, height| GreyTile::in_tile(TileSize { width, height }, false);
        let all = GreyTile {
            icon: true,
            name: true,
            sentence: true,
            buttons: 2,
        };
        assert_eq!(tile(311.0, 175.0), all);
        // Lower: the sentence goes first.
        let lower = tile(260.0, 146.0);
        assert_eq!((lower.sentence, lower.buttons), (false, 2));
        // Narrower: Stop sharing is in the menu and the bar, Show stays on the tile.
        assert_eq!(tile(201.0, 113.0).buttons, 1);
        assert_eq!(GreyTile::in_tile(LEAST, false).buttons, 2);
        // What may not be as you think has the icon's room, and the sentence's.
        let warned = GreyTile::in_tile(LEAST, true);
        assert_eq!(
            (warned.icon, warned.sentence, warned.buttons),
            (false, false, 2)
        );
        let small = tile(120.0, 68.0);
        assert_eq!((small.icon, small.name, small.buttons), (false, true, 1));
        assert!(!tile(100.0, 56.0).name);
        // Too small for a button: the tile is pressed instead.
        let tiny = tile(72.0, 44.0);
        assert_eq!((tiny.icon, tiny.buttons), (true, 0));
        assert!(!tile(24.0, 18.0).icon);
    }
}
