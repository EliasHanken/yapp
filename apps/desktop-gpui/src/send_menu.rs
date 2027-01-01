//! The Send ▾ menu (#165): send silently, send later (the quick times or "Pick a
//! time…"), and your scheduled messages, to change or cancel. The chevron beside Send opens
//! it with the times and the list as submenus; ⇧⌘J's "Send later" opens the times by
//! themselves, and the composer's "Scheduled (n)" the list. Which items each has is
//! [`entries`] (plain data, tested); this view draws them with the menu kit and does
//! what's chosen (`scheduling`).

use gpui::{
    Anchor, AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, point, prelude::FluentBuilder as _, px,
};
use time::{OffsetDateTime, PrimitiveDateTime};
use yapp_client_core::scheduled::when::{describe, later_choices};
use yapp_domain::ScheduledMessageId;
use yapp_protocol::scheduled::ScheduledMessageDto;

use crate::icons::{Icon, icon};
use crate::scheduling::SENT_ALREADY;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::menu::{self, Menu, MenuEvent, MenuItem, MenuState};
use crate::ui::tooltip::Tooltip;

/// One of its menus: what it opens on, or a submenu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SendPage {
    #[default]
    Main,
    /// When to send it.
    Later,
    /// Your scheduled messages.
    Scheduled,
    /// One of them: change it or cancel it.
    One(ScheduledMessageId),
}

impl SendPage {
    /// The Scheduled button's; the others are of the ▾ beside Send.
    fn is_scheduled(self) -> bool {
        matches!(self, SendPage::Scheduled | SendPage::One(_))
    }
}

/// What an item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendAction {
    Silently,
    /// It has a submenu.
    Show(SendPage),
    /// Send it at this wall-clock time.
    At(PrimitiveDateTime),
    PickTime,
    Edit(ScheduledMessageId),
    Cancel(ScheduledMessageId),
}

/// One item of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub action: SendAction,
    pub label: String,
    /// A second line, or the time beside a quick choice.
    pub detail: Option<String>,
    pub glyph: Option<Icon>,
    pub danger: bool,
}

impl Entry {
    fn new(action: SendAction, label: impl Into<String>) -> Entry {
        Entry {
            action,
            label: label.into(),
            detail: None,
            glyph: None,
            danger: false,
        }
    }

    fn detail(self, detail: impl Into<String>) -> Entry {
        Entry {
            detail: Some(detail.into()),
            ..self
        }
    }

    fn glyph(self, glyph: Icon) -> Entry {
        Entry {
            glyph: Some(glyph),
            ..self
        }
    }
}

/// What the scheduled list needs to know about the world: the wall clock, and a
/// channel's name as the sidebar shows it.
pub(crate) struct Seen<'a> {
    pub now: PrimitiveDateTime,
    pub wall_clock: &'a dyn Fn(OffsetDateTime) -> PrimitiveDateTime,
    pub place: &'a dyn Fn(&ScheduledMessageDto) -> String,
}

/// The items of `page`. `has_text`: there's a draft to send.
pub(crate) fn entries(
    page: SendPage,
    has_text: bool,
    scheduled: &[ScheduledMessageDto],
    seen: &Seen<'_>,
) -> Vec<Entry> {
    match page {
        SendPage::Main => {
            let mut items = Vec::new();
            if has_text {
                items.push(
                    Entry::new(SendAction::Silently, "Send silently")
                        .detail("No one is notified")
                        .glyph(Icon::BellOff),
                );
                items.push(
                    Entry::new(SendAction::Show(SendPage::Later), "Send later…")
                        .glyph(Icon::Pending),
                );
            }
            if !scheduled.is_empty() || !has_text {
                items.push(
                    Entry::new(
                        SendAction::Show(SendPage::Scheduled),
                        format!("Scheduled ({})", scheduled.len()),
                    )
                    .glyph(Icon::Message),
                );
            }
            items
        }
        SendPage::Later => later_choices(seen.now)
            .into_iter()
            .map(|c| Entry::new(SendAction::At(c.at), c.label).detail(c.when))
            .chain([Entry::new(SendAction::PickTime, "Pick a time…").glyph(Icon::Edit)])
            .collect(),
        SendPage::Scheduled => scheduled
            .iter()
            .map(|m| {
                let when = describe((seen.wall_clock)(m.send_at), seen.now);
                let line = match &m.failed {
                    Some(why) => format!("Not sent · {why}"),
                    None => snippet(&m.body),
                };
                let entry = Entry::new(
                    SendAction::Show(SendPage::One(m.id)),
                    format!("{} · {when}", (seen.place)(m)),
                )
                .detail(line);
                match m.failed {
                    Some(_) => entry.glyph(Icon::Failed),
                    None => entry.glyph(Icon::Pending),
                }
            })
            .collect(),
        SendPage::One(id) => {
            let Some(m) = scheduled.iter().find(|m| m.id == id) else {
                return Vec::new();
            };
            let mut items = Vec::new();
            if m.failed.is_none() {
                items.push(Entry::new(SendAction::Edit(id), "Change…").glyph(Icon::Edit));
            }
            let remove = match m.failed {
                Some(_) => "Remove",
                None => "Cancel sending",
            };
            items.push(Entry {
                danger: true,
                ..Entry::new(SendAction::Cancel(id), remove).glyph(Icon::Close)
            });
            items
        }
    }
}

/// What `page` is called, and says at its top if it's about one message: which.
fn title(page: SendPage, scheduled: &[ScheduledMessageDto], seen: &Seen<'_>) -> String {
    match page {
        SendPage::Main => "Send options".into(),
        SendPage::Later => "Send later".into(),
        SendPage::Scheduled => "Scheduled messages".into(),
        SendPage::One(id) => match scheduled.iter().find(|m| m.id == id) {
            Some(m) => {
                let when = describe((seen.wall_clock)(m.send_at), seen.now);
                format!("{} · {} · {when}", snippet(&m.body), (seen.place)(m))
            }
            None => SENT_ALREADY.into(),
        },
    }
}

/// The menu of `page`, with those its items open.
fn page_menu(
    page: SendPage,
    has_text: bool,
    scheduled: &[ScheduledMessageDto],
    seen: &Seen<'_>,
    t: &Theme,
) -> Menu<SendAction> {
    let title = title(page, scheduled, seen);
    let id = match page {
        SendPage::Main => "send-menu",
        SendPage::Later => "send-later",
        SendPage::Scheduled => "send-scheduled",
        SendPage::One(_) => "send-one",
    };
    let items = entries(page, has_text, scheduled, seen);
    let menu = Menu::new(id, title.clone()).width(match page {
        SendPage::One(_) | SendPage::Later => 240.0,
        SendPage::Main | SendPage::Scheduled => 300.0,
    });
    let menu = match page {
        SendPage::One(_) => menu.note(title, t.colors.muted),
        SendPage::Scheduled if items.is_empty() => menu.note("Nothing scheduled.", t.colors.muted),
        _ => menu,
    };
    items.into_iter().fold(menu, |menu, e| {
        let mut item = MenuItem::new(e.action, e.label);
        if let Some(detail) = e.detail {
            item = item.detail(detail);
        }
        if let Some(glyph) = e.glyph {
            item = item.icon(glyph);
        }
        if e.danger {
            item = item.danger();
        }
        if let SendAction::Show(page) = e.action {
            item = item.submenu(page_menu(page, has_text, scheduled, seen, t));
        }
        menu.item(item)
    })
}

/// The start of a message, on one line.
fn snippet(body: &str) -> String {
    const MAX: usize = 60;
    let line: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line,
    }
}

impl Shell {
    /// Open the menu on `page`, or close it: a button (`click`) on any page of its own, a
    /// command only on that one.
    pub(crate) fn toggle_send_menu(
        &mut self,
        page: SendPage,
        click: Option<&ClickEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = click.and_then(crate::popover::pressed_at);
        self.send_menu
            .clicked_by_owner(page, pressed, |shown| match click {
                Some(_) => shown.is_scheduled() == page.is_scheduled(),
                None => *shown == page,
            });
        if self.send_menu.is_open() {
            self.send_menu_keys.opened(window, cx);
        }
        cx.notify();
    }

    /// Close it; the caret goes back to the composer.
    pub(crate) fn close_send_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_menu.close();
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// The Send, + and Aa menus were closed from somewhere else, with the keys still in them:
    /// they go to the message box, as when the menus close themselves.
    pub(crate) fn settle_composer_menus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let left = |open: bool, keys: &MenuState| !open && keys.has_focus(window);
        if left(self.send_menu.is_open(), &self.send_menu_keys)
            || left(self.add_menu.is_open(), &self.add_menu_keys)
            || left(self.format_menu.is_open(), &self.format_menu_keys)
        {
            self.focus_composer(window, cx);
        }
    }

    fn send_chose(&mut self, action: SendAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            // A submenu opened: there's nothing to do.
            SendAction::Show(_) => {}
            SendAction::Silently => {
                self.close_send_menu(window, cx);
                self.submit_as(true, window, cx);
            }
            SendAction::At(at) => {
                self.close_send_menu(window, cx);
                self.schedule_draft(at, window, cx);
            }
            SendAction::PickTime => {
                self.close_send_menu(window, cx);
                self.open_send_later_form(cx);
            }
            SendAction::Edit(id) => {
                self.close_send_menu(window, cx);
                self.change_scheduled(id, cx);
            }
            SendAction::Cancel(id) => {
                // Back on the list, on the one that takes its place.
                self.send_menu_keys.step_back();
                self.cancel_scheduled(id, cx);
            }
        }
        cx.notify();
    }

    /// Send (labelled `label`: Run for a command; its arrow alone without `in_words`),
    /// and the chevron beside it that opens the menu.
    pub(crate) fn render_send_split(
        &self,
        label: &'static str,
        in_words: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let open = self.send_menu.open_for().copied();
        div()
            .relative()
            .flex()
            .items_center()
            .child(
                crate::composer::send_button(label, in_words, &t)
                    .rounded_r(px(0.0))
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
            .child(
                div()
                    .id("send-options")
                    .debug_selector(|| "send-options".into())
                    .role(Role::Button)
                    .aria_label("Send later or silently")
                    .map(crate::ui::focus::reachable)
                    .h(px(28.0))
                    .w(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_r_full()
                    .border_l_1()
                    .border_color(c.on_act.opacity(0.22))
                    .bg(c.act)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child(icon(Icon::Unfold, 12.0, c.on_act))
                    .on_click(cx.listener(|this, click, window, cx| {
                        this.toggle_send_menu(SendPage::Main, Some(click), window, cx)
                    })),
            )
            .children(open.map(|page| self.render_send_menu(page, cx)))
            .into_any_element()
    }

    /// "Scheduled (n)", while you have scheduled messages: opens their list. Without
    /// `in_words` it's the icon and how many, and the tooltip says it.
    pub(crate) fn render_scheduled_pill(
        &self,
        in_words: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let scheduled = self.client.scheduled();
        if scheduled.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let failed = scheduled.iter().any(|m| m.failed.is_some());
        let (glyph, color) = match failed {
            true => (Icon::Failed, c.danger),
            false => (Icon::Pending, c.muted),
        };
        let label = SharedString::from(format!("Scheduled ({})", scheduled.len()));
        Some(
            div()
                .id("composer-scheduled")
                .debug_selector(|| "composer-scheduled".into())
                .role(Role::Button)
                .aria_label(label.clone())
                .map(crate::ui::focus::reachable)
                .flex_none()
                .h(px(26.0))
                .px(Theme::space(2))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded_full()
                .text_size(px(t.size.caption))
                .cursor_pointer()
                .text_color(color)
                .hover(|s| s.bg(c.hover).text_color(c.text))
                .child(icon(glyph, 12.0, color))
                .map(|d| match in_words {
                    true => d.child(label),
                    false => d
                        .child(scheduled.len().to_string())
                        .tooltip(Tooltip::builder(label, t)),
                })
                .on_click(cx.listener(|this, click, window, cx| {
                    this.toggle_send_menu(SendPage::Scheduled, Some(click), window, cx)
                }))
                .into_any_element(),
        )
    }

    /// The menu if it's open, over the top right of what it's in.
    pub(crate) fn render_open_send_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.send_menu.open_for().copied()?;
        Some(self.render_send_menu(page, cx).into_any_element())
    }

    fn render_send_menu(&self, page: SendPage, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let scheduled = self.client.scheduled();
        // A command runs: it isn't sent silently or later.
        let has_text = !self.composer.input.read(cx).text().trim().is_empty()
            && self.composer.command().is_none();
        let place = |m: &ScheduledMessageDto| self.place_name(m.channel_id);
        let seen = Seen {
            now: crate::local_time::now(),
            wall_clock: &crate::local_time::wall_clock,
            place: &place,
        };
        let built = page_menu(page, has_text, &scheduled, &seen, &t).build(
            &self.send_menu_keys,
            |this: &mut Self| &mut this.send_menu_keys,
            |this, event, window, cx| match event {
                MenuEvent::Chose(action) => this.send_chose(action, window, cx),
                MenuEvent::Opened(_) => {}
                MenuEvent::Dismissed => this.close_send_menu(window, cx),
                MenuEvent::PressedOutside(at) => {
                    this.send_menu.pressed_outside(at);
                    cx.defer_in(window, |this, window, cx| {
                        if this.send_menu_keys.has_focus(window) {
                            this.focus_composer(window, cx);
                        }
                    });
                    cx.notify();
                }
            },
            &t,
            cx,
        );
        div().absolute().top_0().right_0().child(menu::floating(
            built.opened(self.send_menu.opening()),
            Anchor::BottomRight,
            point(px(0.0), px(-6.0)),
            None,
        ))
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_domain::{ChannelId, ClientMessageId};

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-16 14:10);

    fn waiting(n: u128, failed: Option<&str>) -> ScheduledMessageDto {
        ScheduledMessageDto {
            id: ScheduledMessageId::from_uuid(uuid::Uuid::from_u128(n)),
            channel_id: ChannelId::from_uuid(uuid::Uuid::from_u128(9)),
            client_message_id: ClientMessageId::from_uuid(uuid::Uuid::from_u128(n + 50)),
            body: "standup\nin five".into(),
            reply_to: None,
            thread_root: None,
            silent: false,
            send_at: datetime!(2026-12-17 8:00 UTC),
            failed: failed.map(Into::into),
        }
    }

    fn page(page: SendPage, has_text: bool, scheduled: &[ScheduledMessageDto]) -> Vec<Entry> {
        let wall = |at: OffsetDateTime| PrimitiveDateTime::new(at.date(), at.time());
        let place = |_: &ScheduledMessageDto| "#general".to_owned();
        let seen = Seen {
            now: NOW,
            wall_clock: &wall,
            place: &place,
        };
        entries(page, has_text, scheduled, &seen)
    }

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.label.as_str()).collect()
    }

    #[test]
    fn the_first_page_offers_what_the_draft_allows() {
        assert_eq!(
            labels(&page(SendPage::Main, true, &[])),
            ["Send silently", "Send later…"]
        );
        let one = [waiting(1, None)];
        assert_eq!(
            labels(&page(SendPage::Main, true, &one)),
            ["Send silently", "Send later…", "Scheduled (1)"]
        );
        // Nothing typed: nothing to send, but the list is there.
        assert_eq!(labels(&page(SendPage::Main, false, &[])), ["Scheduled (0)"]);
    }

    #[test]
    fn send_later_offers_the_quick_times_then_picking_one() {
        let later = page(SendPage::Later, true, &[]);
        assert_eq!(
            labels(&later),
            ["Later today", "Tomorrow", "Monday", "Pick a time…"]
        );
        assert_eq!(later[0].action, SendAction::At(datetime!(2026-12-16 17:00)));
        assert_eq!(later[1].detail.as_deref(), Some("Thu 09:00"));
    }

    #[test]
    fn the_list_says_where_when_and_what_or_why_it_failed() {
        let list = page(
            SendPage::Scheduled,
            false,
            &[
                waiting(1, None),
                waiting(2, Some("You can no longer post there.")),
            ],
        );
        assert_eq!(list[0].label, "#general · tomorrow 08:00");
        assert_eq!(list[0].detail.as_deref(), Some("standup in five"));
        assert_eq!(
            list[1].detail.as_deref(),
            Some("Not sent · You can no longer post there.")
        );
        assert_eq!(list[1].glyph, Some(Icon::Failed));
    }

    #[test]
    fn one_waiting_can_change_or_cancel_and_a_failed_one_only_go() {
        let id = |n| ScheduledMessageId::from_uuid(uuid::Uuid::from_u128(n));
        let all = [waiting(1, None), waiting(2, Some("gone"))];
        assert_eq!(
            labels(&page(SendPage::One(id(1)), false, &all)),
            ["Change…", "Cancel sending"]
        );
        assert_eq!(labels(&page(SendPage::One(id(2)), false, &all)), ["Remove"]);
        assert!(
            page(SendPage::One(id(3)), false, &all).is_empty(),
            "sent meanwhile"
        );
    }

    #[test]
    fn a_long_message_is_cut_on_one_line() {
        let long = "word ".repeat(30);
        let cut = snippet(&long);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().count(), 61);
    }
}
