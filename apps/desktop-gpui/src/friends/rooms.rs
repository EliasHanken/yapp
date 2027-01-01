//! The cards over the friends who are online: one for each voice room friends are in, with
//! who of them is there and Join. Joining goes as from the room's own row: it asks first
//! where that does. Others in the room are only counted.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use yapp_protocol::http::UserDto;

use super::page::{BETWEEN, FriendsEvent, FriendsPage};
use super::top::Fit;
use super::up_for::Together;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::section_label::section_label;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// The most faces on a card; the words say how many more there are.
const FACES: usize = 4;

impl FriendsPage {
    /// The rooms, or nothing while no friend is in one you can see.
    pub(super) fn render_rooms(&mut self, fit: Fit, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.rooms.is_empty() {
            return None;
        }
        let rooms = self.rooms.clone();
        let friends: usize = rooms.iter().map(|there| there.friends.len()).sum();
        let title = format!("Together now · {friends}");
        let cards: Vec<_> = (rooms.iter().enumerate())
            .map(|(ix, there)| self.render_room(ix, there, cx))
            .collect();
        let cards = div()
            .id("friends-rooms")
            .role(Role::List)
            .aria_label(SharedString::from(title.clone()))
            .grid()
            .grid_cols(if fit.two { 2 } else { 1 })
            .gap(px(BETWEEN))
            .children(cards);
        let heading = section_label(title, &self.theme);
        let section = div().flex().flex_col().gap(Theme::space(2));
        Some(section.child(heading).child(cards).into_any_element())
    }

    fn render_room(&mut self, ix: usize, there: &Together, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let faces = there.friends.iter().take(FACES).enumerate();
        let faces: Vec<_> = faces
            .map(|(at, friend)| self.render_face(at, friend, cx))
            .collect();
        let label = format!("{}, {}: {}", there.name, there.workspace, there.says());
        let title = div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(icon(Icon::Voice, 14.0, c.success).flex_none())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(there.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(c.muted)
                    .child(there.workspace.clone()),
            );
        let people = div()
            .min_h(px(32.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_none().flex().children(faces))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(there.words()),
            )
            .children(self.render_join(ix, there, cx));
        div()
            .id(SharedString::from(format!("friends-room-{}", there.room)))
            .debug_selector(move || format!("friends-room-{ix}"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .min_w_0()
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(title)
            .child(people)
            .into_any_element()
    }

    /// A friend's picture, the ones after the first over the one before; their menu is a
    /// right-click away.
    fn render_face(&self, at: usize, friend: &UserDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let user = friend.clone();
        let over = if at == 0 { 0.0 } else { -6.0 };
        div()
            .id(SharedString::from(format!("friends-face-{}", friend.id)))
            .flex_none()
            .ml(px(over))
            .p(px(1.0))
            .rounded(px(t.radius.md))
            .bg(t.colors.panel)
            .tip(Tooltip::builder(shown_name(friend).to_owned(), t))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, press: &MouseDownEvent, _, cx| {
                    cx.emit(FriendsEvent::PersonMenu(user.clone(), press.position))
                }),
            )
            .child(self.picture(friend))
            .into_any_element()
    }

    /// Join `there`, or nothing while you're there yourself or may not.
    fn render_join(
        &mut self,
        ix: usize,
        there: &Together,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (room, word) = (there.room, there.join?);
        let steady = self.joins.entry(room).or_default().clone();
        // By the room: a press begun on one room's button, or keys that are on it, never do
        // anything for another's.
        let id = SharedString::from(format!("friends-join-{room}"));
        let label = format!("{word}: {}, {}", there.name, there.workspace);
        let button = button::secondary_button(id, word, &self.theme)
            .flex_none()
            .aria_label(SharedString::from(label))
            .debug_selector(move || format!("friends-join-{ix}"));
        // Another room's coming puts it where another button was.
        let button = steady
            .watch(button)
            .on_click(cx.listener(move |_, click, _, cx| {
                if steady.meant(click) {
                    cx.emit(FriendsEvent::Join(room));
                }
            }));
        Some(button.into_any_element())
    }
}
