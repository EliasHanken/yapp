//! The members panel's person menu (#144): right-click a member's row, or press its ⋯
//! button, for what you can do with them (`crate::person_menu`). Blocking, removing and
//! banning still ask first, in the confirm dialog.

use gpui::{
    Anchor, AnyElement, ClickEvent, ClipboardItem, Context, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Styled as _,
    Window, div, point, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::MemberDto;

use super::{MembersEvent, MembersPanel};
use crate::errors;
use crate::person_menu::{PersonAction, person_actions, person_menu};
use crate::popover;
use crate::report_sheet::ReportSubject;
use crate::ui::menu::{self, MenuEvent};

/// Whose menu is open, and where: at the pointer after a right-click, or under the
/// row's ⋯ button (`at` is `None`).
pub(super) struct OpenPersonMenu {
    member: MemberDto,
    at: Option<Point<Pixels>>,
}

impl MembersPanel {
    /// The row's ⋯ button was pressed: open `member`'s menu under it, or close it if it
    /// was already open there.
    pub(super) fn person_button_clicked(
        &mut self,
        member: &MemberDto,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self
            .person_menu
            .as_ref()
            .is_some_and(|m| m.member.user.id == member.user.id && m.at.is_none());
        if !same {
            // Another row's button: the press that closed the open menu shouldn't keep
            // this one shut.
            self.person_toggle.close();
        }
        self.person_toggle.clicked(popover::pressed_at(click));
        self.person_menu = Some(OpenPersonMenu {
            member: member.clone(),
            at: None,
        });
        if self.person_toggle.is_open() {
            self.person_keys.opened(window, cx);
        }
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
        self.person_toggle.close();
        self.person_toggle.clicked(None);
        self.person_menu = Some(OpenPersonMenu {
            member: member.clone(),
            at: Some(press.position),
        });
        self.person_keys.opened(window, cx);
        cx.notify();
    }

    /// Close the menu and give the keys back to the panel.
    fn close_person_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.person_toggle.close();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn person_chose(
        &mut self,
        event: MenuEvent<PersonAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_person_menu(window, cx);
        let (MenuEvent::Chose(action), Some(open)) = (event, self.person_menu.take()) else {
            return;
        };
        let user = open.member.user;
        match action {
            PersonAction::Message => self.message(user.id, cx),
            PersonAction::CopyUsername => {
                cx.write_to_clipboard(ClipboardItem::new_string(user.username))
            }
            PersonAction::Block | PersonAction::Unblock => self.toggle_block(&user, cx),
            PersonAction::Report => cx.emit(MembersEvent::Report(ReportSubject::Person {
                workspace: self.target.workspace,
                user: user.id,
                name: crate::blocking::shown_name(&user).to_owned(),
            })),
            PersonAction::SetRole(role) => self.set_role(user.id, role, cx),
            PersonAction::Remove => self.remove(&user, cx),
            PersonAction::Ban => self.ban(&user, cx),
            // Not offered in the panel: its rows have no profile card or composer.
            PersonAction::ViewProfile | PersonAction::Mention => {}
        }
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
                    Ok(Ok(channel)) => cx.emit(MembersEvent::OpenDirect(channel)),
                    Ok(Err(e)) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// The open menu, if it is `user`'s: placed under the row's ⋯ button, which it
    /// belongs beside in the tree.
    pub(super) fn render_person_menu(
        &self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self
            .person_menu
            .as_ref()
            .filter(|m| self.person_toggle.is_open() && m.member.user.id == user)?;
        let blocked = self.client.is_blocked(user);
        let moderation = self.client.server_has_moderation();
        let actions = person_actions(
            self.me,
            self.target.my_role,
            &open.member,
            blocked,
            moderation,
        );
        let built = person_menu(&open.member.user, &actions)
            .build(
                &self.person_keys,
                |this: &mut Self| &mut this.person_keys,
                |this, event, window, cx| this.person_chose(event, window, cx),
                &self.theme,
                cx,
            )
            // A right-click on the menu stays in it rather than reaching the row below.
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                this.person_toggle.pressed_outside(press.position);
                // Give the keys back to the panel, unless the press put them elsewhere.
                cx.defer_in(window, |this, window, cx| {
                    if this.person_keys.has_focus(window) {
                        window.focus(&this.focus, cx);
                    }
                });
                cx.notify();
            }));
        // From the pointer, the menu opens down and right of it; from the button, below
        // it, right edges lined up.
        let (anchor, offset) = match open.at {
            Some(_) => (Anchor::TopLeft, point(px(0.0), px(0.0))),
            None => (Anchor::TopRight, point(px(0.0), px(4.0))),
        };
        Some(
            div()
                .absolute()
                .top_full()
                .right_0()
                .child(menu::floating(built, anchor, offset, open.at))
                .into_any_element(),
        )
    }
}
