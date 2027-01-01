//! A composer's tool row (M3 slice 11, "Composer, ours"), the channel's and the
//! thread's alike: the ⇧⌘J button, then quiet icon tools (+ to add, @ to mention, emoji,
//! Aa to format) whose tooltips name them and their key, then one key hint for what
//! you're doing and Send (in the channel, "Scheduled (n)" and the Send ▾ split). The +
//! menu lists what you can add, in the channel apps' commands too; the Aa menu formats
//! the selection, or starts a format at the caret.

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    point, prelude::FluentBuilder as _, px,
};
use yapp_client_core::commands::{POLL, apps_of, args_of};
use yapp_client_core::composer::Visual;
use yapp_client_core::format::Format;
use yapp_domain::{InstallationId, Tone};

use crate::command_chip::key_hint;
use crate::composer::{ComposeTarget, actions_button, send_button};
use crate::emoji_picker::EmojiTarget;
use crate::icons::Icon;
use crate::keys;
use crate::send_menu::SendPage;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::fitting::fitting;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem};

/// What the + menu adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Add {
    Upload,
    Poll,
    Event,
    Play,
    Gif,
    Sticker,
    CodeBlock,
    /// What has a button of its own where there's room: `@`, the emoji picker, the Aa menu.
    Mention,
    Emoji,
    Formatting,
    Actions,
    /// Record a voice message.
    Voice,
    /// Ways to send what's written, and what's scheduled.
    Silently,
    Later,
    Scheduled,
    /// `/` with only this app's commands listed.
    AppCommands(InstallationId),
}

/// What the Aa menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Formatting {
    Format(Format),
    CodeBlock,
}

/// The Aa menu's items: what each does, its words, icon and key.
const FORMATS: [(Formatting, &str, Icon, Option<&str>); 5] = [
    (
        Formatting::Format(Format::Bold),
        "Bold",
        Icon::Bold,
        Some(keys::BOLD.shown()),
    ),
    (
        Formatting::Format(Format::Italic),
        "Italic",
        Icon::Italic,
        Some(keys::ITALIC.shown()),
    ),
    (
        Formatting::Format(Format::Code),
        "Code",
        Icon::Code,
        Some(keys::CODE.shown()),
    ),
    (
        Formatting::Format(Format::Link),
        "Link",
        Icon::Link,
        Some(keys::LINK.shown()),
    ),
    (Formatting::CodeBlock, "Code block", Icon::Code, None),
];

/// The one key the tool row teaches: Esc while replying, ⇧↵ while writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyHint {
    CancelReply,
    NewLine,
    /// In a code block, where Enter starts a new line: ⌘↵ sends.
    SendFromCode,
}

/// Which key to teach now, if any: one at a time, only when it's useful.
pub(crate) fn key_hint_for(replying: bool, has_text: bool, in_code: bool) -> Option<KeyHint> {
    match (replying, has_text) {
        _ if in_code => Some(KeyHint::SendFromCode),
        (true, _) => Some(KeyHint::CancelReply),
        (false, true) => Some(KeyHint::NewLine),
        (false, false) => None,
    }
}

/// How much of the tool row there's room for: each says less than the one before.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
enum Room {
    All,
    /// Without the key hint.
    NoHint,
    /// And ⇧⌘J and "Scheduled (n)" without their words, and Play's GIF and sticker buttons.
    Icons,
    /// And Send without its word: the arrow alone.
    Arrow,
    /// And @, emoji and Aa in the + menu.
    OnePlus,
}

const ROOMS: [Room; 5] = [
    Room::All,
    Room::NoHint,
    Room::Icons,
    Room::Arrow,
    Room::OnePlus,
];

/// How high the row at the foot of the box is, with the space round it.
pub(crate) const TOOL_ROW: f32 = 40.0;

impl Shell {
    /// The tool row at the foot of `target`'s open composer, with what fits: Send always.
    pub(crate) fn render_tool_row(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = cx.processor(move |this, room, _, cx| this.tool_row(target, room, cx));
        fitting(&ROOMS, TOOL_ROW, row).into_any_element()
    }

    fn tool_row(&self, target: ComposeTarget, room: Room, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(composer) = self.composer(target) else {
            return div().into_any_element();
        };
        let in_channel = target == ComposeTarget::Channel;
        let menus_here = self.tools_for == target;
        let input = composer.input.read(cx);
        let (has_text, in_code) = (!input.text().is_empty(), input.in_code_block());
        let hint = key_hint_for(composer.replying_to().is_some(), has_text, in_code)
            .filter(|_| room < Room::NoHint);
        let folded = room >= Room::OnePlus;
        let send_in_words = room < Room::Arrow;
        // They're in the + menu too.
        let fun = room < Room::Icons && self.fun_within_reach(target);
        let add = match folded {
            true => "Add, mention or format",
            false if self.may_ask_to_play_in(target, cx) => "Add a file, poll, game or GIF",
            false => "Add a file, poll or GIF",
        };
        // Under slow mode's countdown, Send rests dimmed (and does nothing).
        let waiting = self
            .timeline_of(target)
            .and_then(|tl| self.slow_wait(tl.channel()))
            .is_some();
        let tool =
            |id: &'static str, glyph: Icon, label: &'static str, keys: Option<&'static str>| {
                let button = IconButton::new(id, glyph, label);
                match keys {
                    Some(keys) => button.shortcut(keys),
                    None => button,
                }
                .build(&t)
            };
        let format_menu = (menus_here && self.format_menu.is_open())
            .then(|| self.render_format_menu(cx).into_any_element());
        // It hangs off the button that opens it.
        let (over_add, over_format) = match folded {
            true => (format_menu, None),
            false => (None, format_menu),
        };
        let row = div()
            .w_full()
            .flex()
            .items_center()
            // With little room they stand closer before any of them goes.
            .gap(px(if room < Room::Arrow { 2.0 } else { 0.0 }))
            .px(Theme::space(2))
            .pt(px(4.0))
            .pb(Theme::space(2))
            .child(actions_button(&t, target, room < Room::Icons, cx))
            .when(room < Room::Icons, |d| {
                d.child(div().w(px(1.0)).h(px(16.0)).mx(Theme::space(1)).bg(c.line))
            })
            .child(
                div()
                    .relative()
                    .child(
                        tool("composer-add", Icon::Add, add, None)
                            .debug_selector(|| "composer-add".into())
                            .on_click(cx.listener(move |this, click, window, cx| {
                                this.toggle_add_menu(target, click, window, cx)
                            })),
                    )
                    .when(menus_here && self.add_menu.is_open(), |d| {
                        d.child(self.render_add_menu(folded, cx))
                    })
                    .children(over_add),
            );
        let row = match folded {
            true => row,
            false => row
                .child(
                    tool(
                        "composer-mention",
                        Icon::AtSign,
                        "Mention someone",
                        Some("@"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.mention_someone(target, window, cx)
                    })),
                )
                .child(
                    tool("composer-emoji", Icon::Emoji, "Emoji", Some(":")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.writing_in = target;
                            this.open_emoji_picker(EmojiTarget::Composer(target), window, cx)
                        },
                    )),
                )
                .children(fun.then(|| {
                    tool("composer-gif", Icon::Gif, "GIF", Some(keys::GIFS.shown())).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.writing_in = target;
                            this.open_gif_picker_for(EmojiTarget::Composer(target), window, cx)
                        }),
                    )
                }))
                .children(fun.then(|| {
                    tool("composer-sticker", Icon::Sticker, "Sticker", None).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.writing_in = target;
                            this.open_sticker_picker(window, cx)
                        },
                    ))
                }))
                .child(
                    div()
                        .relative()
                        .child(formatting_button(&t).on_click(cx.listener(
                            move |this, click, window, cx| {
                                this.toggle_format_menu(target, click, window, cx)
                            },
                        )))
                        .children(over_format),
                ),
        };
        row.child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .children(hint.map(|hint| match hint {
                        KeyHint::CancelReply => {
                            key_hint(keys::LEAVE_TEXT.shown(), "cancel reply", &t)
                        }
                        KeyHint::NewLine => key_hint(keys::NEW_LINE.shown(), "new line", &t),
                        KeyHint::SendFromCode => key_hint(keys::SEND_NOW.shown(), "send", &t),
                    }))
                    .children(self.render_record_button(target, cx))
                    .map(|d| match in_channel {
                        true => d
                            .children(self.render_scheduled_pill(room < Room::Icons, cx))
                            .child(self.render_send_split("Send", send_in_words, cx)),
                        // A reply in a thread is sent now: no Send ▾.
                        false => d.child(send_button("Send", send_in_words, &t).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.submit_in(target, false, window, cx)
                            }),
                        )),
                    })
                    .when(waiting, |d| d.opacity(0.5)),
            )
            .into_any_element()
    }

    /// The + of a field that has Chat and AI: all there is to add is in its menu.
    pub(crate) fn render_add(&self, cx: &mut Context<Self>) -> AnyElement {
        let target = ComposeTarget::Channel;
        let add = IconButton::new("composer-add", Icon::Add, "Add, mention or format");
        add.build(&self.theme)
            .debug_selector(|| "composer-add".into())
            .on_click(cx.listener(move |this, click, window, cx| {
                this.toggle_add_menu(target, click, window, cx)
            }))
            .into_any_element()
    }

    /// What that + opens, and the formats its menu opens.
    pub(crate) fn render_add_menus(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let here = self.tools_for == ComposeTarget::Channel;
        let adds = (here && self.add_menu.is_open())
            .then(|| self.render_add_menu(true, cx).into_any_element());
        let formats = (here && self.format_menu.is_open())
            .then(|| self.render_format_menu(cx).into_any_element());
        adds.into_iter().chain(formats).collect()
    }

    /// The emoji button of that field.
    pub(crate) fn render_emoji_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let target = ComposeTarget::Channel;
        IconButton::new("composer-emoji", Icon::Emoji, "Emoji")
            .shortcut(":")
            .build(&self.theme)
            .debug_selector(|| "composer-emoji".into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.writing_in = target;
                this.open_emoji_picker(EmojiTarget::Composer(target), window, cx)
            }))
            .into_any_element()
    }

    /// `@` at the caret of `target`'s composer, ready for a name.
    fn mention_someone(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_mention(target, cx);
        self.focus_composer_of(target, window, cx);
    }

    /// Whether GIFs and stickers have buttons of their own: in Play, by the channel's
    /// message box. They're in the + menu everywhere.
    fn fun_within_reach(&self, target: ComposeTarget) -> bool {
        target == ComposeTarget::Channel && self.tone_here() == Tone::Play
    }

    fn toggle_add_menu(
        &mut self,
        target: ComposeTarget,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tools_for = target;
        self.writing_in = target;
        (self.add_menu).clicked_for(target, crate::popover::pressed_at(click));
        if self.add_menu.is_open() {
            self.add_menu_keys.opened(window, cx);
        }
        cx.notify();
    }

    /// The open channel's + menu, for the pictures.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn open_add_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let click = ClickEvent::default();
        self.toggle_add_menu(ComposeTarget::Channel, &click, window, cx);
    }

    /// Close the + menu; the caret goes back to its composer.
    pub(crate) fn close_add_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_menu.close();
        self.focus_composer_of(self.tools_for, window, cx);
        cx.notify();
    }

    fn toggle_format_menu(
        &mut self,
        target: ComposeTarget,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tools_for = target;
        self.writing_in = target;
        (self.format_menu).clicked_for(target, crate::popover::pressed_at(click));
        if self.format_menu.is_open() {
            self.format_menu_keys.opened(window, cx);
        }
        cx.notify();
    }

    /// Close the Aa menu; the caret goes back to its composer.
    pub(crate) fn close_format_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.format_menu.close();
        self.focus_composer_of(self.tools_for, window, cx);
        cx.notify();
    }

    /// `menu` with what has a button elsewhere, and here only an arrow: a voice message, and the
    /// ways to send. An order is sent as it is.
    fn with_ways_to_send(&self, mut menu: Menu<Add>, cx: &App) -> Menu<Add> {
        let target = ComposeTarget::Channel;
        if self.asks_agent().is_some() {
            return menu;
        }
        if self.may_record_in(target) {
            menu = menu.item(
                MenuItem::new(Add::Voice, "Voice message")
                    .icon(Icon::Mic)
                    .shortcut(keys::RECORD.shown()),
            );
        }
        let scheduled = self.client.scheduled().len();
        let is_written = !self.composer.is_blank(cx);
        if scheduled > 0 || is_written {
            menu = menu.separator();
        }
        if is_written {
            menu = menu
                .item(MenuItem::new(Add::Silently, "Send silently").icon(Icon::BellOff))
                .item(MenuItem::new(Add::Later, "Send later…").icon(Icon::Pending));
        }
        if scheduled > 0 {
            let says = format!("Scheduled ({scheduled})");
            menu = menu.item(MenuItem::new(Add::Scheduled, says).icon(Icon::Message));
        }
        menu
    }

    fn add_chose(&mut self, add: Add, window: &mut Window, cx: &mut Context<Self>) {
        self.close_add_menu(window, cx);
        let target = self.tools_for;
        match add {
            Add::Upload => self.pick_files(target, cx),
            Add::Poll => {
                // What's typed becomes the question, as /poll does.
                let Some(composer) = self.composer(target) else {
                    return;
                };
                let typed = args_of(&composer.draft_text(cx)).to_owned();
                self.open_command_form(target, POLL, &typed, cx);
            }
            Add::Event => self.new_event(target, window, cx),
            Add::Play => self.ask_to_play("", window, cx),
            Add::Gif => self.open_gif_picker_for(EmojiTarget::Composer(target), window, cx),
            Add::Sticker => self.open_sticker_picker(window, cx),
            Add::CodeBlock => {
                if let Some(composer) = self.composer(target) {
                    (composer.input).update(cx, |input, cx| input.code_block(cx));
                }
            }
            Add::Mention => self.mention_someone(target, window, cx),
            Add::Emoji => {
                self.writing_in = target;
                self.open_emoji_picker(EmojiTarget::Composer(target), window, cx)
            }
            Add::Formatting => {
                self.format_menu.clicked_for(target, None);
                self.format_menu_keys.opened(window, cx);
            }
            Add::Actions => {
                self.writing_in = target;
                self.toggle_actions(window, cx)
            }
            Add::Voice => self.record_voice_message(target, None, window, cx),
            Add::Silently => self.submit_as(true, window, cx),
            Add::Later => self.toggle_send_menu(SendPage::Later, None, window, cx),
            Add::Scheduled => self.toggle_send_menu(SendPage::Scheduled, None, window, cx),
            Add::AppCommands(app) => {
                let Some(composer) = self.composer_mut(target) else {
                    return;
                };
                composer.drop_command(cx);
                composer.only_app = Some(app);
                (composer.input).update(cx, |input, cx| input.set_text("/", cx));
            }
        }
        cx.notify();
    }

    fn format_chose(&mut self, chosen: Formatting, window: &mut Window, cx: &mut Context<Self>) {
        self.close_format_menu(window, cx);
        let Some(composer) = self.composer(self.tools_for) else {
            return;
        };
        composer.input.update(cx, |input, cx| match chosen {
            // Code is the one Code action, selection or not: with none, a new block.
            Formatting::Format(format)
                if format == Format::Code || !input.selection().is_empty() =>
            {
                input.format(format, cx)
            }
            Formatting::Format(format) => {
                let (open, close) = format.around_caret();
                input.insert_pair(open, close, cx)
            }
            Formatting::CodeBlock => input.code_block(cx),
        });
        cx.notify();
    }

    /// The + menu: what you can add, each with its key or command, `with_tools` the ones
    /// that have no room beside it, then the apps here with their commands.
    fn render_add_menu(
        &self,
        with_tools: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let mut menu = Menu::new("add-menu", "Add")
            .width(270.0)
            .item(
                MenuItem::new(Add::Upload, "Upload a file")
                    .icon(Icon::Attach)
                    .shortcut(keys::ATTACH.shown()),
            )
            .item(
                MenuItem::new(Add::Poll, "Poll")
                    .icon(Icon::Poll)
                    .hint("/poll"),
            );
        if self.may_make_event_in(self.tools_for) {
            menu = menu.item(
                MenuItem::new(Add::Event, "Event")
                    .icon(Icon::Calendar)
                    .hint("/event"),
            );
        }
        if self.may_ask_to_play_in(self.tools_for, cx) {
            menu = menu.item(
                MenuItem::new(Add::Play, "Play a game…")
                    .icon(Icon::Game)
                    .hint("/play"),
            );
        }
        menu = menu.item(
            MenuItem::new(Add::Gif, "GIF")
                .icon(Icon::Gif)
                .shortcut(keys::GIFS.shown()),
        );
        // A sticker goes into the channel at once; a thread has none.
        if self.tools_for == ComposeTarget::Channel {
            menu = menu.item(
                MenuItem::new(Add::Sticker, "Sticker")
                    .icon(Icon::Sticker)
                    .hint("/sticker"),
            );
        }
        menu = menu.item(
            MenuItem::new(Add::CodeBlock, "Code block")
                .icon(Icon::Code)
                .hint("```"),
        );
        if with_tools {
            menu = menu
                .item(
                    MenuItem::new(Add::Mention, "Mention someone")
                        .icon(Icon::AtSign)
                        .hint("@"),
                )
                .item(
                    MenuItem::new(Add::Emoji, "Emoji")
                        .icon(Icon::Emoji)
                        .hint(":"),
                )
                .item(
                    MenuItem::new(Add::Formatting, "Formatting")
                        .icon(Icon::Bold)
                        .hint("Aa"),
                );
            if self.tools_for == ComposeTarget::Channel && self.offers_ai() {
                menu = menu.item(
                    MenuItem::new(Add::Actions, "Actions")
                        .icon(Icon::Actions)
                        .shortcut(keys::ACTIONS.shown()),
                );
                menu = self.with_ways_to_send(menu, cx);
            }
        }
        // Apps' commands are the channel's (a command isn't a reply in a thread).
        let apps = match self.tools_for {
            ComposeTarget::Channel => apps_of(self.commands_here().unwrap_or_default()),
            ComposeTarget::Thread => Vec::new(),
        };
        if !apps.is_empty() {
            menu = menu.separator().note("Apps", c.muted);
        }
        for app in apps {
            let commands: Vec<String> = app.commands.iter().map(|n| format!("/{n}")).collect();
            let visual = Visual::App(app.name.to_owned());
            menu = menu.item(
                MenuItem::new(Add::AppCommands(app.installation_id), app.name.to_owned())
                    .lead(crate::composer_palette::action_visual(&visual, &t))
                    .hint(commands.join(" · ")),
            );
        }
        let built = menu.build(
            &self.add_menu_keys,
            |this: &mut Self| &mut this.add_menu_keys,
            |this, event, window, cx| match event {
                MenuEvent::Chose(add) => this.add_chose(add, window, cx),
                MenuEvent::Opened(_) => {}
                MenuEvent::Dismissed => this.close_add_menu(window, cx),
                MenuEvent::PressedOutside(at) => {
                    this.add_menu.pressed_outside(at);
                    cx.defer_in(window, |this, window, cx| {
                        if this.add_menu_keys.has_focus(window) {
                            this.focus_composer(window, cx);
                        }
                    });
                    cx.notify();
                }
            },
            &t,
            cx,
        );
        div().absolute().top_0().left_0().child(menu::floating(
            built.opened(self.add_menu.opening()),
            Anchor::BottomLeft,
            point(px(0.0), px(-6.0)),
            None,
        ))
    }

    /// The Aa menu: the formats, with their keys.
    fn render_format_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let menu = FORMATS.into_iter().fold(
            Menu::new("format-menu", "Formatting").width(220.0),
            |menu, (action, label, glyph, keys)| {
                let item = MenuItem::new(action, label).icon(glyph);
                menu.item(match keys {
                    Some(keys) => item.shortcut(keys),
                    None => item.hint("```"),
                })
            },
        );
        let built = menu.build(
            &self.format_menu_keys,
            |this: &mut Self| &mut this.format_menu_keys,
            |this, event, window, cx| match event {
                MenuEvent::Chose(chosen) => this.format_chose(chosen, window, cx),
                MenuEvent::Opened(_) => {}
                MenuEvent::Dismissed => this.close_format_menu(window, cx),
                MenuEvent::PressedOutside(at) => {
                    this.format_menu.pressed_outside(at);
                    cx.defer_in(window, |this, window, cx| {
                        if this.format_menu_keys.has_focus(window) {
                            this.focus_composer(window, cx);
                        }
                    });
                    cx.notify();
                }
            },
            &t,
            cx,
        );
        div().absolute().top_0().left_0().child(menu::floating(
            built.opened(self.format_menu.opening()),
            Anchor::BottomLeft,
            point(px(0.0), px(-6.0)),
            None,
        ))
    }
}

/// "Aa": the formatting menu, as a quiet tool with words for its icon.
fn formatting_button(t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id("composer-format")
        .debug_selector(|| "composer-format".into())
        .role(gpui::Role::Button)
        .aria_label("Formatting")
        .tooltip(crate::ui::tooltip::Tooltip::with_keys(
            "Formatting · select text",
            Some(keys::BOLD.shown()),
            *t,
        ))
        .map(reachable)
        .size(px(t.layout.icon_button))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.soft)
        .cursor_pointer()
        .hover(|s| s.bg(c.hover).text_color(c.text))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(SharedString::new_static("Aa"))
}

#[cfg(test)]
pub(crate) mod fits;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_is_taught_at_a_time_and_only_when_useful() {
        assert_eq!(key_hint_for(false, false, false), None, "nothing to do yet");
        assert_eq!(key_hint_for(false, true, false), Some(KeyHint::NewLine));
        assert_eq!(
            key_hint_for(true, true, false),
            Some(KeyHint::CancelReply),
            "a reply's way out first"
        );
        assert_eq!(key_hint_for(true, false, false), Some(KeyHint::CancelReply));
        assert_eq!(
            key_hint_for(true, true, true),
            Some(KeyHint::SendFromCode),
            "in a code block Enter is a new line, so how to send comes first"
        );
    }
}
