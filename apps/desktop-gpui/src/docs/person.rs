//! Whoever has a picture or a name in Docs: a click shows their card, and the right button or
//! the Menu key the menu they have everywhere in the app (docs/design/right-click.md). Docs only
//! says who and where; the shell opens it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Div, InteractiveElement as _, MouseButton, ParentElement as _, Pixels,
    Point, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas,
};
use yapp_protocol::http::UserDto;

use crate::popover::pressed_at;
use crate::shell::Shell;
use crate::ui::menu::ShowMenu;

/// Somebody was pressed.
#[derive(Clone, Debug)]
pub(crate) struct Someone {
    pub user: UserDto,
    pub wants: Wants,
}

/// What's to open, and where.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Wants {
    /// Their card, under there. Where the mouse went down for it: that may just have closed it.
    Card(Point<Pixels>, Option<Point<Pixels>>),
    Menu(Point<Pixels>),
    /// The same over a name in the text, which has a menu of its own: it's in there.
    MenuInText(Point<Pixels>),
}

/// `shown` is `user`'s name in something that's pressed as a whole: only their menu is on it, and a
/// click goes on to what it's in.
pub(super) fn has_menu_of(
    shown: Stateful<Div>,
    user: &UserDto,
    asks: impl Fn(Someone, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let user = user.clone();
    shown.on_mouse_down(MouseButton::Right, move |press, window, cx| {
        cx.stop_propagation();
        let (user, wants) = (user.clone(), Wants::Menu(press.position));
        asks(Someone { user, wants }, window, cx);
    })
}

/// `shown` is `user`'s picture or name: pressing it asks for what they have. Where the keys
/// should get to it, it's `reachable` too.
pub(super) fn is_someone(
    shown: Stateful<Div>,
    user: &UserDto,
    asks: impl Fn(Someone, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let at: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let drawn = at.clone();
    let place = canvas(move |now, _, _| drawn.set(now), |_, _, _, _| {});
    let user = user.clone();
    let asks = Rc::new(move |wants, window: &mut Window, cx: &mut App| {
        let user = user.clone();
        asks(Someone { user, wants }, window, cx);
    });
    let (by_mouse, by_key, under) = (asks.clone(), asks.clone(), at.clone());
    shown
        .relative()
        .cursor_pointer()
        .on_click(move |click, window, cx| {
            cx.stop_propagation();
            let card = Wants::Card(at.get().bottom_left(), pressed_at(click));
            asks(card, window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |press, window, cx| {
            cx.stop_propagation();
            by_mouse(Wants::Menu(press.position), window, cx);
        })
        .on_action(move |_: &ShowMenu, window, cx| {
            by_key(Wants::Menu(under.get().bottom_left()), window, cx);
        })
        .child(place.absolute().inset_0())
}

impl Shell {
    pub(super) fn show_someone(
        &mut self,
        someone: &Someone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let user = someone.user.clone();
        match someone.wants {
            Wants::Card(under, pressed) => self.toggle_card_under(user, under, pressed, window, cx),
            Wants::Menu(at) => self.open_person_menu_at(user, at, window, cx),
            Wants::MenuInText(at) => self.open_person_menu_over_text(user, at, window, cx),
        }
    }
}
