//! A message's hover bar (#166): its frequent tools as quiet icons whose tooltips name
//! their key, then More (⋯) with Mark unread, Forward, Remind me… (a second page of
//! the menu, `reminders::menu`), Copy text, Copy link, Edit, Report… and Delete, which a
//! right-click on the row opens too, at the pointer. While the message list has the keys,
//! the same keys act on the row whose bar is shown. When the bar shows is
//! docs/design/hover.md.

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, InteractiveElement, IntoElement,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, actions, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{AttachmentId, ChannelId, MessageId};
use yapp_protocol::http::AttachmentDto;

use super::model::{self, MoreAction, RowActions, Tool, ToolKey};
use crate::composer::ComposeTarget;
use crate::file_menu;
use crate::icons::Icon;
use crate::links;
use crate::reminders::menu::RemindAction;
use crate::sections::Part;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

actions!(
    yapp_message,
    [
        ReactToMessage,
        ReplyToMessage,
        ThreadOnMessage,
        SaveMessage,
        PinMessage,
        DeleteMessage
    ]
);

/// The message list's own context: the keys work while it has focus.
pub(crate) const LIST_CONTEXT: &str = "MessageList";

/// Whose More menu is open: which row's, in which pane, or of which file or link in it.
#[derive(Clone, Debug, PartialEq)]
pub struct RowMenu {
    local_id: i64,
    pub pane: ComposeTarget,
    file: Option<AttachmentId>,
    /// Its words and its address.
    link: Option<(SharedString, SharedString)>,
    /// Whether the link's rows come after the message's own.
    link_last: bool,
}

impl RowMenu {
    pub fn of_message(local_id: i64, pane: ComposeTarget) -> RowMenu {
        RowMenu {
            local_id,
            pane,
            file: None,
            link: None,
            link_last: false,
        }
    }

    /// The same for a link in it, as its words and its address.
    pub(crate) fn with_link(self, link: Option<(SharedString, SharedString)>) -> RowMenu {
        RowMenu { link, ..self }
    }

    /// The message's menu still, with the rows of `link` after its own.
    pub(crate) fn with_link_last(self, link: Option<(SharedString, SharedString)>) -> RowMenu {
        RowMenu {
            link_last: true,
            ..self.with_link(link)
        }
    }

    /// Its row's own among the numbers of elements.
    pub(crate) fn key(&self) -> usize {
        self.local_id as u64 as usize
    }

    pub fn of_file(local_id: i64, pane: ComposeTarget, file: AttachmentId) -> RowMenu {
        RowMenu {
            file: Some(file),
            ..RowMenu::of_message(local_id, pane)
        }
    }

    /// The file it's for among those of `row`.
    fn file_in<'a>(&self, row: &'a MessageView) -> Option<&'a AttachmentDto> {
        row.attachments.iter().find(|f| Some(f.id) == self.file)
    }
}

impl Shell {
    /// Whether the menu of row `local_id` in `pane` is open, or of a file in it (it holds
    /// the bar shown).
    pub(crate) fn row_menu_open_on(&self, pane: ComposeTarget, local_id: i64) -> bool {
        (self.row_menu.target()).is_some_and(|m| (m.pane, m.local_id) == (pane, local_id))
    }

    /// Call as `part` is about to be drawn: a row's menu there closes after it if the row
    /// wasn't drawn (it scrolled out of sight, or was deleted), or it would keep the keys.
    pub(crate) fn close_row_menu_unless_drawn(
        &mut self,
        part: Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.row_menu.target().map(|m| Part::of(m.pane)) != Some(part) {
            return;
        }
        self.row_menu.to_be_drawn();
        cx.defer_in(window, |this, window, cx| {
            if this.row_menu.close_unseen(window, cx) {
                cx.notify();
            }
        });
    }

    /// The message keys, on `pane`'s message list (`.on_action` on its element).
    pub(crate) fn on_message_keys<E: InteractiveElement>(
        &self,
        el: E,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> E {
        el.on_action(cx.listener(move |this, _: &ReactToMessage, window, cx| {
            this.press_tool_key(pane, ToolKey::React, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &ReplyToMessage, window, cx| {
            this.press_tool_key(pane, ToolKey::Reply, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &ThreadOnMessage, window, cx| {
            this.press_tool_key(pane, ToolKey::Thread, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &SaveMessage, window, cx| {
            this.press_tool_key(pane, ToolKey::Save, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &PinMessage, window, cx| {
            this.press_tool_key(pane, ToolKey::Pin, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &DeleteMessage, window, cx| {
            match this.key_target_row(pane, window) {
                Some(row) if this.row_actions_for(pane, &row).delete => {
                    this.delete_row(&row, window, cx)
                }
                _ => cx.propagate(),
            }
        }))
    }

    /// The row in `pane` the message keys act on: the one whose bar the pointer is on,
    /// the keyboard's, or the one under the pointer, while the list itself has focus
    /// (not a box or a menu inside it, where letters type).
    pub(crate) fn key_target_row(
        &self,
        pane: ComposeTarget,
        window: &Window,
    ) -> Option<MessageView> {
        if !self.rows_focus(pane)?.is_focused(window) {
            return None;
        }
        let local_id =
            model::key_target(self.cursor_in(pane), self.hovered_row, self.over_toolbar)?;
        match pane {
            ComposeTarget::Channel => self.list.as_ref()?.loaded_row(local_id),
            ComposeTarget::Thread => self.thread.as_ref()?.list.loaded_row(local_id),
        }
    }

    fn press_tool_key(
        &mut self,
        pane: ComposeTarget,
        key: ToolKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = self.key_target_row(pane, window).and_then(|row| {
            let tools = self.tools_on(pane, &row);
            model::pressed(key, &tools).map(|tool| (tool, row))
        });
        match pressed {
            Some((tool, row)) => self.run_tool(tool, pane, &row, true, window, cx),
            None => cx.propagate(),
        }
    }

    /// The tools on `row`'s bar in `pane`.
    pub(super) fn tools_on(&self, pane: ComposeTarget, row: &MessageView) -> Vec<Tool> {
        let can = self.row_actions_for(pane, row);
        let saved = row.id.is_some_and(|m| self.is_saved(m));
        let pinned = match (self.channel, row.id) {
            (Some(channel), Some(message)) => self.is_pinned(channel, message),
            _ => false,
        };
        model::tools(&can, saved, pinned)
    }

    /// Do what `tool` says to `row`; `keyed`: by key.
    fn run_tool(
        &mut self,
        tool: Tool,
        pane: ComposeTarget,
        row: &MessageView,
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match tool {
            Tool::React => self.toggle_quick_reactions(pane, row.local_id, keyed, window, cx),
            Tool::Reply => self.start_reply(pane, row, window, cx),
            Tool::Thread => self.open_thread(row, window, cx),
            Tool::Save { saved } => {
                if let (Some(channel), Some(message)) = (self.channel, row.id) {
                    self.set_saved(channel, message, !saved, cx)
                }
            }
            Tool::Pin { pinned } => {
                if let (Some(channel), Some(message)) = (self.channel, row.id) {
                    self.set_pinned(channel, message, !pinned, cx)
                }
            }
        }
    }

    /// Do `action` from row `row`'s More menu, or from that of what `menu` is for in it.
    fn run_more(
        &mut self,
        action: MoreAction,
        menu: &RowMenu,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = menu.pane;
        match action {
            MoreAction::OpenLink => {
                if let Some((words, address)) = &menu.link {
                    self.open_link(words, address, window, cx);
                }
            }
            MoreAction::CopyAddress => {
                if let Some((words, address)) = &menu.link {
                    self.copy_address(words, address, cx);
                }
            }
            MoreAction::File(action) => {
                if let Some(file) = menu.file_in(row) {
                    self.run_file(action, file, Some((pane, row)), window, cx);
                }
            }
            MoreAction::MarkUnread => self.mark_unread_from(row, cx),
            MoreAction::Edit => self.start_edit(pane, row, window, cx),
            MoreAction::OnlyLinks => self.show_only_links(row, cx),
            MoreAction::CopyText => {
                cx.write_to_clipboard(ClipboardItem::new_string(row.body.clone()))
            }
            MoreAction::Forward => self.open_forward(row, window, cx),
            // It has a submenu, of these.
            MoreAction::RemindMe => {}
            MoreAction::Remind(action) => self.run_remind(action, pane, row, window, cx),
            MoreAction::Report => self.report_row(row, window, cx),
            MoreAction::CopyLink => {
                if let Some((channel, message)) = self.channel.zip(row.id) {
                    self.copy_message_link(channel, message, cx);
                }
            }
            MoreAction::Delete => self.delete_row(row, window, cx),
        }
    }

    /// Put the link to `message` in `channel` on the clipboard.
    pub(crate) fn copy_message_link(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        cx: &mut Context<Self>,
    ) {
        if let Some(link) = self.client.message_link(channel, message) {
            cx.write_to_clipboard(ClipboardItem::new_string(link));
            self.say_in_sight(Ok("Copied the link to the message"), cx);
        }
    }

    /// A right-click on row `local_id` in `pane`: its More menu, at the pointer.
    pub(crate) fn row_right_clicked(
        &mut self,
        local_id: i64,
        pane: ComposeTarget,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = RowMenu::of_message(local_id, pane);
        self.row_menu.right_clicked(target, press, window, cx);
        cx.notify();
    }

    /// The bar, top right of a row: drawn only while shown.
    pub(super) fn row_actions(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        can: RowActions,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let id = row.local_id as u64 as usize;
        let local_id = row.local_id;
        let tools = self.tools_on(pane, row);
        let more = model::more(&can);
        div()
            // It reaches above its row, over the one before: it blocks that row's hover
            // (the scroll wheel still goes through) and keeps itself shown while the
            // pointer is on it (docs/design/hover.md). It's only drawn while shown.
            .id(("msg-actions", id))
            .block_mouse_except_scroll()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let now = if *over {
                    Some(local_id)
                } else {
                    this.over_toolbar.filter(|&r| r != local_id)
                };
                if now != this.over_toolbar {
                    this.over_toolbar = now;
                    cx.notify();
                }
            }))
            .role(gpui::Role::Toolbar)
            .aria_label("Message actions")
            .absolute()
            .top(px(-14.0))
            .right(Theme::space(4))
            .flex()
            .items_center()
            .gap(px(1.0))
            .p(px(2.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_sm()
            .children(tools.into_iter().filter(|t| model::on_bar(*t)).map(|tool| {
                let (glyph, label) = tool.look();
                let row = row.clone();
                IconButton::new(
                    SharedString::from(format!("msg-{label}-{id}")),
                    glyph,
                    label,
                )
                .shortcut(tool.keys())
                .build(&t)
                .debug_selector(move || format!("{tool:?}"))
                .on_click(cx.listener(
                    move |this, pressed: &ClickEvent, window, cx| {
                        this.run_tool(tool, pane, &row, pressed.is_keyboard(), window, cx)
                    },
                ))
            }))
            .map(|d| match more.is_empty() {
                false => d.child(self.render_more(pane, row, &more, cx)),
                // A file in it can have a menu all the same.
                true => d.children(self.render_row_menu(pane, row, &more, cx)),
            })
    }

    /// More (⋯) and its menu while it's open.
    fn render_more(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        more: &[MoreAction],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let local_id = row.local_id;
        let open = self.row_menu_open_on(pane, local_id);
        div()
            .relative()
            .flex_none()
            .child(
                IconButton::new(("msg-more", local_id as u64 as usize), Icon::More, "More")
                    .look(Look::open(open))
                    .build(&t)
                    .debug_selector(|| "More".to_owned())
                    .on_click(cx.listener(move |this, click, window, cx| {
                        let target = RowMenu::of_message(local_id, pane);
                        this.row_menu.button_clicked(target, click, window, cx);
                        cx.notify();
                    })),
            )
            // At the pointer from a right-click; under More from More.
            .children(self.render_row_menu(pane, row, more, cx))
    }

    /// The menu of `row` in `pane` while it's open: what `more` offers, under the rows of
    /// the file or the link in it that it was opened on, if it was. By key, a link's come last.
    pub(crate) fn render_row_menu(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        more: &[MoreAction],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.row_menu_open_on(pane, row.local_id) {
            return None;
        }
        let target = self.row_menu.target()?.clone();
        let file = target.file_in(row);
        if target.file.is_some() && file.is_none() {
            // It was taken off the message meanwhile.
            return None;
        }
        let of_file = file.map(|f| file_menu::rows(self.file_thing(row, pane, f)));
        let of_file = of_file.into_iter().flatten().map(MoreAction::File);
        let of_link = [MoreAction::OpenLink, MoreAction::CopyAddress];
        let of_link = of_link.into_iter().filter(|_| target.link.is_some());
        let own = more.iter().copied();
        let actions: Vec<_> = match target.link_last {
            true => own.chain(of_link).collect(),
            false => of_link.chain(of_file).chain(own).collect(),
        };
        let name = match (file, &target.link) {
            (Some(file), _) => file_menu::menu_name(file),
            (None, Some((_, address))) if !target.link_last => links::menu_name(address),
            (None, _) => "Message".into(),
        };
        let reminder = row.id.and_then(|m| self.reminder_said(m));
        let mut menu = Menu::new(format!("msg-menu-{}", row.local_id), name);
        for (i, &action) in actions.iter().enumerate() {
            if i > 0 && actions[i - 1].group() != action.group() {
                menu = menu.separator();
            }
            let item = more_item(action, reminder.as_deref());
            menu = menu.item(match action {
                MoreAction::RemindMe => item.submenu(self.remind_menu(row)),
                _ => item,
            });
        }
        let row = row.clone();
        self.row_menu.render(
            menu,
            |this: &mut Self| &mut this.row_menu,
            move |this, event, window, cx| {
                cx.notify();
                match event {
                    MenuEvent::Opened(_) => this.remind_unless_replied = false,
                    // Set in place, for what's chosen next.
                    MenuEvent::Chose(MoreAction::Remind(RemindAction::UnlessReplied)) => {
                        this.remind_unless_replied = !this.remind_unless_replied
                    }
                    MenuEvent::Chose(action) => {
                        this.row_menu.close(window, cx);
                        this.run_more(action, &target, &row, window, cx)
                    }
                    MenuEvent::Dismissed | MenuEvent::PressedOutside(_) => {
                        this.row_menu.close(window, cx);
                    }
                }
            },
            &self.theme,
            cx,
        )
    }
}

/// More's item for `action`; Remind me… says the reminder already set (`reminder`).
fn more_item(action: MoreAction, reminder: Option<&str>) -> MenuItem<MoreAction> {
    match action {
        MoreAction::File(file) => file.item(action),
        MoreAction::OpenLink => MenuItem::new(action, "Open link").icon(Icon::OpenExternally),
        MoreAction::CopyAddress => MenuItem::new(action, "Copy address").icon(Icon::Copy),
        MoreAction::Forward => MenuItem::new(action, "Forward…").icon(Icon::Forward),
        MoreAction::RemindMe => {
            let item = MenuItem::new(action, "Remind me…").icon(Icon::Bell);
            match reminder {
                Some(set) => item.detail(set.to_owned()),
                None => item,
            }
        }
        MoreAction::Remind(_) => MenuItem::new(action, "Remind me"),
        MoreAction::Report => MenuItem::new(action, "Report…").icon(Icon::Report),
        MoreAction::MarkUnread => {
            MenuItem::new(action, "Mark unread from here").icon(Icon::Message)
        }
        MoreAction::CopyText => MenuItem::new(action, "Copy text").icon(Icon::Copy),
        MoreAction::CopyLink => MenuItem::new(action, "Copy link to the message").icon(Icon::Link),
        MoreAction::Edit => MenuItem::new(action, "Edit").icon(Icon::Edit),
        MoreAction::OnlyLinks => MenuItem::new(action, "Show only the link")
            .icon(Icon::StopWatching)
            .detail("Takes the card off for everyone"),
        MoreAction::Delete => MenuItem::new(action, "Delete")
            .icon(Icon::Delete)
            .shortcut(crate::keys::DELETE.shown())
            .danger(),
    }
}
