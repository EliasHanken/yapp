//! The picker (M1.5 slices 2 and 5), for reactions and the composer: search by name or
//! shortcode, browse by category, your recent emoji first, and a skin tone that sticks.
//! From the composer it has stickers too: one search box across emoji and stickers, and
//! tabs (All, Emoji, Stickers) to narrow it. Enter picks the first emoji; Escape closes;
//! the arrows walk what's shown (`emoji_picker/keyboard.rs`).
//! GIFs (M1.5 slice 6) have a tab of their own, with their own search: they come from
//! the server's GIF provider, and its results are never mixed with anything else.

mod keyboard;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use std::path::PathBuf;

use yapp_client_core::ClientHandle;
use yapp_client_core::commands::command_being_typed;
use yapp_client_core::emoji::{self, Emoji, Group, SkinTone, TONES};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::{GifDto, StickerDto};

use crate::composer::ComposeTarget;
use crate::flags;
use crate::gif_shelf::{GifEvent, GifShelf};
use crate::shell::{ModalKind, Shell};
use crate::sticker_shelves::{StickerEvent, StickerShelves};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::focus::keeps_focus;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::grid::Grid;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tabs::Tabs;

pub(crate) use keyboard::{ClosePicker, IntoGrid, PICKER_CONTEXT, PickKind};

/// Search shows at most this many matches.
const MAX_RESULTS: usize = 80;
const CELL: f32 = 36.0;
/// Emoji in one row of the grid.
const ROW: usize = 9;

pub enum EmojiEvent {
    /// An emoji was picked (in your skin tone, where it has tones).
    Picked(String),
    /// A sticker was picked, to send.
    Sticker(StickerDto),
    /// A GIF was picked, for the message; found by `query` (none from trending).
    Gif {
        gif: GifDto,
        query: Option<String>,
        /// Send it at once, not when the message is.
        send: bool,
    },
    Dismiss,
    /// Ask this before doing it (the shell shows the question).
    Confirm(crate::confirm::Confirmation),
}

/// What the picker shows, when it has stickers: everything, or one kind.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Emoji to browse; while searching, matching stickers under the emoji.
    All,
    Emoji,
    Stickers,
    /// GIFs, with their own search box.
    Gifs,
}

/// What the grid shows when the search is empty.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shelf {
    Recent,
    /// The open workspace's custom emoji.
    Workspace,
    Group(Group),
}

/// One emoji in the grid, or suggested above the composer.
#[derive(Clone)]
pub(crate) enum Cell {
    Standard(&'static Emoji),
    /// A workspace custom emoji: its name, and its image if here.
    Custom(String, Option<PathBuf>),
}

impl Cell {
    fn label(&self) -> SharedString {
        match self {
            Cell::Standard(e) => e.name().to_owned().into(),
            Cell::Custom(name, _) => format!(":{name}:").into(),
        }
    }
}

/// A workspace custom emoji the picker offers: its name and its image, if here.
pub(crate) type CustomChoice = (String, Option<PathBuf>);

pub struct EmojiPicker {
    input: Entity<TextInput>,
    client: ClientHandle,
    rt: crate::job::Jobs,
    theme: Theme,
    tone: SkinTone,
    recent: Vec<&'static Emoji>,
    custom: Vec<CustomChoice>,
    shelf: Shelf,
    results: Vec<Cell>,
    /// Stickers, when picking for the composer.
    stickers: Option<Entity<StickerShelves>>,
    /// GIFs, when picking for the composer.
    gifs: Option<Entity<GifShelf>>,
    kind: Kind,
    kinds: Tabs,
    /// The emoji's categories.
    shelves: Tabs,
    tones: Tabs,
    /// The emoji shown.
    grid: Grid,
    /// What the emoji, and the stickers under them, scroll in.
    scroll: ScrollHandle,
    /// Around all of it: Tab stays inside.
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EmojiEvent> for EmojiPicker {}

impl Focusable for EmojiPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.gifs, self.kind) {
            (Some(gifs), Kind::Gifs) => gifs.focus_handle(cx),
            _ => self.input.focus_handle(cx),
        }
    }
}

/// A category's name, as read out and shown.
pub fn group_name(group: Group) -> &'static str {
    match group {
        Group::SmileysAndEmotion => "Smileys and emotion",
        Group::PeopleAndBody => "People and body",
        Group::AnimalsAndNature => "Animals and nature",
        Group::FoodAndDrink => "Food and drink",
        Group::TravelAndPlaces => "Travel and places",
        Group::Activities => "Activities",
        Group::Objects => "Objects",
        Group::Symbols => "Symbols",
        Group::Flags => "Flags",
    }
}

/// What a picker offers besides the standard emoji, and which kind it opens on.
pub(crate) struct Offer {
    /// The open workspace's custom emoji.
    pub custom: Vec<CustomChoice>,
    /// Stickers, when picking for the composer.
    pub stickers: Option<Entity<StickerShelves>>,
    /// GIFs, when picking for the composer.
    pub gifs: Option<Entity<GifShelf>>,
    pub kind: Kind,
}

impl EmojiPicker {
    pub fn new(
        client: ClientHandle,
        rt: crate::job::Jobs,
        theme: Theme,
        offer: Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Offer {
            custom,
            stickers,
            gifs,
            kind,
        } = offer;
        let placeholder = match stickers {
            Some(_) => "Search emoji and stickers",
            None => "Search emoji",
        };
        let input =
            cx.new(|cx| TextInput::new(placeholder, crate::shell::input_colors(&theme), cx));
        let mut subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Changed, _, cx| {
                this.update_query(cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                if this.kind == Kind::Stickers {
                    this.enter_grid(&IntoGrid, window, cx);
                } else if let Some(first) = this.results.first().cloned() {
                    this.pick(first, cx)
                }
            }),
            cx.subscribe_in(&input, window, |_, _, _: &Cancel, _, cx| {
                cx.emit(EmojiEvent::Dismiss)
            }),
        ];
        let scroll = ScrollHandle::new();
        if let Some(stickers) = &stickers {
            stickers.update(cx, |s, _| s.scrolls_in(scroll.clone()));
            subs.push(cx.subscribe_in(
                stickers,
                window,
                |this, _, ev: &StickerEvent, window, cx| match ev {
                    StickerEvent::Picked(sticker) => cx.emit(EmojiEvent::Sticker(sticker.clone())),
                    StickerEvent::Confirm(ask) => cx.emit(EmojiEvent::Confirm(ask.clone())),
                    StickerEvent::LeftAbove => this.left_stickers(window, cx),
                },
            ));
        }
        if let Some(gifs) = &gifs {
            subs.push(cx.subscribe(gifs, |_, _, ev: &GifEvent, cx| {
                cx.emit(match ev {
                    GifEvent::Picked { gif, query, send } => EmojiEvent::Gif {
                        gif: gif.clone(),
                        query: query.clone(),
                        send: *send,
                    },
                    GifEvent::Dismiss => EmojiEvent::Dismiss,
                })
            }));
        }
        let recent = client.recent_emoji();
        let shelf = first_shelf(recent.len(), !custom.is_empty());
        EmojiPicker {
            input,
            tone: client.skin_tone(),
            client,
            rt,
            theme,
            recent,
            custom,
            shelf,
            results: Vec::new(),
            // A kind it has nothing for opens on emoji.
            kind: match kind {
                Kind::All | Kind::Stickers if stickers.is_none() => Kind::Emoji,
                Kind::Gifs if gifs.is_none() => Kind::Emoji,
                kind => kind,
            },
            stickers,
            gifs,
            kinds: Tabs::new(cx),
            shelves: Tabs::new(cx),
            tones: Tabs::new(cx),
            grid: Grid::new(scroll.clone(), cx),
            scroll,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// Whether it has something of `kind` to pick from here.
    fn offers(&self, kind: Kind) -> bool {
        match kind {
            Kind::All | Kind::Stickers => self.stickers.is_some(),
            Kind::Emoji => true,
            Kind::Gifs => self.gifs.is_some(),
        }
    }

    fn searching(&self, cx: &App) -> bool {
        !self.input.read(cx).text().trim().is_empty()
    }

    /// The stickers, while they show under the emoji: on their own tab, or while searching
    /// everything.
    fn stickers_shown(&self, cx: &App) -> Option<Entity<StickerShelves>> {
        self.stickers.clone().filter(|s| match self.kind {
            Kind::Stickers => true,
            Kind::All => self.searching(cx) && s.read(cx).any_match(),
            Kind::Emoji | Kind::Gifs => false,
        })
    }

    fn update_query(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().to_owned();
        let q = query.trim().trim_matches(':').to_lowercase();
        let custom = self
            .custom
            .iter()
            .filter(|(name, _)| !q.is_empty() && name.contains(&q))
            .map(|(name, image)| Cell::Custom(name.clone(), image.clone()));
        let standard = emoji::search(&query, MAX_RESULTS)
            .into_iter()
            .map(Cell::Standard);
        self.results = custom.chain(standard).take(MAX_RESULTS).collect();
        self.grid.begin();
        if let Some(stickers) = &self.stickers {
            stickers.update(cx, |s, cx| s.set_query(&query, cx));
        }
        cx.notify();
    }

    fn pick(&mut self, picked: Cell, cx: &mut Context<Self>) {
        let picked = match picked {
            Cell::Standard(e) => e,
            Cell::Custom(name, _) => return cx.emit(EmojiEvent::Picked(format!(":{name}:"))),
        };
        let chosen = emoji::in_tone(picked, self.tone).as_str().to_owned();
        let (client, used) = (self.client.clone(), chosen.clone());
        // Recents are a convenience: a failed write only loses this one.
        self.rt.spawn(async move {
            let _ = client.note_emoji_used(&used).await;
        });
        cx.emit(EmojiEvent::Picked(chosen));
    }

    fn set_tone(&mut self, tone: SkinTone, cx: &mut Context<Self>) {
        self.tone = tone;
        let client = self.client.clone();
        self.rt.spawn(async move {
            let _ = client.set_skin_tone(tone).await;
        });
        cx.notify();
    }

    /// The emoji shown now, in order.
    fn shown(&self, cx: &App) -> Vec<Cell> {
        if self.kind == Kind::Stickers {
            return Vec::new();
        }
        match (self.searching(cx), self.shelf) {
            (true, _) => self.results.clone(),
            (false, Shelf::Recent) => self.recent.iter().copied().map(Cell::Standard).collect(),
            (false, Shelf::Workspace) => self
                .custom
                .iter()
                .map(|(name, image)| Cell::Custom(name.clone(), image.clone()))
                .collect(),
            (false, Shelf::Group(g)) => emoji::in_group(g).map(Cell::Standard).collect(),
        }
    }

    fn show_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.shelf = shelf;
        self.grid.begin();
        cx.notify();
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let text = |s: &str| div().child(s.to_owned()).into_any_element();
        let recent = (!self.recent.is_empty()).then(|| (Shelf::Recent, text("🕘"), "Recent"));
        let workspace = self.custom.first().map(|(name, image)| {
            let face = match image {
                Some(path) => img(path.clone()).size(px(20.0)).into_any_element(),
                None => text(&name.chars().next().unwrap_or('?').to_string()),
            };
            (Shelf::Workspace, face, "This workspace")
        });
        let groups = Group::iter().map(|g| {
            let face = emoji::in_group(g).next().map_or("?", |e| e.as_str());
            (Shelf::Group(g), text(face), group_name(g))
        });
        let tabs: Vec<_> = recent.into_iter().chain(workspace).chain(groups).collect();
        let shelves: Vec<Shelf> = tabs.iter().map(|(shelf, ..)| *shelf).collect();
        let tabs = tabs
            .into_iter()
            .enumerate()
            .map(|(i, (shelf, face, name))| {
                let active = self.shelf == shelf;
                let tab = div().id(("emoji-tab", i)).aria_label(name);
                self.shelves
                    .tab(tab, active, window, &t)
                    .size(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(t.radius.sm))
                    .text_size(px(t.size.body))
                    .cursor_pointer()
                    .when(active, |d| d.child(here()))
                    .when(!active, |d| d.hover(|s| s.bg(c.hover)))
                    .child(face)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_shelf(shelf, cx)))
            });
        let at = shelves.iter().position(|s| *s == self.shelf).unwrap_or(0);
        let row = div().id("emoji-tabs").role(Role::TabList);
        let count = shelves.len();
        let picker = cx.weak_entity();
        self.shelves
            .row(row, at, count, window, move |i, _, cx| {
                let _ = picker.update(cx, |this, cx| this.show_shelf(shelves[i], cx));
            })
            .aria_label("Categories")
            .child(pill(Look::new(c.accent_pill, t.radius.sm)))
            .flex()
            .gap(px(2.0))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .border_b_1()
            .border_color(c.line)
            .children(tabs)
    }

    /// The All, Emoji, Stickers and GIFs tabs (those it has something for).
    fn render_kinds(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let mut kinds = vec![
            (Kind::All, "All"),
            (Kind::Emoji, "Emoji"),
            (Kind::Stickers, "Stickers"),
            (Kind::Gifs, "GIFs"),
        ];
        kinds.retain(|(kind, _)| self.offers(*kind));
        let tabs = kinds.iter().enumerate().map(|(i, &(kind, name))| {
            let active = self.kind == kind;
            let tab = div().id(("picker-kind", i)).aria_label(name);
            self.kinds
                .tab(tab, active, window, &t)
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { c.accent_text } else { c.muted })
                .when(active, |d| d.child(here()))
                .cursor_pointer()
                .when(!active, |d| d.hover(|s| s.bg(c.hover)))
                .child(words(name, active, [c.muted, c.accent_text]))
                // GIFs have their own search box: typing goes where the tab is.
                .on_click(cx.listener(move |this, _, window, cx| this.show_kind(kind, window, cx)))
        });
        let tabs: Vec<_> = tabs.collect();
        let at = kinds.iter().position(|(kind, _)| *kind == self.kind);
        let row = div().id("picker-kinds").role(Role::TabList);
        let count = kinds.len();
        let picker = cx.weak_entity();
        self.kinds
            // The keys stay here, to go on to the next.
            .row(row, at.unwrap_or(0), count, window, move |i, _, cx| {
                let _ = picker.update(cx, |this, cx| this.turn_to(kinds[i].0, cx));
            })
            .aria_label("Kind")
            .child(pill(Look::new(c.accent_pill, t.radius.sm)))
            .flex()
            .gap(px(2.0))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .border_b_1()
            .border_color(c.line)
            .children(tabs)
    }

    fn render_tones(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let hand = emoji::get("✋").expect("in the table");
        let choices = TONES.iter().enumerate().map(|(i, (tone, name))| {
            let (tone, active) = (*tone, self.tone == *tone);
            let choice = div()
                .id(("emoji-tone", i))
                .aria_label(SharedString::from(format!("Skin tone: {name}")));
            self.tones
                .radio(choice, active, window, &t)
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(if active {
                    c.text
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .child(emoji::in_tone(hand, tone).as_str())
                .on_click(cx.listener(move |this, _, _, cx| this.set_tone(tone, cx)))
        });
        let at = TONES.iter().position(|(tone, _)| *tone == self.tone);
        let row = div().id("emoji-tones").role(Role::RadioGroup);
        let picker = cx.weak_entity();
        self.tones
            .row(
                row,
                at.unwrap_or(0),
                TONES.len(),
                window,
                move |i, _, cx| {
                    let _ = picker.update(cx, |this, cx| this.set_tone(TONES[i].0, cx));
                },
            )
            .aria_label("Skin tone")
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .border_t_1()
            .border_color(c.line)
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .mr(Theme::space(1))
                    .child("Skin tone"),
            )
            .children(choices)
    }
}

impl EmojiPicker {
    /// The picker's box, whatever it shows.
    fn frame(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let c = self.theme.colors;
        let name = match self.kind {
            Kind::All => "Emoji and stickers",
            Kind::Emoji => "Emoji",
            Kind::Stickers => "Stickers",
            Kind::Gifs => "GIFs",
        };
        let inside = format!("{} {PICKER_CONTEXT}", crate::form::KEY_CONTEXT);
        // A click between its parts leaves the caret in the search box.
        keeps_focus(crate::form::trap_focus(
            div().id("emoji-picker"),
            &self.focus,
        ))
        .key_context(inside.as_str())
        .on_action(cx.listener(Self::pick_kind))
        .on_action(cx.listener(Self::enter_grid))
        .on_action(cx.listener(Self::close))
        .on_key_down(cx.listener(Self::key_down))
        .role(Role::Dialog)
        .aria_label(name)
        .w(px(CELL * ROW as f32 + 26.0))
        .h(px(420.0).min(window.viewport_size().height - Theme::space(4)))
        .flex()
        .flex_col()
        .bg(c.panel)
        .border_1()
        .border_color(c.line)
        .rounded(px(self.theme.radius.md))
        .shadow_lg()
        .overflow_hidden()
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let searching = self.searching(cx);
        let kinds =
            (self.stickers.is_some() || self.gifs.is_some()).then(|| self.render_kinds(window, cx));
        if let (Kind::Gifs, Some(gifs)) = (self.kind, self.gifs.clone()) {
            return self
                .frame(window, cx)
                .children(kinds)
                .child(gifs)
                .into_any_element();
        }
        let stickers = self.stickers_shown(cx);
        let emoji = self.kind != Kind::Stickers;
        let shown = self.shown(cx);
        self.grid.holds(shown.len());
        let heading = match (searching, self.shelf) {
            (true, _) if shown.is_empty() => "No matching emoji".to_owned(),
            (true, _) => "Matches".to_owned(),
            (false, Shelf::Recent) => "Recent".to_owned(),
            (false, Shelf::Workspace) => "This workspace".to_owned(),
            (false, Shelf::Group(g)) => group_name(g).to_owned(),
        };
        let tabs = (emoji && !searching).then(|| self.render_tabs(window, cx));
        let tones = (emoji && offers_tones(&shown)).then(|| self.render_tones(window, cx));
        let tone = self.tone;
        let cells = shown.into_iter().enumerate().map(|(i, cell)| {
            let face = match &cell {
                Cell::Standard(e) => {
                    flags::word(emoji::in_tone(e, tone).as_str()).into_any_element()
                }
                Cell::Custom(_, Some(path)) => img(path.clone()).size(px(26.0)).into_any_element(),
                Cell::Custom(name, None) => div()
                    .text_size(px(t.size.caption))
                    .child(name.clone())
                    .into_any_element(),
            };
            let el = div()
                .id(("emoji", i))
                .role(Role::Button)
                .aria_label(cell.label())
                .size(px(CELL))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .text_size(px(22.0))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .child(face)
                .on_click(cx.listener(move |this, _, _, cx| this.pick(cell.clone(), cx)));
            self.grid.cell(i, el, window, &t)
        });
        let cells: Vec<_> = cells.collect();
        let grid = (self.grid).frame(
            div().id("emoji-grid").aria_label("Emoji"),
            window,
            cx.listener(Self::grid_key),
        );
        // The kind tabs come first, where the GIF tab has them too, so switching
        // between kinds doesn't move them or the search box.
        self.frame(window, cx)
            .children(kinds)
            .child(
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.body))
                    .child(self.input.clone()),
            )
            .children(tabs)
            .when(emoji, |d| {
                d.child(
                    div()
                        .px(Theme::space(3))
                        .pt(Theme::space(2))
                        .text_size(px(t.size.caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.muted)
                        .child(heading),
                )
            })
            .child(
                div()
                    .id("picker-body")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .when(emoji, |d| {
                        d.child(
                            grid.px(Theme::space(2))
                                .py(Theme::space(1))
                                .flex()
                                .flex_wrap()
                                .content_start()
                                .children(cells),
                        )
                    })
                    .children(
                        stickers.map(|s| div().px(Theme::space(3)).py(Theme::space(2)).child(s)),
                    )
                    .scrolls_with(&self.scroll, &t),
            )
            .children(tones)
            .into_any_element()
    }
}

/// Where a picked emoji goes.
#[derive(Clone, Copy)]
pub(crate) enum EmojiTarget {
    Composer(ComposeTarget),
    /// The message being edited: an emoji goes into its text, a GIF replaces its GIF.
    Edit,
    Reaction {
        channel: ChannelId,
        message: MessageId,
        /// Whose list the keys came from, to go back to the message there.
        back: Option<ComposeTarget>,
    },
}

impl Shell {
    /// Where the composer's emoji button writes: into the message being edited while
    /// that's where you were typing, else the composer.
    pub(crate) fn writing_target(&self) -> EmojiTarget {
        match &self.editing {
            Some(e) if e.typing_here => EmojiTarget::Edit,
            _ => EmojiTarget::Composer(ComposeTarget::Channel),
        }
    }

    pub(crate) fn open_emoji_picker(
        &mut self,
        target: EmojiTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_picker(target, Kind::All, window, cx);
    }

    /// The picker on its Stickers tab, from the composer's sticker button.
    pub(crate) fn open_sticker_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_picker(
            EmojiTarget::Composer(ComposeTarget::Channel),
            Kind::Stickers,
            window,
            cx,
        );
    }

    /// The picker on its GIFs tab, for `target`.
    pub(crate) fn open_gif_picker_for(
        &mut self,
        target: EmojiTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_picker(target, Kind::Gifs, window, cx);
    }

    /// ⇧⌘G: the GIFs, for where you're writing, or away with them.
    pub(crate) fn toggle_gifs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.modal_view::<EmojiPicker>(ModalKind::Emoji) {
            return picker.update(cx, |_, cx| cx.emit(EmojiEvent::Dismiss));
        }
        let target = match self.writing_target() {
            EmojiTarget::Edit => EmojiTarget::Edit,
            _ => EmojiTarget::Composer(self.writing_in()),
        };
        // Only over a message box you may write in, and not over ⇧⌘J's list.
        let writing = self.composer_is_shown(self.writing_in(), window);
        match writing && self.actions.is_none() {
            true => self.open_gif_picker_for(target, window, cx),
            false => cx.propagate(),
        }
    }

    fn open_picker(
        &mut self,
        target: EmojiTarget,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        // Stickers and GIFs are sent, so only from the composer (a reaction is an emoji).
        let (stickers, gifs) = match target {
            EmojiTarget::Composer(ComposeTarget::Channel) => {
                (self.sticker_shelves(cx), self.gif_shelf(window, cx))
            }
            // A sticker goes into the channel at once; a thread's draft takes GIFs.
            EmojiTarget::Composer(ComposeTarget::Thread) => (None, self.gif_shelf(window, cx)),
            // An edit can't turn a message into a sticker.
            EmojiTarget::Edit => (None, self.gif_shelf(window, cx)),
            EmojiTarget::Reaction { .. } => (None, None),
        };
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        // The open channel's workspace's custom emoji (a reaction's message is there too).
        let custom: Vec<CustomChoice> = self
            .emoji_here()
            .map(|set| {
                set.by_name
                    .iter()
                    .map(|(name, (_, image))| (name.clone(), image.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let offer = Offer {
            custom,
            stickers,
            gifs,
            kind,
        };
        let picker = cx.new(|cx| EmojiPicker::new(client, rt, theme, offer, window, cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            move |this, _, ev: &EmojiEvent, window, cx| {
                match ev {
                    // The picker stays open under the question.
                    EmojiEvent::Confirm(confirmation) => {
                        return this.ask(confirmation.clone(), window, cx);
                    }
                    EmojiEvent::Picked(picked) => this.emoji_picked(target, picked, cx),
                    EmojiEvent::Sticker(sticker) => this.send_sticker(sticker.clone(), cx),
                    EmojiEvent::Gif { gif, query, send } => match target {
                        EmojiTarget::Edit => this.edit_gif_picked(gif.clone(), query.clone(), cx),
                        EmojiTarget::Composer(into) => {
                            this.put_gif_in_draft(into, gif.clone(), query.clone(), cx);
                            // With what's written, as Enter in the message box would. A
                            // command being filled in isn't a message to send.
                            if *send && !this.has_form(into) {
                                this.submit_in(into, false, window, cx);
                            }
                        }
                        // A reaction's picker offers no GIFs.
                        EmojiTarget::Reaction { .. } => {}
                    },
                    EmojiEvent::Dismiss => {}
                }
                this.close_modal(window, cx);
                // Back to the edit or the message it was opened from.
                match (target, this.editing.as_ref()) {
                    (EmojiTarget::Edit, Some(e)) => window.focus(&e.input.focus_handle(cx), cx),
                    (
                        EmojiTarget::Reaction {
                            back: Some(pane), ..
                        },
                        _,
                    ) => {
                        this.go_to_rows(pane, window, cx);
                    }
                    _ => {}
                }
            },
        );
        self.open_modal(ModalKind::Emoji, picker, sub, window, cx);
    }

    fn emoji_picked(&mut self, target: EmojiTarget, picked: &str, cx: &mut Context<Self>) {
        match target {
            EmojiTarget::Composer(target) => {
                if let Some(composer) = self.composer(target) {
                    composer.input.update(cx, |c, cx| c.insert(picked, cx));
                }
            }
            EmojiTarget::Edit => {
                if let Some(e) = &self.editing {
                    e.input.update(cx, |input, cx| input.insert(picked, cx));
                }
            }
            EmojiTarget::Reaction {
                channel, message, ..
            } => {
                if let Ok(emoji) = ReactionEmoji::parse(picked) {
                    self.react(channel, message, emoji, true, cx);
                }
            }
        }
    }

    /// After each change in the composer: a just-closed `:shortcode:` becomes its emoji,
    /// and the name or shortcode being typed shows its matches.
    pub(crate) fn composer_typed(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        self.wrote_a_message(cx);
        if target == ComposeTarget::Channel {
            self.ai_field_typed(cx);
        }
        // With a command's form open, what's typed is one of its fields.
        if self.form_typed(target, cx) {
            return;
        }
        self.command_started(target, cx);
        // A finished command name becomes a chip: the input's change from that does
        // the rest.
        if self.chip_typed_command(target, cx) {
            return;
        }
        // With pills, what's typed is the focused pill's; the draft is the whole line.
        if self.options_typed(target, cx) {
            let draft = (self.composer(target))
                .map(|c| c.draft_text(cx))
                .unwrap_or_default();
            if self.keep_draft(target, &draft, cx) && target == ComposeTarget::Channel {
                self.tell_typing(&draft);
            }
            return;
        }
        let Some((text, cursor)) = self.composer_text(target, cx) else {
            return;
        };
        if let Some(composer) = self.composer_mut(target) {
            composer.typo_asked = false;
            // The + menu's `/` for one app lasts while its name is being typed.
            if composer.command().is_some() || command_being_typed(&text).is_none() {
                composer.only_app = None;
            }
        }
        self.refresh_command_hint(target, cx);
        if let Some((range, found)) = emoji::closed_shortcode_at(&text, cursor) {
            let typed = emoji::in_tone(found, self.client.skin_tone()).as_str();
            if let Some(composer) = self.composer_mut(target) {
                composer.stop_suggesting(cx);
                composer
                    .input
                    .update(cx, |c, cx| c.replace(range, typed, cx));
            }
            return;
        }
        // Each composer's draft is kept (a command's name in front, if it's a chip);
        // others are told you're typing in the channel.
        let draft = (self.composer(target))
            .map(|c| c.draft_text(cx))
            .unwrap_or_default();
        if !self.keep_draft(target, &draft, cx) {
            return;
        }
        if target == ComposeTarget::Channel {
            self.tell_typing(&draft);
        }
        self.suggest(target, &text, cursor, cx);
    }

    /// The caret moved: show matches for the name or shortcode it is now in, if any.
    pub(crate) fn refresh_suggestions(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        if self.has_form(target) {
            return;
        }
        if let Some((text, cursor)) = self.composer_text(target, cx) {
            self.suggest(target, &text, cursor, cx);
        }
    }

    fn composer_text(&self, target: ComposeTarget, cx: &Context<Self>) -> Option<(String, usize)> {
        let input = self.composer(target)?.input.read(cx);
        Some((input.text().to_owned(), input.cursor()))
    }
}

/// Where the picker opens: your recent emoji once they fill a row (a few alone would be
/// a nearly empty page), else the workspace's own, else the first category.
fn first_shelf(recent: usize, custom: bool) -> Shelf {
    match (recent, custom) {
        (ROW.., _) => Shelf::Recent,
        (_, true) => Shelf::Workspace,
        (_, false) => Shelf::Group(Group::SmileysAndEmotion),
    }
}

/// Whether the skin tone choice belongs under `shown`: only when one of them takes a
/// tone. Smileys, animals, flags and the like have none, so the choice would do nothing.
fn offers_tones(shown: &[Cell]) -> bool {
    shown
        .iter()
        .any(|cell| matches!(cell, Cell::Standard(e) if e.skin_tones().is_some()))
}

#[cfg(test)]
mod keyboard_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_on_recent_only_once_recent_fills_a_row() {
        let smileys = Shelf::Group(Group::SmileysAndEmotion);
        assert_eq!(first_shelf(0, false), smileys);
        assert_eq!(
            first_shelf(3, false),
            smileys,
            "a few recents: a nearly empty page"
        );
        assert_eq!(first_shelf(3, true), Shelf::Workspace);
        assert_eq!(first_shelf(ROW, false), Shelf::Recent);
        assert_eq!(first_shelf(40, true), Shelf::Recent);
    }

    #[test]
    fn the_skin_tone_choice_shows_only_where_an_emoji_takes_a_tone() {
        let group = |g| emoji::in_group(g).map(Cell::Standard).collect::<Vec<_>>();
        assert!(offers_tones(&group(Group::PeopleAndBody)));
        for g in [
            Group::SmileysAndEmotion,
            Group::AnimalsAndNature,
            Group::FoodAndDrink,
            Group::TravelAndPlaces,
            Group::Activities,
            Group::Objects,
            Group::Symbols,
            Group::Flags,
        ] {
            assert!(!offers_tones(&group(g)), "{}", group_name(g));
        }
        let wave = Cell::Standard(emoji::get("👋").expect("in the table"));
        let pizza = Cell::Standard(emoji::get("🍕").expect("in the table"));
        assert!(offers_tones(&[pizza.clone(), wave]), "one is enough");
        assert!(!offers_tones(&[pizza]));
        assert!(!offers_tones(&[Cell::Custom("party".into(), None)]));
        assert!(!offers_tones(&[]), "nothing shown");
    }

    #[test]
    fn every_category_has_a_name_and_emoji() {
        for g in Group::iter() {
            assert!(!group_name(g).is_empty());
            assert!(g.emojis().next().is_some(), "{}", group_name(g));
        }
    }
}
