//! Blocking from a one-to-one conversation (M1 slice 9): its header offers Block or
//! Unblock, and while you have the other person blocked the composer gives way to a note
//! (the server refuses messages either way). Their messages elsewhere collapse in the
//! message list.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use crate::errors;
use crate::form;
use crate::shell::Shell;
use crate::theme::Theme;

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
        let other = self.one_to_one()?.id;
        let t = self.theme;
        let label = if self.client.is_blocked(other) {
            "Unblock"
        } else {
            "Block"
        };
        Some(
            form::link("toggle-block", label, t.colors.ink_muted, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_block(other, cx)))
                .into_any_element(),
        )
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
                .text_color(t.colors.ink_muted)
                .child(format!(
                    "You blocked {}. Unblock them to send messages here.",
                    other.display_name
                ))
                .into_any_element(),
        )
    }

    fn toggle_block(&mut self, user: UserId, cx: &mut Context<Self>) {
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
                    Ok(Err(e)) => {
                        this.composer_error = Some(errors::user_message(&e, "the server"))
                    }
                    Err(e) => this.composer_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
