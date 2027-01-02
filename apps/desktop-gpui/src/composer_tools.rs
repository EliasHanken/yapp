//! What you can add to a message (M3 slice 11, "Composer, ours"), in the channel's field and the
//! thread's alike: the + menu, which has everything, apps' commands in the channel too, and the
//! emoji button. The Aa menu it opens formats the selection, or starts a format at the caret.

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, point, px,
};
use yapp_client_core::commands::{POLL, apps_of, args_of};
use yapp_client_core::composer::Visual;
use yapp_client_core::format::Format;
use yapp_domain::{InstallationId, Tone};

use crate::composer::ComposeTarget;
use crate::emoji_picker::EmojiTarget;
use crate::icons::Icon;
use crate::keys;
use crate::send_menu::SendPage;
use crate::shell::Shell;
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

/// Written before an emoji's name, it lists them.
const BEGINS_EMOJI: &str = ":";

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

impl Shell {
    /// The + of `target`'s field: all there is to add is in its menu.
    pub(crate) fn render_add(&self, target: ComposeTarget, cx: &mut Context<Self>) -> AnyElement {
        let add = IconButton::new("composer-add", Icon::Add, "Add, mention or format");
        // Over it a hint would lie on the menu that opens there.
        let is_open =
            self.tools_for == target && (self.add_menu.is_open() || self.format_menu.is_open());
        let add = if is_open { add.no_tooltip() } else { add };
        add.build(&self.theme)
            .debug_selector(|| "composer-add".into())
            .on_click(cx.listener(move |this, click, window, cx| {
                this.toggle_add_menu(target, click, window, cx)
            }))
            .into_any_element()
    }

    /// What that + opens, and the formats its menu opens.
    pub(crate) fn render_add_menus(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let here = self.tools_for == target;
        let adds =
            (here && self.add_menu.is_open()).then(|| self.render_add_menu(cx).into_any_element());
        let formats = (here && self.format_menu.is_open())
            .then(|| self.render_format_menu(cx).into_any_element());
        adds.into_iter().chain(formats).collect()
    }

    /// The emoji button of `target`'s field.
    pub(crate) fn render_emoji_button(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        IconButton::new("composer-emoji", Icon::Emoji, "Emoji")
            .shortcut(BEGINS_EMOJI)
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
    pub(crate) fn fun_within_reach(&self, target: ComposeTarget) -> bool {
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

    /// Close the Aa menu; the caret goes back to its composer.
    pub(crate) fn close_format_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.format_menu.close();
        self.focus_composer_of(self.tools_for, window, cx);
        cx.notify();
    }

    /// `menu` with what has a button elsewhere, and here only an arrow: a voice message, and the
    /// ways to send. An order is sent as it is.
    fn with_ways_to_send(&self, mut menu: Menu<Add>, cx: &App) -> Menu<Add> {
        let target = self.tools_for;
        let in_channel = target == ComposeTarget::Channel;
        if in_channel && self.asks_agent().is_some() {
            return menu;
        }
        if self.may_record_in(target) {
            menu = menu.item(
                MenuItem::new(Add::Voice, "Voice message")
                    .icon(Icon::Mic)
                    .shortcut(keys::RECORD.shown()),
            );
        }
        // A reply in a thread is sent now.
        if !in_channel {
            return menu;
        }
        let scheduled = self.client.scheduled().len();
        let is_written = !self.composer.is_blank(cx) && self.composer.command().is_none();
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
    fn render_add_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        menu = menu
            .item(
                MenuItem::new(Add::Mention, "Mention someone")
                    .icon(Icon::AtSign)
                    .hint("@"),
            )
            .item(
                MenuItem::new(Add::Emoji, "Emoji")
                    .icon(Icon::Emoji)
                    .hint(BEGINS_EMOJI),
            )
            .item(
                MenuItem::new(Add::Formatting, "Formatting")
                    .icon(Icon::Bold)
                    .hint("Aa"),
            )
            .item(
                MenuItem::new(Add::Actions, "Actions")
                    .icon(Icon::Actions)
                    .shortcut(keys::ACTIONS.shown()),
            );
        menu = self.with_ways_to_send(menu, cx);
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

#[cfg(test)]
pub(crate) mod fits;
