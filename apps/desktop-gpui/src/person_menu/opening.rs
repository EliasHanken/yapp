//! The shell's side of the person menu (#144): a right-click on a message's author (name
//! or picture, in the channel or a thread), a one-to-one conversation in the sidebar, or
//! a face in a call opens it at the pointer. It runs the everyday actions; Block asks
//! first, as the conversation's Block button does.

use gpui::{
    Anchor, AnyElement, ClipboardItem, Context, FocusHandle, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, Pixels, Point, Window, point, px,
};
use yapp_protocol::http::UserDto;

use super::{PersonAction, everyday_actions, mention_text, person_menu};
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::ui::menu::{self, MenuEvent};

/// The open menu: whose, where it was opened, and what had the keys before.
pub(crate) struct OpenPersonMenu {
    user: UserDto,
    at: Point<Pixels>,
    restore: Option<FocusHandle>,
}

impl Shell {
    /// A right-click on `user`: open their menu at the pointer.
    pub(crate) fn open_person_menu(
        &mut self,
        user: UserDto,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keep the first place the keys were, if a menu is open already.
        let restore = match self.person_menu.take() {
            Some(open) => open.restore,
            None => window.focused(cx),
        };
        self.person_menu = Some(OpenPersonMenu {
            user,
            at: press.position,
            restore,
        });
        self.person_menu_keys.opened(window, cx);
        cx.notify();
    }

    /// Close the menu without doing anything, the keys going back where they were.
    pub(crate) fn close_person_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.person_menu.take() {
            if let Some(focus) = open.restore {
                window.focus(&focus, cx);
            }
            cx.notify();
        }
    }

    /// Whether Mention has somewhere to put the name: a channel or conversation is open
    /// and its composer is shown.
    fn can_mention(&self) -> bool {
        !self.fixture
            && self.channel.is_some()
            && self
                .one_to_one()
                .is_none_or(|other| !self.client.is_blocked(other.id))
    }

    fn person_menu_chose(
        &mut self,
        event: MenuEvent<PersonAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let MenuEvent::Chose(action) = event else {
            return self.close_person_menu(window, cx);
        };
        let Some(open) = self.person_menu.take() else {
            return;
        };
        if let Some(focus) = &open.restore {
            window.focus(focus, cx);
        }
        let user = open.user;
        match action {
            PersonAction::ViewProfile => {
                self.open_profile_card(user, Opener::Author, open.at, window, cx)
            }
            PersonAction::Message => self.open_conversation_with(user.id, cx),
            PersonAction::Mention => self.mention(&user, window, cx),
            PersonAction::CopyUsername => {
                cx.write_to_clipboard(ClipboardItem::new_string(user.username))
            }
            PersonAction::Block => self.ask_to_block(&user, window, cx),
            PersonAction::Unblock => self.toggle_block(user.id, cx),
            // Only the members panel offers these: it knows each person's role and
            // workspace.
            PersonAction::Report
            | PersonAction::SetRole(_)
            | PersonAction::Remove
            | PersonAction::Ban => {}
        }
        cx.notify();
    }

    /// Put `@username` at the caret of the composer you're writing in, and the caret
    /// there.
    fn mention(&mut self, user: &UserDto, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.composer(self.writing_in()) {
            Some(_) => self.writing_in(),
            None => crate::composer::ComposeTarget::Channel,
        };
        let Some(composer) = self.composer(target) else {
            return;
        };
        composer.input.update(cx, |input, cx| {
            let before = &input.text()[..input.selection().start];
            let text = mention_text(before, &user.username);
            input.insert(&text, cx);
        });
        self.focus_composer_of(target, window, cx);
    }

    /// The open menu, floating at the pointer that opened it.
    pub(crate) fn render_person_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.person_menu.as_ref()?;
        let blocked = self.client.is_blocked(open.user.id);
        let actions = everyday_actions(
            self.client.user_id(),
            &open.user,
            blocked,
            self.can_mention(),
        );
        let at = open.at;
        let built = person_menu(&open.user, &actions)
            .build(
                &self.person_menu_keys,
                |this: &mut Self| &mut this.person_menu_keys,
                |this, event, window, cx| this.person_menu_chose(event, window, cx),
                &self.theme,
                cx,
            )
            // A press on the menu stays in it: a click on an item would otherwise also
            // reach the message row under it, which takes the keys back for the list
            // (and Mention's caret with them).
            .occlude()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                // Give the keys back, unless the press put them elsewhere.
                let ours = this.person_menu_keys.has_focus(window);
                if let Some(open) = this.person_menu.take() {
                    if ours && let Some(focus) = open.restore {
                        window.focus(&focus, cx);
                    }
                    cx.notify();
                }
            }));
        Some(
            menu::floating(built, Anchor::TopLeft, point(px(0.0), px(0.0)), Some(at))
                .into_any_element(),
        )
    }
}
