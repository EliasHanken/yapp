//! The shell's side of a channel's menu: a right-click on a channel's sidebar row or on
//! the open channel's name in the header opens it at the pointer, and the Menu key or
//! ⇧F10 on a sidebar row opens it under the row. It does what's chosen; Leave asks
//! first. The rows are `channel_menu`'s, or `group`'s for a group conversation.

use gpui::{AnyElement, ClipboardItem, Context, MouseDownEvent, Window};
use time::OffsetDateTime;
use yapp_client_core::cache::ChannelSummary;
use yapp_domain::{ChannelId, ChannelMedium};

use super::{ChannelAction, ChannelFacts, MuteFor, Notify, Seat, channel_menu};
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::sections::Part;
use crate::shell::Shell;
use crate::ui::menu::MenuEvent;

/// Where a channel's menu was opened from, so it shows there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Sidebar,
    Header,
}

/// Which channel the open menu is for, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChannelMenuTarget {
    pub channel: ChannelId,
    pub place: Place,
}

impl ChannelMenuTarget {
    fn new(channel: ChannelId, place: Place) -> Self {
        ChannelMenuTarget { channel, place }
    }
}

/// When a mute ends, as you'd read it now: "today 17:00".
pub(super) fn shown_end(until: OffsetDateTime) -> String {
    let now = crate::local_time::now();
    yapp_domain::when::describe(crate::local_time::wall_clock(until), now)
}

impl Shell {
    /// A right-click on `channel` (its sidebar row, or its name in the header).
    pub(crate) fn channel_right_clicked(
        &mut self,
        channel: ChannelId,
        place: Place,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let target = ChannelMenuTarget::new(channel, place);
        self.channel_menu.right_clicked(target, press, window, cx);
        cx.notify();
    }

    /// The Menu key or ⇧F10 on `channel`'s sidebar row.
    pub(crate) fn channel_keyed(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let target = ChannelMenuTarget::new(channel, Place::Sidebar);
        self.channel_menu.keyed(target, window, cx);
        cx.notify();
    }

    /// The ⋯ button on `channel`'s row: its menu, or none if it was open.
    pub(crate) fn channel_more(
        &mut self,
        channel: ChannelId,
        click: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let target = ChannelMenuTarget::new(channel, Place::Sidebar);
        self.channel_menu.button_clicked(target, click, window, cx);
        cx.notify();
    }

    pub(crate) fn channel_summary(&self, channel: ChannelId) -> Option<&ChannelSummary> {
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter())
            .find(|c| c.id == channel)
    }

    /// What `channel`'s menu needs to know.
    pub(crate) fn channel_facts(&self, ch: &ChannelSummary) -> Option<ChannelFacts> {
        let standing = self.standing_in_workspace_of(ch.id)?;
        let seat = match (self.client.voice_here(), self.client.my_voice_channel()) {
            (Some(here), _) if here == ch.id => Seat::Here,
            (_, Some(mine)) if mine == ch.id => Seat::OtherDevice,
            (_, Some(_)) => Seat::OtherCall,
            (_, None) => Seat::None,
        };
        Some(ChannelFacts {
            name: crate::voice::prose_name(ch),
            kind: ch.kind,
            medium: ch.medium,
            standing,
            unread: ch.unread,
            muted: ch.muted,
            muted_until: ch.muted_until.map(shown_end),
            timed_mute: self.client.server_has_timed_mute(),
            seat,
            may_join: self.client.may_use(ch.id, yapp_domain::ChannelUse::Join),
            bell: self.client.has_room_bell(ch.id),
            linkable: self.client.channel_link(ch.id).is_some(),
            room: self.room_powers(ch.id),
            slows: self.may_slow(ch.id),
            panels: self.manages_panels(ch.id),
            kept_out: self.sees_kept_out(ch.id),
            arrange: self.arrange_facts(ch.id),
        })
    }

    pub(super) fn channel_menu_chose(
        &mut self,
        event: MenuEvent<ChannelAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        let Some(channel) = self.channel_menu.close(window, cx).map(|t| t.channel) else {
            return;
        };
        if self.group(channel).is_some() {
            if let MenuEvent::Chose(action) = event {
                self.do_with_group(channel, action, cx);
            }
            return;
        }
        let facts = self
            .channel_summary(channel)
            .and_then(|ch| self.channel_facts(ch));
        let (MenuEvent::Chose(action), Some(facts)) = (event, facts) else {
            return;
        };
        match action {
            ChannelAction::MarkRead => self.mark_channel_read(channel, cx),
            ChannelAction::JoinVoice => self.join_voice(channel, cx),
            ChannelAction::JoinMuted => self.join_voice_muted(channel, cx),
            ChannelAction::LeaveVoice => self.leave_call(cx),
            ChannelAction::RoomBell => self.put_room_bell(channel, !facts.bell),
            // Only where the server mutes on and off: otherwise Mute has a submenu.
            ChannelAction::Mute => self.mute_channel(channel, MuteFor::Unmuted, cx),
            ChannelAction::MuteFor(how_long) => self.mute_channel(channel, how_long, cx),
            ChannelAction::Unmute => self.unmute_channel(channel, cx),
            ChannelAction::Notify(Notify::WithCount) if facts.muted => {
                self.unmute_channel(channel, cx)
            }
            ChannelAction::Notify(Notify::Mentions) if !facts.muted => {
                self.mute_channel(channel, MuteFor::Unmuted, cx)
            }
            ChannelAction::Notify(_) => {}
            ChannelAction::InvitePeople => self.open_members_for(channel, true, window, cx),
            ChannelAction::CopyLink => self.copy_channel_link(channel, &facts, cx),
            ChannelAction::Edit => self.open_channel_editor_for(channel, false, window, cx),
            ChannelAction::AddPanel => self.add_panel_to(channel, window, cx),
            ChannelAction::KeptOut => self.open_kept_out(channel, window, cx),
            ChannelAction::Leave => self.ask_to_leave(channel, &facts, window, cx),
            ChannelAction::EndRoom => self.ask_to_end_room(channel, window, cx),
            ChannelAction::MoveUp => self.move_channel(channel, true, cx),
            ChannelAction::MoveDown => self.move_channel(channel, false, cx),
            ChannelAction::MoveTo(section) => self.move_channel_to(channel, section, cx),
            ChannelAction::MoveToNew => self.new_section(Some(channel), window, cx),
            // A group's (`group.rs`).
            ChannelAction::Pin(_) => {}
            // They have submenus.
            ChannelAction::NotifyAbout | ChannelAction::Move => {}
        }
    }

    /// Put a bell on the voice room `channel`, or take it off.
    fn put_room_bell(&mut self, channel: ChannelId, on: bool) {
        if let Err(e) = self.client.set_room_bell(channel, on) {
            self.show_problem(errors::user_message(&e, "this device"));
        }
    }

    /// Mark everything in `channel` read, here and on your other devices.
    pub(crate) fn mark_channel_read(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.mark_read(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                const WHAT: &str = "Not marked read";
                match result {
                    Ok(Ok(())) => this.reload_workspaces(),
                    Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                    Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_channel_link(
        &mut self,
        channel: ChannelId,
        facts: &ChannelFacts,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.client.channel_link(channel) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        let text = match facts.medium {
            ChannelMedium::Voice => format!("Copied the link to the call in {}", facts.name),
            _ => format!("Copied the link to {}", facts.name),
        };
        self.show_toast(text, None, cx);
    }

    /// Leave the private `channel`, once you've said yes.
    fn ask_to_leave(
        &mut self,
        channel: ChannelId,
        facts: &ChannelFacts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = facts.name.trim_start_matches('#');
        let ask = asks::leave_channel(name);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let (client, me) = (this.client.clone(), this.client.user_id());
            let job = this
                .rt
                .spawn(async move { client.remove_channel_member(channel, me).await });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    const WHAT: &str = "Not left";
                    match result {
                        Ok(Ok(())) => this.channels_changed(cx),
                        Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                        Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                    }
                    cx.notify();
                });
            })
            .detach();
        });
        self.ask(confirmation, window, cx);
    }

    /// Before each draw: a channel's or a group's menu closes when that has gone (left, or
    /// removed from the lists), as does a person's whose row has, or has scrolled out of
    /// sight, and a closed menu still holding the keys gives them back.
    pub(crate) fn settle_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self
            .channel_menu
            .target()
            .map(|t| t.channel)
            .is_some_and(|id| self.channel_summary(id).is_none() && self.group(id).is_none());
        if gone {
            self.channel_menu.dismiss();
        }
        self.channel_menu.settle(window, cx);
        if self.person_menu_lost_its_row() {
            self.person_menu.dismiss();
        }
        self.person_menu.settle(window, cx);
        self.row_menu.settle(window, cx);
        self.poll_menu.settle(window, cx);
        self.settle_event_menu(window, cx);
        self.settle_play_menu(window, cx);
        self.header.settle(window, cx);
        self.settle_call_bar(window, cx);
        self.settle_call_faces(window, cx);
        self.close_person_menu_unless_drawn(Part::Shell, window, cx);
        self.settle_workspace_menu(window, cx);
        self.status_menu.settle(window, cx);
        self.settle_composer_menus(window, cx);
        self.settle_section_menu(window, cx);
        self.settle_panel_menu(window, cx);
        self.settle_panel_sheet(window, cx);
        self.settle_game_row(window, cx);
        self.settle_list_keys(window, cx);
    }

    /// The open menu, if it's `channel`'s and was opened at `place`: draw it in what was
    /// right-clicked (which must be `relative`).
    pub(crate) fn render_channel_menu(
        &self,
        channel: ChannelId,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (self.channel_menu.target()).filter(|t| t.channel == channel && t.place == place)?;
        let facts = self.channel_facts(self.channel_summary(channel)?)?;
        let menu = channel_menu(&facts, crate::local_time::now());
        self.channel_menu.render(
            menu,
            |this: &mut Self| &mut this.channel_menu,
            |this, event, window, cx| this.channel_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }
}
