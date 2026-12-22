//! The person menu by keyboard where a name or a face isn't a row of its own (#144): the
//! Menu key or ⇧F10 on a message author's name, A on the message the keyboard is on
//! (also where the name isn't repeated), and the Menu key, ⇧F10 or Enter on a face in a
//! call. The menu opens under what it was opened from.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_protocol::http::UserDto;

use super::{MenuPlace, PersonMenuTarget};
use crate::composer::ComposeTarget;
use crate::popover::pressed_at;
use crate::shell::Shell;
use crate::ui::focus::reachable;
use crate::ui::menu::ShowMenu;

impl Shell {
    /// The menu of `user`, who wrote a message in the open channel: with what you may do
    /// about them in its workspace, once their role is known.
    pub(super) fn author_target(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        cx: &mut Context<Self>,
    ) -> PersonMenuTarget {
        if let Some(channel) = self.channel {
            // Here already, unless fetching them failed.
            self.load_member_roles(channel, cx);
        }
        PersonMenuTarget {
            workspace: self.channel.and_then(|c| self.workspace_of(c)),
            ..PersonMenuTarget::new(user, place)
        }
    }

    /// The keys asked for the menu of `user`, a message's author.
    fn author_keyed(
        &mut self,
        user: UserDto,
        place: MenuPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.author_target(user, place, cx);
        self.person_menu.keyed(target, window, cx);
        cx.notify();
    }

    /// `name`, the focusable name of a message's author, with their menu at `place`.
    pub(crate) fn author_with_menu(
        &self,
        name: impl IntoElement,
        author: &UserDto,
        place: MenuPlace,
        cx: &mut Context<Self>,
    ) -> Div {
        let author = author.clone();
        div()
            .relative()
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.author_keyed(author.clone(), place, window, cx)
            }))
            .child(name)
            .children(self.render_person_menu(place, cx))
    }

    /// A: the menu of whoever wrote the message the keyboard is on.
    pub(crate) fn open_cursor_author(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.key_target_row(pane, window);
        // A deleted message and a call's record don't show who wrote them.
        let Some(row) = row.filter(|row| !row.deleted && row.call.is_none()) else {
            return cx.propagate();
        };
        let place = MenuPlace::Author(pane, row.local_id);
        self.author_keyed(row.author, place, window, cx);
    }

    /// `face`, someone in a call, reached with Tab: the Menu key, ⇧F10 or Enter opens
    /// their menu.
    pub(crate) fn face_with_menu(
        &self,
        face: Stateful<Div>,
        person: &UserDto,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let person = person.clone();
        self.face_with_menu_key(reachable(face), &person, cx)
            .on_click(cx.listener(move |this, click, window, cx| {
                // A click does nothing, as before: the pointer has the right-click.
                if pressed_at(click).is_none() {
                    let place = MenuPlace::Stage(person.id);
                    this.person_keyed(person.clone(), place, window, cx)
                }
            }))
    }

    /// `face`, a focusable tile in a call whose Enter does something else: the Menu key
    /// or ⇧F10 opens their menu.
    pub(crate) fn face_with_menu_key(
        &self,
        face: Stateful<Div>,
        person: &UserDto,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let place = MenuPlace::Stage(person.id);
        let person = person.clone();
        face.relative()
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(person.clone(), place, window, cx)
            }))
            .children(self.render_person_menu(place, cx))
    }
}
