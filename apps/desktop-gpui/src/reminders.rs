//! Remind me on the desktop (beta slice 9): set, move or clear a reminder from a
//! message's More menu (its page is [`menu`]), "Pick a time…" in the composer's form,
//! the Reminders place in the sidebar with how many are due, and a notification when
//! one comes due. The list and its rules are client-core's (`ClientHandle::reminders`);
//! all of it only on a server that keeps reminders (`reminders.v1`).

pub(crate) mod menu;

use std::rc::Rc;

use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseDownEvent, Pixels, Point, Role,
    SharedString, StatefulInteractiveElement as _, Window,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::cache::MessageView;
use yapp_client_core::reminders::form::remind_form;
use yapp_client_core::scheduled::when::describe;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::reminders::ReminderDto;

use crate::command_form::FormFor;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::message_panel::{PanelKind, PanelRow, server_row};
use crate::message_row::RowMenu;
use crate::search::ChannelEntry;
use crate::shell::{ModalKind, Shell};
use crate::ui::menu::{Menu, MenuEvent, MenuItem};
use crate::ui::pill;
use crate::ui::row::Row;
use crate::ui::toast::OnUndo;
use menu::{RemindAction, RemindAt};

pub const REMINDERS: PanelKind = PanelKind {
    title: "Reminders",
    empty: "No reminders",
    hint: "Set one from a message's More menu: Remind me…",
    from_a_message: true,
    removable: true,
    remove_label: "Done",
};

/// The listed form of `reminder`: its message, and when it reminds (or that it's due).
pub fn reminder_row(
    reminder: &ReminderDto,
    place: Option<&ChannelEntry>,
    tz: &TimeZone,
    now: time::PrimitiveDateTime,
) -> Option<PanelRow> {
    let mut row = server_row(&reminder.message, place, tz)?;
    row.when = match reminder.due_since {
        Some(_) => "Due now".to_owned(),
        None => format!(
            "Reminds {}",
            describe(crate::local_time::wall_clock(reminder.remind_at), now)
        ),
    };
    Some(row)
}

/// What Undo does after a reminder was set, by the one it replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UndoSet {
    /// There was none: clear it.
    Clear,
    /// It moved one still waiting: put that back.
    PutBack {
        at: OffsetDateTime,
        only_if_no_reply: bool,
    },
    /// It moved one that was due, or whose time has passed: that can't be put back as
    /// it was, so there's no Undo.
    Nothing,
}

impl UndoSet {
    /// Undo for setting a reminder over `before` (the one there was, if any), at `now`.
    pub(crate) fn of(before: Option<&ReminderDto>, now: OffsetDateTime) -> UndoSet {
        match before {
            None => UndoSet::Clear,
            Some(r) if r.due_since.is_none() && r.remind_at > now => UndoSet::PutBack {
                at: r.remind_at,
                only_if_no_reply: r.only_if_no_reply,
            },
            Some(_) => UndoSet::Nothing,
        }
    }
}

impl Shell {
    /// Whether to offer Remind me: on a server that keeps reminders.
    pub(crate) fn offers_reminders(&self) -> bool {
        !self.fixture && self.client.server_has_reminders()
    }

    /// How many of your reminders are due.
    pub(crate) fn reminders_due(&self) -> usize {
        (self.client.reminders().iter())
            .filter(|r| r.due_since.is_some())
            .count()
    }

    /// Remind you of `message` (in `channel`) at `at`; `unless_replied` for your own.
    pub(crate) fn remind_me(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        at: RemindAt,
        unless_replied: bool,
        cx: &mut Context<Self>,
    ) {
        let at = match at {
            RemindAt::In(after) => Some(OffsetDateTime::now_utc() + after),
            RemindAt::At(wall) => crate::local_time::instant(wall),
        };
        let Some(at) = at else {
            self.show_problem("That time doesn't exist here");
            return cx.notify();
        };
        let before = self.client.reminder_on(message);
        let undo = UndoSet::of(before.as_ref(), OffsetDateTime::now_utc());
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.remind_me(channel, message, at, unless_replied).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(set)) => s.reminder_set(&set, undo, cx),
                    Ok(Err(e)) => s.show_failure(Some("No reminder set"), &e, cx),
                    Err(e) => s.show_problem(format!("No reminder set: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `set` was just set: say when, with Undo as `undo` says.
    pub(crate) fn reminder_set(
        &mut self,
        set: &ReminderDto,
        undo: UndoSet,
        cx: &mut Context<Self>,
    ) {
        let when = describe(
            crate::local_time::wall_clock(set.remind_at),
            crate::local_time::now(),
        );
        let (channel, message) = (set.message.channel_id, set.message.id);
        let undo: Option<OnUndo<Self>> = match undo {
            UndoSet::Clear => Some(Rc::new(move |this, _, cx| {
                this.clear_reminder(channel, message, cx)
            })),
            UndoSet::PutBack {
                at,
                only_if_no_reply,
            } => Some(Rc::new(move |this, _, cx| {
                this.put_back_reminder(channel, message, at, only_if_no_reply, cx)
            })),
            UndoSet::Nothing => None,
        };
        let text = match set.only_if_no_reply {
            true => format!("Reminder set for {when}, if nobody replies"),
            false => format!("Reminder set for {when}"),
        };
        self.show_toast(text, undo, cx);
    }

    /// Undo: put back the reminder on `message` that was moved (at `at`).
    fn put_back_reminder(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        at: OffsetDateTime,
        only_if_no_reply: bool,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .remind_me(channel, message, at, only_if_no_reply)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => s.show_failure(Some("Not put back"), &e, cx),
                    Err(e) => s.show_problem(format!("Not put back: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Clear your reminder on `message` (in `channel`), on every device.
    pub(crate) fn clear_reminder(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.clear_reminder(channel, message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => s.show_failure(Some("Not cleared"), &e, cx),
                    Err(e) => s.show_problem(format!("Not cleared: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Reminders list: due ones first, each opening its message; Done clears it.
    pub(crate) fn open_reminders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Reminders) {
            return self.close_modal(window, cx);
        }
        let (entries, tz, now) = (
            self.channel_entries(),
            self.tz.clone(),
            crate::local_time::now(),
        );
        let rows: Vec<PanelRow> = (self.client.reminders().iter())
            .filter_map(|r| {
                let place = entries.iter().find(|e| e.id == r.message.channel_id);
                reminder_row(r, place, &tz, now)
            })
            .collect();
        let load = async move { Ok(rows) };
        let done = |this: &mut Shell, channel, message, cx: &mut Context<Shell>| {
            this.clear_reminder(channel, message, cx)
        };
        self.open_message_panel(ModalKind::Reminders, REMINDERS, load, done, window, cx);
    }

    /// Your reminders changed: notify those just due, take away those cleared.
    pub(crate) fn reminders_changed(
        &mut self,
        newly_due: &[ReminderDto],
        cleared: &[MessageId],
        cx: &mut Context<Self>,
    ) {
        self.notify_reminders(newly_due, cleared, cx);
        cx.notify();
    }

    /// The menu on `local_id`'s row, on its Remind me page, where the menu was (`at`).
    pub(crate) fn open_remind_page(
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
            remind: true,
            at,
        });
        self.row_menu_keys.opened(window, cx);
    }

    /// Do `action` from row `row`'s Remind me page, which was at `at`.
    fn run_remind(
        &mut self,
        action: RemindAction,
        pane: ComposeTarget,
        row: &MessageView,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.timeline_of(pane).map(|t| t.channel());
        let (Some(channel), Some(message)) = (place, row.id) else {
            return;
        };
        // Only your own message can wait for a reply; the toggle shows only there.
        let own = row.author.id == self.client.user_id();
        let unless_replied = own && self.remind_unless_replied;
        match action {
            RemindAction::Set(at) => self.remind_me(channel, message, at, unless_replied, cx),
            RemindAction::PickTime => {
                let purpose = FormFor::Remind {
                    message,
                    unless_replied,
                };
                self.open_form(pane, remind_form(), purpose, cx);
                self.focus_composer_of(pane, window, cx);
            }
            RemindAction::UnlessReplied => {
                self.remind_unless_replied = !self.remind_unless_replied;
                self.open_remind_page(row.local_id, pane, at, window, cx);
            }
            RemindAction::Clear => self.clear_reminder(channel, message, cx),
        }
    }

    /// What More's "Remind me…" says under it while `message` has a reminder.
    pub(crate) fn reminder_said(&self, message: MessageId) -> Option<String> {
        let set = self.client.reminder_on(message)?;
        Some(match set.due_since {
            Some(_) => "Due now".to_owned(),
            None => format!(
                "Set for {}",
                describe(
                    crate::local_time::wall_clock(set.remind_at),
                    crate::local_time::now()
                )
            ),
        })
    }

    /// The More menu's Remind me page for `row`, in `pane`.
    pub(crate) fn render_remind_page(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let own = row.author.id == self.client.user_id();
        let existing = (row.id.and_then(|m| self.client.reminder_on(m))).map(|r| menu::Existing {
            at: crate::local_time::wall_clock(r.remind_at),
            due: r.due_since.is_some(),
        });
        let items = menu::entries(
            crate::local_time::now(),
            existing,
            own,
            self.remind_unless_replied,
        );
        let local_id = row.local_id;
        let built = items.into_iter().fold(
            Menu::new(format!("remind-menu-{local_id}"), "Remind me").width(280.0),
            |menu, e| {
                let mut item = MenuItem::new(e.action, e.label);
                if let Some(detail) = e.detail {
                    item = item.detail(detail);
                }
                if let Some(glyph) = e.glyph {
                    item = item.icon(glyph);
                }
                if let Some(on) = e.checked {
                    item = item.checked(on);
                }
                menu.item(item)
            },
        );
        let row = row.clone();
        let built = built
            .build(
                &self.row_menu_keys,
                |this: &mut Self| &mut this.row_menu_keys,
                move |this, event, window, cx| {
                    let at = this.row_menu.take().and_then(|m| m.at);
                    match event {
                        MenuEvent::Chose(action) => {
                            this.run_remind(action, pane, &row, at, window, cx)
                        }
                        MenuEvent::Back | MenuEvent::Dismissed => {
                            window.focus(&this.list_focus, cx)
                        }
                    }
                    cx.notify();
                },
                &t,
                cx,
            )
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.row_menu = None;
                cx.notify();
            }));
        self.place_row_menu(built)
    }

    /// The sidebar's Reminders place, with how many are due.
    pub(crate) fn render_reminders_place(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let due = self.reminders_due();
        let name = match due {
            0 => "Reminders".to_owned(),
            1 => "Reminders, 1 due".to_owned(),
            n => format!("Reminders, {n} due"),
        };
        let mut row = Row::new("open-reminders", "Reminders").lead(icon(
            Icon::Bell,
            t.layout.icon,
            t.colors.muted,
        ));
        if due > 0 {
            row = row.end(pill::count(due.to_string(), pill::Count::Unread, &t));
        }
        row.build(&t)
            .role(Role::Button)
            .aria_label(SharedString::from(name))
            .on_click(cx.listener(|this, _, window, cx| this.open_reminders(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reminder(at: OffsetDateTime, due: bool) -> ReminderDto {
        ReminderDto {
            message: crate::message_panel::tests::message(),
            remind_at: at,
            only_if_no_reply: true,
            due_since: due.then_some(at),
        }
    }

    #[test]
    fn undo_puts_back_the_reminder_that_was_moved() {
        let now = OffsetDateTime::now_utc();
        let tomorrow = now + time::Duration::days(1);
        assert_eq!(UndoSet::of(None, now), UndoSet::Clear, "a new one");
        assert_eq!(
            UndoSet::of(Some(&reminder(tomorrow, false)), now),
            UndoSet::PutBack {
                at: tomorrow,
                only_if_no_reply: true
            }
        );
        // A due one, or one whose time has just passed, can't come back as it was.
        let earlier = now - time::Duration::minutes(5);
        assert_eq!(
            UndoSet::of(Some(&reminder(earlier, true)), now),
            UndoSet::Nothing
        );
        assert_eq!(
            UndoSet::of(Some(&reminder(earlier, false)), now),
            UndoSet::Nothing
        );
    }
}
