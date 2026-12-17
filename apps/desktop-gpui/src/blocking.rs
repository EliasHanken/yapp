//! Blocking from a one-to-one conversation (M1 slice 9): its top bar has a Block button
//! (asking first, #143) or Unblock, and while you have the other person blocked the composer gives way to a note
//! (the server refuses messages either way). Their messages elsewhere collapse in the
//! message list.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use crate::confirm::{Confirmation, asks};
use crate::icons::Icon;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::{danger_icon_button, icon_button};

/// How someone is named in a question: their display name, or their username.
pub(crate) fn shown_name(user: &UserDto) -> &str {
    if user.display_name.is_empty() {
        &user.username
    } else {
        &user.display_name
    }
}

impl Shell {
    /// The other person in the open conversation, if it is one-to-one.
    pub(crate) fn one_to_one(&self) -> Option<&UserDto> {
        let id = self.channel?;
        match self.directs.iter().find(|d| d.id == id)?.others.as_slice() {
            [other] => Some(other),
            _ => None,
        }
    }

    pub(crate) fn render_block_toggle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let other = self.one_to_one()?;
        let t = self.theme;
        let button = if self.client.is_blocked(other.id) {
            let id = other.id;
            icon_button("toggle-block", Icon::Unblock, "Unblock", &t)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_block(id, cx)))
        } else {
            let other = other.clone();
            danger_icon_button("toggle-block", Icon::Block, "Block", &t).on_click(
                cx.listener(move |this, _, window, cx| this.ask_to_block(&other, window, cx)),
            )
        };
        Some(button.into_any_element())
    }

    /// Block `user` once you've said yes.
    pub(crate) fn ask_to_block(
        &mut self,
        user: &UserDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = user.id;
        let ask = asks::block(shown_name(user));
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            if !this.client.is_blocked(id) {
                this.toggle_block(id, cx)
            }
        });
        self.ask(confirmation, window, cx);
    }

    /// In place of the composer, while you have the other person blocked.
    pub(crate) fn render_blocked_note(&self) -> Option<AnyElement> {
        let other = self.one_to_one()?;
        if !self.client.is_blocked(other.id) {
            return None;
        }
        let t = self.theme;
        Some(
            div()
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(3))
                .border_t_1()
                .border_color(t.colors.line)
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(format!(
                    "You blocked {}. Unblock them to send messages here.",
                    other.display_name
                ))
                .into_any_element(),
        )
    }

    pub(crate) fn toggle_block(&mut self, user: UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match client.is_blocked(user) {
                true => client.unblock(user).await,
                false => client.block(user).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
