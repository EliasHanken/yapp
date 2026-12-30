//! The People page's person menu (#144): right-click a member's row, press its ⋯
//! button, or the Menu key or ⇧F10 on it, for what you can do with them
//! (`crate::person_menu`, drawn by the shared `ui::menu::ContextMenu`). Blocking,
//! removing and banning still ask first, in the confirm dialog; friendship actions go
//! to the shell, which asks before Remove friend.

use gpui::{AnyElement, ClickEvent, ClipboardItem, Context, MouseDownEvent, Window};
use yapp_domain::{ChannelId, Power, UserId};
use yapp_protocol::http::MemberDto;

use super::{RunEvent, RunPanel};
use crate::calls::offers_call;
use crate::errors;
use crate::keeping_out::known::Term;
use crate::person_menu::{
    PersonAction, Places, Talk, person_actions, person_menu, with_channel, with_roles,
};
use crate::person_roles::offers_roles;
use crate::popover::pressed_at;
use crate::report_sheet::ReportSubject;
use crate::ui::menu::MenuEvent;

impl RunPanel {
    /// Call as the page is about to be drawn: the menu closes after it if its row wasn't, as
    /// it's scrolled far out of sight or whoever it was for has gone.
    pub(super) fn close_person_menu_unless_drawn(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.person_menu.target().is_none() {
            return;
        }
        self.person_menu.to_be_drawn();
        cx.defer_in(window, |this, window, cx| {
            if !this.person_menu.close_unseen(window, cx) {
                return;
            }
            // What had the keys before may have gone as well.
            if !this.frame.page.contains_focused(window, cx) && !this.keys_in_a_list(window) {
                window.focus(&this.frame.page, cx);
            }
            cx.notify();
        });
    }

    /// The row's ⋯ button was pressed: open `member`'s menu under it, or close it if it
    /// was already open there.
    pub(super) fn person_button_clicked(
        &mut self,
        member: &MemberDto,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_menu
            .button_clicked(member.clone(), click, window, cx);
        self.load_kept_out(cx);
        cx.notify();
    }

    /// `member`'s row was pressed: their menu where it was, or none if it was open.
    pub(super) fn person_pressed(
        &mut self,
        member: &MemberDto,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (at, pressed) = (click.position(), pressed_at(click));
        (self.person_menu).button_clicked_at(member.clone(), at, pressed, window, cx);
        self.load_kept_out(cx);
        cx.notify();
    }

    /// A right-click on `member`'s row: open their menu at the pointer.
    pub(super) fn person_right_clicked(
        &mut self,
        member: &MemberDto,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_menu
            .right_clicked(member.clone(), press, window, cx);
        self.load_kept_out(cx);
        cx.notify();
    }

    /// The Menu key or ⇧F10 on `member`'s row: open their menu under it.
    pub(super) fn person_keyed(
        &mut self,
        member: &MemberDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_menu.keyed(member.clone(), window, cx);
        self.load_kept_out(cx);
        cx.notify();
    }

    fn person_chose(
        &mut self,
        event: MenuEvent<PersonAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Where the menu was, for the card View profile opens there.
        let at = self.person_menu.point();
        let member = self.person_menu.close(window, cx);
        cx.notify();
        let (MenuEvent::Chose(action), Some(member)) = (event, member) else {
            return;
        };
        let user = member.user;
        match action {
            PersonAction::Message => self.message(user.id, cx),
            PersonAction::ViewProfile => {
                let workspace = self.target.workspace;
                cx.emit(RunEvent::ViewProfile(
                    workspace,
                    user,
                    at.unwrap_or_default(),
                ))
            }
            PersonAction::CopyUsername => {
                cx.write_to_clipboard(ClipboardItem::new_string(user.username))
            }
            PersonAction::Block | PersonAction::Unblock => self.toggle_block(&user, cx),
            PersonAction::Call => cx.emit(RunEvent::Call(user)),
            // The shell runs friendship actions (and asks before Remove).
            PersonAction::Friend(friend) => cx.emit(RunEvent::Friend(friend, user)),
            PersonAction::Report => cx.emit(RunEvent::Report(ReportSubject::Person {
                workspace: self.target.workspace,
                user: user.id,
                name: crate::blocking::shown_name(&user).to_owned(),
            })),
            PersonAction::SetRole(role) => self.set_role(&user, role, cx),
            PersonAction::Roles => self.show_roles_of(user.id, None, cx),
            PersonAction::TimeOut => self.start_time_out(user, false, window, cx),
            PersonAction::Remove => self.remove(&user, cx),
            PersonAction::Ban => self.ban(&user, cx),
            PersonAction::LetBackIn => {
                if let Some((here, _)) = self.kept_out_here(user.id) {
                    cx.emit(RunEvent::LetBackIn(user, here));
                }
            }
            PersonAction::KeepOutFor => {
                if let Some((here, term)) = self.kept_out_here(user.id) {
                    cx.emit(RunEvent::KeepOutFor(user, here, term));
                }
            }
            // Not offered in the panel: its rows have no composer, and their names aren't in a text.
            // Joining them, ringing them again, talking aside to them, how you hear them, and hosting voice, are in the voice lists and the call; someone
            // is kept out of a channel from the channel, though they're let back in here too.
            PersonAction::Join(_)
            | PersonAction::RingAgain(_)
            | PersonAction::Wave(_)
            | PersonAction::Aside(_)
            | PersonAction::Mention
            | PersonAction::TheText
            | PersonAction::Volume(_)
            | PersonAction::MuteForMe(_)
            | PersonAction::Listen(_)
            | PersonAction::AnotherSound
            | PersonAction::StopSound
            | PersonAction::ShareVolume(_)
            | PersonAction::QuieterShares(_)
            | PersonAction::MuteSounds
            | PersonAction::UnmuteSounds
            | PersonAction::Voice(_)
            | PersonAction::Tile(_)
            | PersonAction::PopOut
            | PersonAction::PutBack
            | PersonAction::GoToTile
            | PersonAction::Pin(_)
            | PersonAction::KeepOut => {}
        }
    }

    /// The channel behind the page, if `user` is kept out of it now, and what does.
    fn kept_out_here(&self, user: UserId) -> Option<((ChannelId, String), Term)> {
        let here = self.target.open_channel.clone()?;
        let term = self.kept_out.term(here.0, user)?;
        Some((here, term))
    }

    /// Ask who is kept out of the channel behind the page: again as each menu opens, since
    /// nobody is told when it changes.
    pub(super) fn load_kept_out(&mut self, cx: &mut Context<Self>) {
        let Some((channel, _)) = self.target.open_channel else {
            return;
        };
        let number = self.kept_out.ask(channel);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.channel_bans(channel).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(bans)) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.kept_out.arrived(number, bans) {
                    cx.notify();
                }
            });
        }));
    }

    /// Open (or start) the one-to-one conversation with `user`; the shell shows it.
    fn message(&mut self, user: UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.open_direct(&[user]).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(channel)) => cx.emit(RunEvent::OpenDirect(channel)),
                    Ok(Err(e)) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// The open menu, if it is `user`'s: beside the row it was opened from.
    pub(super) fn render_person_menu(
        &self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let member = self.person_menu.target().filter(|m| m.user.id == user)?;
        let blocked = self.client.is_blocked(user);
        let moderation = self.client.server_has_moderation();
        let friend = (crate::friends::offered(&self.client) && !blocked && !member.user.bot)
            .then(|| self.client.friend_state(user));
        let actions = person_actions(
            self.me,
            self.target.standing,
            member,
            blocked,
            moderation,
            friend,
            Talk {
                call: offers_call(&self.client, &member.user),
                join: None,
                wave: None,
            },
        );
        let actions = match offers_roles(&self.client, self.target.standing, member) {
            true => with_roles(actions),
            false => actions,
        };
        let may = (self.target.standing).may_on(Power::BanFromChannel, Some(member.stands_at()));
        let here = self.kept_out_here(user).filter(|_| may && user != self.me);
        let actions = match here {
            Some(_) => with_channel(actions, true),
            None => actions,
        };
        let places = Places {
            here: here.as_ref().map(|((_, name), _)| name.as_str()),
            ..Places::default()
        };
        self.person_menu.render(
            person_menu(&member.user, &actions, &places),
            |this: &mut Self| &mut this.person_menu,
            |this, event, window, cx| this.person_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }
}
