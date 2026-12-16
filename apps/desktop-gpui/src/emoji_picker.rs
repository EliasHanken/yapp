//! The picker (M1.5 slices 2 and 5), for reactions and the composer: search by name or
//! shortcode, browse by category, your recent emoji first, and a skin tone that sticks.
//! From the composer it has stickers too: one search box across emoji and stickers, and
//! tabs (All, Emoji, Stickers) to narrow it. Enter picks the first emoji; Escape closes.
//! GIFs (M1.5 slice 6) have a tab of their own, with their own search: they come from
//! the server's GIF provider, and its results are never mixed with anything else.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, img, prelude::FluentBuilder as _, px,
};
use std::ops::Range;
use std::path::PathBuf;

use yapp_client_core::ClientHandle;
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
    /// A GIF was picked, to send; found by `query` (none from trending).
    Gif {
        gif: GifDto,
        query: Option<String>,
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
    rt: tokio::runtime::Handle,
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
        rt: tokio::runtime::Handle,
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
            cx.subscribe_in(&input, window, |this, _, _: &Submit, _, cx| {
                if this.kind != Kind::Stickers
                    && let Some(first) = this.results.first().cloned()
                {
                    this.pick(first, cx)
                }
            }),
            cx.subscribe_in(&input, window, |_, _, _: &Cancel, _, cx| {
                cx.emit(EmojiEvent::Dismiss)
            }),
        ];
        if let Some(stickers) = &stickers {
            subs.push(cx.subscribe(stickers, |_, _, ev: &StickerEvent, cx| {
                cx.emit(match ev {
                    StickerEvent::Picked(sticker) => EmojiEvent::Sticker(sticker.clone()),
                    StickerEvent::Confirm(confirmation) => {
                        EmojiEvent::Confirm(confirmation.clone())
                    }
                });
            }));
        }
        if let Some(gifs) = &gifs {
            subs.push(cx.subscribe(gifs, |_, _, ev: &GifEvent, cx| {
                cx.emit(match ev {
                    GifEvent::Picked { gif, query } => EmojiEvent::Gif {
                        gif: gif.clone(),
                        query: query.clone(),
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
            _subs: subs,
        }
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

    fn shown(&self, searching: bool) -> Vec<Cell> {
        match (searching, self.shelf) {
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

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        let tabs = recent
            .into_iter()
            .chain(workspace)
            .chain(groups)
            .enumerate()
            .map(|(i, (shelf, face, name))| {
                let active = self.shelf == shelf;
                div()
                    .id(("emoji-tab", i))
                    .role(Role::Tab)
                    .aria_label(name)
                    .aria_selected(active)
                    .tab_stop(true)
                    .size(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(t.radius.sm))
                    .text_size(px(t.size.body))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c.surface_hover))
                    .hover(|s| s.bg(c.surface_hover))
                    .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                    .child(face)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shelf = shelf;
                        cx.notify();
                    }))
            });
        div()
            .id("emoji-tabs")
            .role(Role::TabList)
            .aria_label("Categories")
            .flex()
            .gap(px(2.0))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .border_b_1()
            .border_color(c.line)
            .children(tabs)
    }

    /// The All, Emoji, Stickers and GIFs tabs (those it has something for).
    fn render_kinds(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let stickers = self.stickers.is_some();
        let tabs = [
            (Kind::All, "All", stickers),
            (Kind::Emoji, "Emoji", true),
            (Kind::Stickers, "Stickers", stickers),
            (Kind::Gifs, "GIFs", self.gifs.is_some()),
        ]
        .into_iter()
        .filter(|(_, _, offered)| *offered)
        .map(|(kind, name, _)| (kind, name))
        .enumerate()
        .map(|(i, (kind, name))| {
            let active = self.kind == kind;
            div()
                .id(("picker-kind", i))
                .role(Role::Tab)
                .aria_selected(active)
                .tab_stop(true)
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active { c.ink } else { c.ink_muted })
                .when(active, |d| d.bg(c.surface_hover))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(name)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.kind = kind;
                    // GIFs have their own search box: typing goes where the tab is.
                    window.focus(&this.focus_handle(cx), cx);
                    cx.notify();
                }))
        });
        div()
            .id("picker-kinds")
            .role(Role::TabList)
            .aria_label("Kind")
            .flex()
            .gap(px(2.0))
            .px(Theme::space(2))
            .py(Theme::space(1))
            .border_b_1()
            .border_color(c.line)
            .children(tabs)
    }

    fn render_tones(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let hand = emoji::get("✋").expect("in the table");
        let choices = TONES.iter().enumerate().map(|(i, (tone, name))| {
            let (tone, active) = (*tone, self.tone == *tone);
            div()
                .id(("emoji-tone", i))
                .role(Role::RadioButton)
                .aria_label(SharedString::from(format!("Skin tone: {name}")))
                .aria_selected(active)
                .tab_stop(true)
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(if active {
                    c.accent
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .child(emoji::in_tone(hand, tone).as_str())
                .on_click(cx.listener(move |this, _, _, cx| this.set_tone(tone, cx)))
        });
        div()
            .id("emoji-tones")
            .role(Role::RadioGroup)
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
                    .text_color(c.ink_muted)
                    .mr(Theme::space(1))
                    .child("Skin tone"),
            )
            .children(choices)
    }
}

impl EmojiPicker {
    /// The picker's box, whatever it shows.
    fn frame(&self) -> Stateful<gpui::Div> {
        let c = self.theme.colors;
        div()
            .id("emoji-picker")
            .role(Role::Dialog)
            .aria_label("Emoji")
            .w(px(CELL * ROW as f32 + 26.0))
            .h(px(420.0))
            .flex()
            .flex_col()
            .bg(c.surface_base)
            .border_1()
            .border_color(c.line)
            .rounded(px(self.theme.radius.md))
            .shadow_lg()
            .overflow_hidden()
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let searching = !self.input.read(cx).text().trim().is_empty();
        let kinds = (self.stickers.is_some() || self.gifs.is_some()).then(|| self.render_kinds(cx));
        if let (Kind::Gifs, Some(gifs)) = (self.kind, self.gifs.clone()) {
            return self.frame().children(kinds).child(gifs).into_any_element();
        }
        // Stickers under the emoji: on their own tab, or while searching everything.
        let stickers = self.stickers.clone().filter(|s| match self.kind {
            Kind::Stickers => true,
            Kind::All => searching && s.read(cx).any_match(),
            Kind::Emoji | Kind::Gifs => false,
        });
        let emoji = self.kind != Kind::Stickers;
        let shown = if emoji {
            self.shown(searching)
        } else {
            Vec::new()
        };
        let heading = match (searching, self.shelf) {
            (true, _) if shown.is_empty() => "No matching emoji".to_owned(),
            (true, _) => "Matches".to_owned(),
            (false, Shelf::Recent) => "Recent".to_owned(),
            (false, Shelf::Workspace) => "This workspace".to_owned(),
            (false, Shelf::Group(g)) => group_name(g).to_owned(),
        };
        let tabs = (emoji && !searching).then(|| self.render_tabs(cx));
        let tones = emoji.then(|| self.render_tones(cx));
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
            div()
                .id(("emoji", i))
                .role(Role::Button)
                .aria_label(cell.label())
                .tab_stop(true)
                .size(px(CELL))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .text_size(px(22.0))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(face)
                .on_click(cx.listener(move |this, _, _, cx| this.pick(cell.clone(), cx)))
        });
        // The kind tabs come first, where the GIF tab has them too, so switching
        // between kinds doesn't move them or the search box.
        self.frame()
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
                        .text_color(c.ink_muted)
                        .child(heading),
                )
            })
            .child(
                div()
                    .id("picker-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when(emoji, |d| {
                        d.child(
                            div()
                                .id("emoji-grid")
                                .role(Role::Grid)
                                .aria_label("Emoji")
                                .px(Theme::space(2))
                                .py(Theme::space(1))
                                .flex()
                                .flex_wrap()
                                .content_start()
                                .children(cells),
                        )
                    })
                    .children(
                        stickers.map(|s| div().px(Theme::space(3)).py(Theme::space(2)).child(s)),
                    ),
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
    },
}

/// Emoji matching the `:shortcode` being typed, and where it is in the composer.
pub(crate) struct ShortcodeMatches {
    range: Range<usize>,
    found: Vec<Cell>,
}

impl Cell {
    /// What goes into the composer for it: the emoji (in `tone`), or a custom one's
    /// `:name:` with a space, so typing goes on after it.
    fn typed(&self, tone: SkinTone) -> String {
        match self {
            Cell::Standard(e) => emoji::in_tone(e, tone).as_str().to_owned(),
            Cell::Custom(name, _) => format!(":{name}: "),
        }
    }
}

/// How many matches show above the composer.
const SHORTCODE_MATCHES: usize = 8;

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

    /// The picker on its GIFs tab, from the composer's GIF button.
    pub(crate) fn open_gif_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_gif_picker_for(EmojiTarget::Composer(ComposeTarget::Channel), window, cx);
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
                (self.sticker_shelves(cx), self.gif_shelf(cx))
            }
            // A thread's composer sends text only, for now (ADR-0015).
            EmojiTarget::Composer(ComposeTarget::Thread) => (None, None),
            // An edit can't turn a message into a sticker.
            EmojiTarget::Edit => (None, self.gif_shelf(cx)),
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
                    EmojiEvent::Gif { gif, query } => match target {
                        EmojiTarget::Edit => this.edit_gif_picked(gif.clone(), query.clone(), cx),
                        _ => this.put_gif_in_draft(gif.clone(), query.clone(), cx),
                    },
                    EmojiEvent::Dismiss => {}
                }
                this.close_modal(window, cx);
                // Back into the edit it was opened from.
                if let (EmojiTarget::Edit, Some(e)) = (target, this.editing.as_ref()) {
                    window.focus(&e.input.focus_handle(cx), cx);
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
            EmojiTarget::Reaction { channel, message } => {
                if let Ok(emoji) = ReactionEmoji::parse(picked) {
                    self.react(channel, message, emoji, true, cx);
                }
            }
        }
    }

    /// After each change in the composer: a just-closed `:shortcode:` becomes its emoji,
    /// and the name or shortcode being typed shows its matches.
    pub(crate) fn composer_typed(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some((text, cursor)) = self.composer_text(target, cx) else {
            return;
        };
        if let Some((range, found)) = emoji::closed_shortcode_at(&text, cursor) {
            let typed = emoji::in_tone(found, self.client.skin_tone()).as_str();
            if let Some(composer) = self.composer_mut(target) {
                composer.shortcode = None;
                composer
                    .input
                    .update(cx, |c, cx| c.replace(range, typed, cx));
            }
            return;
        }
        // Each composer's draft is kept; others are told you're typing in the channel.
        if !self.keep_draft(target, &text, cx) {
            return;
        }
        if target == ComposeTarget::Channel {
            self.tell_typing(&text);
        }
        self.suggest(target, &text, cursor, cx);
    }

    /// The caret moved: show matches for the name or shortcode it is now in, if any.
    pub(crate) fn refresh_suggestions(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        if let Some((text, cursor)) = self.composer_text(target, cx) {
            self.suggest(target, &text, cursor, cx);
        }
    }

    fn composer_text(&self, target: ComposeTarget, cx: &Context<Self>) -> Option<(String, usize)> {
        let input = self.composer(target)?.input.read(cx);
        Some((input.text().to_owned(), input.cursor()))
    }

    /// Matches for the `@name` or `:shortcode` around `cursor`.
    fn suggest(
        &mut self,
        target: ComposeTarget,
        text: &str,
        cursor: usize,
        cx: &mut Context<Self>,
    ) {
        self.update_mention(target, text, cursor, cx);
        self.update_command(target, text, cx);
        let shortcode = emoji::shortcode_at(text, cursor).and_then(|(range, code)| {
            let custom: Vec<Cell> = self
                .emoji_here()
                .map(|set| {
                    crate::custom_emoji::matching(code, set.by_name.keys(), SHORTCODE_MATCHES)
                        .into_iter()
                        .map(|name| Cell::Custom(name.clone(), set.image(name)))
                        .collect()
                })
                .unwrap_or_default();
            let standard = emoji::search(code, SHORTCODE_MATCHES)
                .into_iter()
                .map(Cell::Standard);
            let found: Vec<Cell> = custom
                .into_iter()
                .chain(standard)
                .take(SHORTCODE_MATCHES)
                .collect();
            (!found.is_empty()).then_some(ShortcodeMatches { range, found })
        });
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        if shortcode.is_some() || composer.shortcode.is_some() {
            composer.shortcode = shortcode;
            cx.notify();
        }
    }

    /// Tab in a composer: use the first match for the `@name` or `:shortcode` being typed.
    pub(crate) fn accept_first_match(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        if self.accept_first_mention(target, cx) || self.accept_first_command(target, cx) {
            return;
        }
        let tone = self.client.skin_tone();
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(matches) = composer.shortcode.take() else {
            return;
        };
        if let Some(first) = matches.found.first() {
            let typed = first.typed(tone);
            composer
                .input
                .update(cx, |c, cx| c.replace(matches.range, &typed, cx));
        }
        cx.notify();
    }

    /// The matches for the `:shortcode` being typed, above the composer; click one (or
    /// press Tab for the first) to use it.
    pub(crate) fn render_shortcode_matches(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let matches = self.composer(target)?.shortcode.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let tone = self.client.skin_tone();
        let choices = matches.found.iter().enumerate().map(|(i, cell)| {
            let (face, code) = match cell {
                Cell::Standard(e) => (
                    flags::word(emoji::in_tone(e, tone).as_str()).into_any_element(),
                    e.shortcode().unwrap_or_else(|| e.name()).to_owned(),
                ),
                Cell::Custom(name, image) => (
                    match image {
                        Some(path) => img(path.clone())
                            .size(px(t.size.body * 1.3))
                            .into_any_element(),
                        None => div().into_any_element(),
                    },
                    name.clone(),
                ),
            };
            let typed = cell.typed(tone);
            let range = matches.range.clone();
            div()
                .id(("shortcode-match", i))
                .role(Role::ListBoxOption)
                .aria_label(cell.label())
                .tab_stop(true)
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(div().text_size(px(t.size.body)).child(face))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(format!(":{code}:")),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(composer) = this.composer_mut(target) {
                        composer.shortcode = None;
                        composer
                            .input
                            .update(cx, |c, cx| c.replace(range.clone(), &typed, cx));
                    }
                    this.focus_composer_of(target, window, cx);
                }))
        });
        Some(
            div()
                .id("shortcode-matches")
                .role(Role::ListBox)
                .aria_label("Matching emoji")
                .flex()
                .flex_wrap()
                .gap(px(2.0))
                .mb(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.surface_base)
                .children(choices)
                .into_any_element(),
        )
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
    fn every_category_has_a_name_and_emoji() {
        for g in Group::iter() {
            assert!(!group_name(g).is_empty());
            assert!(g.emojis().next().is_some(), "{}", group_name(g));
        }
    }
}
