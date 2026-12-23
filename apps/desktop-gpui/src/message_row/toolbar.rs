//! A message's hover bar (#166): its frequent tools as quiet icons whose tooltips name
//! their key, then More (⋯) with Mark unread, Forward, Remind me… (a second page of
//! the menu, `reminders::menu`), Copy text, Copy link, Edit, Report… and Delete, which a
//! right-click on the row opens too, at the pointer. While the message list has the keys,
//! the same keys act on the row whose bar is shown. When the bar shows is
//! docs/design/hover.md.

use gpui::{
    Anchor, App, ClipboardItem, Context, Div, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;

use super::model::{self, MoreAction, RowActions, Tool, ToolKey};
use crate::composer::ComposeTarget;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem};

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
pub(super) const LIST_CONTEXT: &str = "MessageList";

pub fn bind_keys(cx: &mut App) {
    let context = Some(LIST_CONTEXT);
    let tools = ToolKey::ALL.map(|key| {
        let keys = key.keys();
        match key {
            ToolKey::React => KeyBinding::new(keys, ReactToMessage, context),
            ToolKey::Reply => KeyBinding::new(keys, ReplyToMessage, context),
            ToolKey::Thread => KeyBinding::new(keys, ThreadOnMessage, context),
            ToolKey::Save => KeyBinding::new(keys, SaveMessage, context),
            ToolKey::Pin => KeyBinding::new(keys, PinMessage, context),
        }
    });
    cx.bind_keys(tools);
    cx.bind_keys([KeyBinding::new(model::DELETE_KEY, DeleteMessage, context)]);
}

/// The open More menu: on which row, in which pane, whether on its Remind me page, and
/// where it floats: at the pointer after a right-click (`at`), else under More. Every
/// opener says where, so a menu opened by keys never floats where an old right-click was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowMenu {
    pub local_id: i64,
    pub pane: ComposeTarget,
    pub remind: bool,
    pub at: Option<Point<Pixels>>,
}

impl Shell {
    /// Whether row `local_id`'s More menu is open (it holds the bar shown).
    pub(crate) fn row_menu_open_on(&self, local_id: i64) -> bool {
        self.row_menu.is_some_and(|m| m.local_id == local_id)
    }

    /// Where row menus float (More, and its Remind me page): at the pointer after a
    /// right-click, else under the More button, right edges lined up.
    pub(crate) fn place_row_menu(&self, built: Stateful<Div>) -> gpui::Div {
        let at = self.row_menu.and_then(|m| m.at);
        let (anchor, offset) = match at {
            Some(_) => (Anchor::TopLeft, point(px(0.0), px(0.0))),
            None => (Anchor::TopRight, point(px(0.0), px(4.0))),
        };
        div()
            .absolute()
            .top_full()
            .right_0()
            .child(menu::floating(built, anchor, offset, at))
    }

    /// Open row `local_id`'s More menu in `pane`: at the point `at`, or under More.
    pub(crate) fn open_row_menu(
        &mut self,
        local_id: i64,
        pane: ComposeTarget,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = Some(RowMenu {
            local_id,
            pane,
            remind: false,
            at,
        });
        self.row_menu_keys.opened(window, cx);
        cx.notify();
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
    pub(super) fn key_target_row(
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
            Some((tool, row)) => self.run_tool(tool, pane, &row, window, cx),
            None => cx.propagate(),
        }
    }

    /// The tools on `row`'s bar in `pane`.
    fn tools_on(&self, pane: ComposeTarget, row: &MessageView) -> Vec<Tool> {
        let can = self.row_actions_for(pane, row);
        let saved = row.id.is_some_and(|m| self.is_saved(m));
        let pinned = match (self.channel, row.id) {
            (Some(channel), Some(message)) => self.is_pinned(channel, message),
            _ => false,
        };
        model::tools(&can, saved, pinned)
    }

    fn run_tool(
        &mut self,
        tool: Tool,
        pane: ComposeTarget,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match tool {
            Tool::React => self.toggle_quick_reactions(row.local_id, cx),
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

    /// Do `action` from row `row`'s More menu, which was at `at` (a page that takes the
    /// menu's place opens there).
    fn run_more(
        &mut self,
        action: MoreAction,
        pane: ComposeTarget,
        row: &MessageView,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            MoreAction::MarkUnread => self.mark_unread_from(row, cx),
            MoreAction::Edit => self.start_edit(pane, row, window, cx),
            MoreAction::OnlyLinks => self.show_only_links(row, cx),
            MoreAction::CopyText => {
                cx.write_to_clipboard(ClipboardItem::new_string(row.body.clone()))
            }
            MoreAction::Forward => self.open_forward(row, window, cx),
            MoreAction::RemindMe => {
                self.remind_unless_replied = false;
                self.open_remind_page(row.local_id, pane, at, window, cx);
            }
            MoreAction::Report => self.report_row(row, window, cx),
            MoreAction::CopyLink => {
                let link = (self.channel.zip(row.id))
                    .and_then(|(channel, message)| self.client.message_link(channel, message));
                if let Some(link) = link {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    self.show_toast("Copied the link to the message", None, cx);
                }
            }
            MoreAction::Delete => self.delete_row(row, window, cx),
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
        self.open_row_menu(local_id, pane, Some(press.position), window, cx);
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_tool(tool, pane, &row, window, cx)
                }))
            }))
            .when(!more.is_empty(), |d| {
                d.child(self.render_more(pane, row, &more, cx))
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
        let open = self.row_menu_open_on(local_id);
        let reminder = row.id.and_then(|m| self.reminder_said(m));
        let mut menu = Menu::new(format!("msg-menu-{local_id}"), "Message");
        for (i, &action) in more.iter().enumerate() {
            if i > 0 && more[i - 1].group() != action.group() {
                menu = menu.separator();
            }
            menu = menu.item(more_item(action, reminder.as_deref()));
        }
        let row = row.clone();
        div()
            .relative()
            .flex_none()
            .child(
                IconButton::new(("msg-more", local_id as u64 as usize), Icon::More, "More")
                    .toggled(open)
                    .build(&t)
                    .debug_selector(|| "More".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match this.row_menu_open_on(local_id) {
                            true => this.row_menu = None,
                            false => this.open_row_menu(local_id, pane, None, window, cx),
                        }
                        cx.notify();
                    })),
            )
            .when(open && self.row_menu.is_some_and(|m| m.remind), |d| {
                d.child(self.render_remind_page(pane, &row, cx))
            })
            .when(open && !self.row_menu.is_some_and(|m| m.remind), |d| {
                let built = menu
                    .build(
                        &self.row_menu_keys,
                        |this: &mut Self| &mut this.row_menu_keys,
                        move |this, event, window, cx| {
                            let at = this.row_menu.take().and_then(|m| m.at);
                            match event {
                                MenuEvent::Chose(action) => {
                                    this.run_more(action, pane, &row, at, window, cx)
                                }
                                MenuEvent::Back | MenuEvent::Dismissed => {
                                    if let Some(rows) = this.rows_focus(pane).cloned() {
                                        window.focus(&rows, cx)
                                    }
                                }
                            }
                            cx.notify();
                        },
                        &t,
                        cx,
                    )
                    // A press on the menu stays in it, as `ContextMenu`'s: a right-click
                    // on it would otherwise reopen it at the row under it.
                    .occlude()
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.row_menu = None;
                        cx.notify();
                    }));
                // At the pointer from a right-click; under More from More.
                d.child(self.place_row_menu(built))
            })
    }
}

/// More's row for `action`, with its key where it has one.
/// More's item for `action`; Remind me… says the reminder already set (`reminder`).
fn more_item(action: MoreAction, reminder: Option<&str>) -> MenuItem<MoreAction> {
    match action {
        MoreAction::Forward => MenuItem::new(action, "Forward…").icon(Icon::Forward),
        MoreAction::RemindMe => {
            let item = MenuItem::new(action, "Remind me…").icon(Icon::Bell);
            match reminder {
                Some(set) => item.detail(set.to_owned()),
                None => item,
            }
        }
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
            .shortcut(model::DELETE_KEY)
            .danger(),
    }
}
