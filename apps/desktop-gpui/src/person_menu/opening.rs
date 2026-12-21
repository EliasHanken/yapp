//! The shell's side of the person menu (#144): a right-click on a message's author (name
//! or picture, in the channel or a thread), a one-to-one conversation in the sidebar, a
//! face in a call, or a friend on the Friends page opens it at the pointer; the Menu key or ⇧F10 on the conversation's
//! sidebar row opens it under the row. It's the shared `ui::menu::ContextMenu`, as the
//! members panel's and a channel's are. It runs the everyday actions; Block asks first,
//! as the conversation's Block button does, and so does Remove friend
//! (`crate::friends::FriendAction`).

use gpui::{AnyElement, ClipboardItem, Context, MouseDownEvent, Pixels, Point, Window};
use yapp_domain::ChannelId;
use yapp_protocol::http::UserDto;

use super::{PersonAction, card_more_actions, everyday_actions, mention_text, person_menu};
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::ui::menu::MenuEvent;

/// Whose menu is open, and the conversation row it hangs from, if it does: a menu from a
/// message's author or a call's face floats over the whole window instead.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PersonMenuTarget {
    pub user: UserDto,
    pub row: Option<ChannelId>,
    /// Opened from their profile card's More: it offers what the card has no button for.
    pub from_card: bool,
}

impl Shell {
    /// A right-click on `user`: open their menu at the pointer. `row`: the one-to-one
    /// conversation's sidebar row it was on.
    pub(crate) fn open_person_menu(
        &mut self,
        user: UserDto,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.person_right_clicked(user, None, press, window, cx);
    }

    /// A right-click on `user`, on the conversation `row` if it was one.
    pub(crate) fn person_right_clicked(
        &mut self,
        user: UserDto,
        row: Option<ChannelId>,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = PersonMenuTarget {
            user,
            row,
            from_card: false,
        };
        self.person_menu.right_clicked(target, press, window, cx);
        cx.notify();
    }

    /// A right-click on `user` somewhere that isn't a sidebar row (a friend on the
    /// Friends page): their menu at `at`, over the window.
    pub(crate) fn open_person_menu_at(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = PersonMenuTarget {
            user,
            row: None,
            from_card: false,
        };
        self.person_menu.open_at(target, at, window, cx);
        cx.notify();
    }

    /// `user`'s profile card's More button: their menu at `at`, over the window.
    pub(crate) fn open_card_more(
        &mut self,
        user: UserDto,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = PersonMenuTarget {
            user,
            row: None,
            from_card: true,
        };
        self.person_menu.open_at(target, at, window, cx);
        cx.notify();
    }

    /// The Menu key or ⇧F10 on the one-to-one conversation `row` with `user`.
    pub(crate) fn person_keyed(
        &mut self,
        user: UserDto,
        row: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = PersonMenuTarget {
            user,
            row: Some(row),
            from_card: false,
        };
        self.person_menu.keyed(target, window, cx);
        cx.notify();
    }

    /// Whether Mention has somewhere to put the name: a channel or conversation is open
    /// and its composer is shown (not covered by the Friends or Requests page).
    fn can_mention(&self) -> bool {
        !self.fixture
            && !self.page_open()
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
        cx.notify();
        // Where the menu was, for the card View profile opens beside it.
        let at = self.person_menu.point();
        let target = self.person_menu.close(window, cx);
        let (MenuEvent::Chose(action), Some(PersonMenuTarget { user, .. })) = (event, target)
        else {
            return;
        };
        match action {
            PersonAction::ViewProfile => {
                let at = at.unwrap_or_default();
                self.open_profile_card(user, Opener::Author, at, window, cx)
            }
            PersonAction::Message => self.open_conversation_with(user.id, cx),
            PersonAction::Mention => self.mention(&user, window, cx),
            PersonAction::CopyUsername => {
                cx.write_to_clipboard(ClipboardItem::new_string(user.username))
            }
            PersonAction::Friend(friend) => self.friend_action(friend, user, window, cx),
            PersonAction::Block => self.ask_to_block(&user, window, cx),
            PersonAction::Unblock => self.toggle_block(user.id, cx),
            // Only the members panel offers these: it knows each person's role and
            // workspace.
            PersonAction::Report
            | PersonAction::SetRole(_)
            | PersonAction::TimeOut
            | PersonAction::Remove
            | PersonAction::Ban => {}
        }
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

    /// The open menu, if it hangs from `row` (a conversation's sidebar row, which must
    /// be `relative`), or with `None`, if it floats over the window.
    pub(crate) fn render_person_menu(
        &self,
        row: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.person_menu.target().filter(|t| t.row == row)?;
        let user = &target.user;
        let blocked = self.client.is_blocked(user.id);
        let (me, can_mention) = (self.client.user_id(), self.can_mention());
        let friend = self.friend_state_for(user);
        let actions = match target.from_card {
            true => card_more_actions(me, user, blocked, can_mention, friend),
            false => everyday_actions(me, user, blocked, can_mention, friend),
        };
        self.person_menu.render(
            person_menu(user, &actions),
            |this: &mut Self| &mut this.person_menu,
            |this, event, window, cx| this.person_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }
}
