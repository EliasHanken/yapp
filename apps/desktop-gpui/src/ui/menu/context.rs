//! A menu for one thing (a person, a channel), opened three ways with the same rows
//! (docs/design/right-click.md): a right-click opens it at the pointer, the thing's ⋯
//! button under the button, and the keyboard (the Menu key or ⇧F10 on the focused row,
//! [`ShowMenu`]) under the row (or under its ⋯ button, where the menu is drawn there).
//! A press outside or Escape closes it, and the keys go back where they were: to the
//! row it was opened from by keyboard.
//!
//! The owner keeps one [`ContextMenu`] per kind of thing, calls `right_clicked`,
//! `button_clicked` or `keyed` from the thing's row, builds the [`Menu`] from its own
//! model with each draw, and puts [`ContextMenu::render`] in the row (which must be
//! `relative`), so a menu from the keys or the button opens beside it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, FocusHandle, InteractiveElement as _,
    IntoElement as _, MouseDownEvent, ParentElement as _, Pixels, Point, Styled as _, Window,
    actions, canvas, deferred, div, point, px,
};

use super::around::{Around, Drawn, Where};
use super::{Menu, MenuEvent, MenuState, floating};
use crate::popover::{PopoverToggle, pressed_at};
use crate::theme::Theme;

actions!(
    yapp_menu,
    [
        /// The Menu key or ⇧F10: open the focused row's menu.
        ShowMenu
    ]
);

/// How the menu was opened, which says where it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Opener {
    /// A right-click, at this point in the window.
    Pointer(Point<Pixels>),
    /// The thing's ⋯ button.
    Button,
    /// The keyboard, on the focused row.
    Keys,
    /// The pointer resting on it. The menu doesn't have the keys, until it's pressed.
    Rest,
}

/// Which edge a menu from the button or the keys lines up with, of what it's drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    /// These two, over it instead of under it: for what lies at the window's bottom.
    LeftAbove,
    RightAbove,
    /// None: clear of it, over its middle.
    OverMiddle,
    /// The same, from its left edge, for something narrower than the menu, at the window's;
    /// beside it where the window is too low.
    OverLeft,
    /// None: at the right of it, level with its bottom.
    Beside,
}

/// The open menu: what it's for, how it was opened, and what had the keys before.
struct Open<T> {
    target: T,
    from: Opener,
    restore: Option<FocusHandle>,
}

/// A context menu's state, kept by its owner: what it's open for, its highlight and keys.
pub struct ContextMenu<T> {
    open: Option<Open<T>>,
    /// So a press on the ⋯ button that closed the menu doesn't open it again.
    toggle: PopoverToggle,
    keys: MenuState,
    /// Where a menu from the button or the keys was last drawn (under its row's right
    /// end), for what an action opens beside it.
    drawn_at: Rc<Cell<Option<Point<Pixels>>>>,
    /// Drawn since [`Self::to_be_drawn`].
    drawn: Rc<Cell<bool>>,
    /// Where it was drawn last, for one that's clear of what it belongs to.
    around: Rc<Cell<Drawn>>,
}

impl<T: PartialEq + 'static> ContextMenu<T> {
    pub fn new(cx: &mut App) -> Self {
        ContextMenu {
            open: None,
            toggle: PopoverToggle::default(),
            keys: MenuState::new(cx),
            drawn_at: Rc::default(),
            drawn: Rc::default(),
            around: Rc::default(),
        }
    }

    /// What the menu is open for, if it's open.
    pub fn target(&self) -> Option<&T> {
        self.shown().map(|open| &open.target)
    }

    /// How the open menu was opened.
    pub fn opener(&self) -> Option<Opener> {
        self.shown().map(|open| open.from)
    }

    /// Where the open menu is, in the window: the pointer that opened it, or under its
    /// row once drawn there. A card an action opens goes beside it.
    pub fn point(&self) -> Option<Point<Pixels>> {
        match self.opener()? {
            Opener::Pointer(at) => Some(at),
            Opener::Button | Opener::Keys | Opener::Rest => self.drawn_at.get(),
        }
    }

    fn shown(&self) -> Option<&Open<T>> {
        self.open.as_ref().filter(|_| self.toggle.is_open())
    }

    /// A right-click on `target`'s row: open its menu at the pointer.
    pub fn right_clicked(
        &mut self,
        target: T,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.open_at(target, press.position, window, cx);
        // Or a row the keyboard can reach would take the keys from the menu.
        window.prevent_default();
    }

    /// Open `target`'s menu at `at` in the window, as a right-click there would. For a button
    /// it's [`Self::button_clicked_at`].
    pub fn open_at(&mut self, target: T, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let restore = self.keys_to_give_back(window, cx);
        self.toggle.close();
        self.toggle.clicked(None);
        self.open_for(target, Opener::Pointer(at), restore, window, cx);
    }

    /// Something was clicked that opens `target`'s menu at a point, `at`, and not under
    /// itself (a profile card's More, a row): open it there, or close it if it's open.
    /// `pressed_at`: where the mouse went down (`None` from the keyboard).
    pub fn button_clicked_at(
        &mut self,
        target: T,
        at: Point<Pixels>,
        pressed_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let same = self.open.as_ref().is_some_and(|open| open.target == target);
        self.toggled(target, Opener::Pointer(at), same, pressed_at, window, cx);
    }

    /// `target`'s ⋯ button was pressed: open its menu under the button, or close it if
    /// it's open there already.
    pub fn button_clicked(
        &mut self,
        target: T,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The keys open it in the same place; at the pointer it's somewhere else.
        let here = |open: &Open<T>| !matches!(open.from, Opener::Pointer(_));
        let same = (self.open.as_ref()).is_some_and(|open| open.target == target && here(open));
        let pressed = pressed_at(click);
        self.toggled(target, Opener::Button, same, pressed, window, cx);
    }

    /// What opens `target`'s menu was clicked. `same`: the last menu opened is that one, even
    /// if this press just closed it (a press outside keeps what it was for).
    fn toggled(
        &mut self,
        target: T,
        from: Opener,
        same: bool,
        pressed_at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let restore = self.keys_to_give_back(window, cx);
        if !same {
            // The press that closed another row's menu shouldn't keep this one shut.
            self.toggle.close();
        }
        self.toggle.clicked(pressed_at);
        if self.toggle.is_open() {
            self.open_for(target, from, restore, window, cx);
        } else {
            self.close(window, cx);
        }
    }

    /// The Menu key or ⇧F10 on `target`'s focused row: open its menu under the row.
    pub fn keyed(&mut self, target: T, window: &mut Window, cx: &mut App) {
        let restore = self.keys_to_give_back(window, cx);
        self.toggle.close();
        self.toggle.clicked(None);
        self.open_for(target, Opener::Keys, restore, window, cx);
    }

    /// The pointer came to rest on what `target`'s menu belongs to: open it, the keys staying
    /// where they are. It has to be drawn clear of that ([`Edge::OverMiddle`]).
    pub fn rested(&mut self, target: T) {
        self.toggle.close();
        self.toggle.clicked(None);
        self.drawn.set(true);
        self.around.take();
        self.open = Some(Open {
            target,
            from: Opener::Rest,
            restore: None,
        });
        self.keys.opened_without_keys();
    }

    /// Whether it's open only because the pointer rests there.
    pub fn is_rested(&self) -> bool {
        self.opener() == Some(Opener::Rest)
    }

    /// One the pointer opened stays until it's closed, and has the keys.
    fn pin(&mut self, window: &mut Window, cx: &mut App) {
        if !self.is_rested() {
            return;
        }
        let restore = window.focused(cx);
        if let Some(open) = &mut self.open {
            (open.from, open.restore) = (Opener::Button, restore);
        }
        self.keys.take_keys(window, cx);
    }

    /// Whether `at` is on a menu drawn clear of what it belongs to, or right next to it.
    pub fn holds(&self, at: Point<Pixels>) -> bool {
        self.around.get().holds(at)
    }

    /// Whether the pointer, which was at `last` and is at `now`, is on its way to that menu:
    /// what it crosses isn't meant. `from` is where it was last on what the menu belongs to.
    pub fn is_headed_for(
        &self,
        from: Point<Pixels>,
        last: Point<Pixels>,
        now: Point<Pixels>,
    ) -> bool {
        self.around.get().is_headed_for(from, last, now)
    }

    /// Where the keys go when the next menu closes: where they were before the one
    /// showing opened, if it has them, or where they are now.
    fn keys_to_give_back(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        match self.shown() {
            Some(open) if self.keys.has_focus(window) => open.restore.clone(),
            _ => window.focused(cx),
        }
    }

    fn open_for(
        &mut self,
        target: T,
        from: Opener,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.drawn.set(true);
        self.open = Some(Open {
            target,
            from,
            restore,
        });
        self.keys.opened(window, cx);
    }

    /// Close it where there's no window to hand the keys back in (another channel
    /// opened, or what it was for has gone); [`Self::settle`] gives them back at the
    /// next draw.
    pub fn dismiss(&mut self) {
        self.toggle.close();
    }

    /// Call with each draw: a closed menu whose rows still have the keys (dismissed, or
    /// no longer drawn) gives them back where they were.
    pub fn settle(&mut self, window: &mut Window, cx: &mut App) {
        if self.toggle.is_open() || !self.keys.has_focus(window) {
            return;
        }
        match self.open.as_ref().and_then(|open| open.restore.clone()) {
            Some(focus) => window.focus(&focus, cx),
            None => window.blur(cx),
        }
    }

    /// Call as what the menu's row is in is about to be drawn, and only then
    /// ([`Self::close_unseen`] after it).
    pub fn to_be_drawn(&self) {
        self.drawn.set(false);
    }

    /// Call after that draw: an open menu that wasn't in it (its row scrolled out of
    /// sight) closes, or it would keep the keys unseen. Whether it did.
    pub fn close_unseen(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let unseen = self.toggle.is_open() && !self.drawn.get();
        if unseen {
            self.dismiss();
            self.settle(window, cx);
        }
        unseen
    }

    /// Close it, giving the keys back where they were if it was showing; what it was
    /// open for.
    pub fn close(&mut self, window: &mut Window, cx: &mut App) -> Option<T> {
        let showing = self.toggle.is_open();
        self.toggle.close();
        let open = self.open.take()?;
        if showing && let Some(focus) = &open.restore {
            window.focus(focus, cx);
        }
        Some(open.target)
    }

    /// The mouse went down at `at`, outside the menu: it closes.
    fn pressed_outside<V: 'static>(
        &mut self,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.toggle.pressed_outside(at);
        if self.toggle.is_open() {
            return;
        }
        // Give the keys back, unless the press put them somewhere else. What it was for
        // stays, hidden, so a press on its own ⋯ button keeps it shut.
        if let Some(open) = &self.open
            && self.keys.has_focus(window)
            && let Some(focus) = open.restore.clone()
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The open menu `menu` floating beside its row, if it's open; `slot` finds this
    /// state in the owner `V`, and `on` hears what's chosen (call [`Self::close`] there
    /// before acting, so a question the action asks gives the keys back to the row).
    pub fn render<V: 'static, A: Clone + PartialEq + 'static>(
        &self,
        menu: Menu<A>,
        slot: fn(&mut V) -> &mut ContextMenu<T>,
        on: impl Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>) + 'static,
        t: &Theme,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        self.render_along(Edge::Right, menu, slot, on, t, cx)
    }

    /// [`Self::render`], lined up with `edge` of what it's drawn in: the left one of
    /// something narrower than the menu (a name, a face).
    pub fn render_along<V: 'static, A: Clone + PartialEq + 'static>(
        &self,
        edge: Edge,
        menu: Menu<A>,
        slot: fn(&mut V) -> &mut ContextMenu<T>,
        on: impl Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>) + 'static,
        t: &Theme,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        let from = self.opener()?;
        let on = move |this: &mut V, event, window: &mut Window, cx: &mut Context<V>| match event {
            MenuEvent::PressedOutside(at) => slot(this).pressed_outside(at, window, cx),
            event => on(this, event, window, cx),
        };
        let mut built = menu.build(&self.keys, move |v: &mut V| &mut slot(v).keys, on, t, cx);
        built = built.opened(self.toggle.opening());
        if from == Opener::Rest {
            // Before the press does anything, so the keys go back where they are now.
            let pins = cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                slot(this).pin(window, cx);
                cx.notify();
            });
            built.what = built.what.capture_any_mouse_down(pins);
        }
        let clear_of_it = match edge {
            _ if matches!(from, Opener::Pointer(_)) => None,
            Edge::OverMiddle => Some(Where::Middle),
            Edge::OverLeft => Some(Where::Left),
            Edge::Beside => Some(Where::Beside),
            Edge::Left | Edge::Right | Edge::LeftAbove | Edge::RightAbove => None,
        };
        if let Some(to) = clear_of_it {
            self.drawn.set(true);
            let around = Around::new(built, to, self.around.clone());
            return Some(deferred(around).with_priority(1).into_any_element());
        }
        // At the pointer, down and right of it; from the button or the keys, under what
        // it's drawn in, its edges lined up.
        let under = match edge {
            Edge::Left | Edge::OverLeft | Edge::Beside => Anchor::TopLeft,
            Edge::Right | Edge::OverMiddle => Anchor::TopRight,
            Edge::LeftAbove => Anchor::BottomLeft,
            Edge::RightAbove => Anchor::BottomRight,
        };
        let (anchor, offset, at) = match from {
            Opener::Pointer(at) => (Anchor::TopLeft, point(px(0.0), px(0.0)), Some(at)),
            Opener::Button | Opener::Keys | Opener::Rest => {
                let apart = match edge {
                    Edge::RightAbove => -4.0,
                    // Clear of the box around you, too.
                    Edge::LeftAbove => -10.0,
                    _ => 4.0,
                };
                (under, point(px(0.0), px(apart)), None)
            }
        };
        let (drawn_at, drawn) = (self.drawn_at.clone(), self.drawn.clone());
        Some(
            match edge {
                Edge::Left | Edge::OverLeft | Edge::Beside => div().left_0().top_full(),
                Edge::Right | Edge::OverMiddle => div().right_0().top_full(),
                Edge::LeftAbove => div().left_0().bottom_full(),
                Edge::RightAbove => div().right_0().bottom_full(),
            }
            .absolute()
            .child(canvas(
                move |bounds, _, _| {
                    drawn_at.set(Some(bounds.origin));
                    drawn.set(true);
                },
                |_, _, _, _| {},
            ))
            .child(floating(built, anchor, offset, at))
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, IntoElement, Modifiers, MouseButton, Render, StatefulInteractiveElement as _,
        TestAppContext, VisualTestContext, Window, div,
    };

    use super::*;
    use crate::a11y_tree;
    use crate::ui::menu::MenuItem;

    /// Two rows, each with a menu of two items; what was chosen, and for which row.
    struct Rows {
        menu: ContextMenu<usize>,
        chosen: Vec<(usize, &'static str)>,
        start: FocusHandle,
        rows: [FocusHandle; 2],
    }

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let row = |i: usize, cx: &mut Context<Self>| {
                let built = Menu::new("row-menu", format!("Row {i}"))
                    .item(MenuItem::new("open", "Open"))
                    .separator()
                    .item(MenuItem::new("delete", "Delete").danger());
                let shown = (self.menu.target() == Some(&i))
                    .then(|| {
                        self.menu.render(
                            built,
                            |this: &mut Self| &mut this.menu,
                            move |this, event, window, cx| {
                                let row = this.menu.close(window, cx);
                                if let (MenuEvent::Chose(action), Some(row)) = (event, row) {
                                    this.chosen.push((row, action));
                                }
                            },
                            &t,
                            cx,
                        )
                    })
                    .flatten();
                div()
                    .id(("row", i))
                    .debug_selector(move || format!("row-{i}"))
                    .track_focus(&self.rows[i])
                    .relative()
                    .h(px(30.0))
                    .w(px(200.0))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            this.menu.right_clicked(i, press, window, cx);
                            cx.notify();
                        }),
                    )
                    .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                        this.menu.keyed(i, window, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id(("more", i))
                            .debug_selector(move || format!("more-{i}"))
                            .absolute()
                            .left_0()
                            .top_0()
                            .size(px(20.0))
                            .on_click(cx.listener(move |this, click, window, cx| {
                                this.menu.button_clicked(i, click, window, cx);
                                cx.notify();
                            })),
                    )
                    .children(shown)
            };
            div()
                .track_focus(&self.start)
                .size_full()
                .child(row(0, cx))
                .child(row(1, cx))
                .child(div().h(px(200.0)).debug_selector(|| "elsewhere".into()))
        }
    }

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<Rows>, &mut VisualTestContext) {
        cx.update(crate::keys::bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| Rows {
            menu: ContextMenu::new(cx),
            chosen: Vec::new(),
            start: cx.focus_handle(),
            rows: [cx.focus_handle(), cx.focus_handle()],
        });
        cx.update(|window, cx| {
            let start = view.read(cx).start.clone();
            window.focus(&start, cx);
        });
        cx.run_until_parked();
        (view, cx)
    }

    /// Put the keys on row `i`, as Tab would.
    fn focus_row(view: &gpui::Entity<Rows>, i: usize, cx: &mut VisualTestContext) -> FocusHandle {
        cx.update(|window, cx| {
            let row = view.read(cx).rows[i].clone();
            window.focus(&row, cx);
            row
        })
    }

    fn menu_name(cx: &mut VisualTestContext) -> Option<String> {
        let tree = a11y_tree::tree(cx);
        let menus = tree.with_role("Menu");
        menus.first().and_then(|m| m.label.clone())
    }

    fn right_click(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).expect("drawn").center();
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_right_click_opens_the_rows_menu_and_a_press_outside_closes_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        right_click(cx, "row-1");
        assert_eq!(menu_name(cx).as_deref(), Some("Row 1"));
        let items: Vec<_> = a11y_tree::tree(cx)
            .with_role("MenuItem")
            .iter()
            .filter_map(|i| i.label.clone())
            .collect();
        assert_eq!(items, ["Open", "Delete"]);

        let elsewhere = cx.debug_bounds("elsewhere").expect("drawn").center();
        cx.simulate_click(elsewhere, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(menu_name(cx), None, "closed");
        assert!(view.read_with(cx, |v, _| v.chosen.is_empty()));
    }

    #[gpui::test]
    fn a_right_clicked_rows_menu_has_the_keys_until_it_closes(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let before = cx.update(|window, cx| window.focused(cx));
        right_click(cx, "row-0");
        cx.simulate_keystrokes("end enter");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.chosen.clone()), [(0, "delete")]);
        right_click(cx, "row-0");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(menu_name(cx), None);
        let back = cx.update(|window, cx| window.focused(cx));
        assert_eq!(back, before, "back where they were, not on the row");
    }

    #[gpui::test]
    fn the_keys_open_the_focused_rows_menu_and_escape_gives_them_back(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let row = focus_row(&view, 1, cx);
        cx.simulate_keystrokes("shift-f10");
        assert_eq!(menu_name(cx).as_deref(), Some("Row 1"));
        cx.simulate_keystrokes("escape");
        assert_eq!(menu_name(cx), None);
        let back = cx.update(|window, cx| window.focused(cx));
        assert_eq!(back, Some(row.clone()), "the row has the keys again");

        cx.simulate_keystrokes("shift-f10 end enter");
        assert_eq!(view.read_with(cx, |v, _| v.chosen.clone()), [(1, "delete")]);
        let back = cx.update(|window, cx| window.focused(cx));
        assert_eq!(back, Some(row), "and after a choice");
    }

    #[gpui::test]
    fn the_menu_key_opens_it_too_and_a_right_click_elsewhere_moves_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        focus_row(&view, 1, cx);
        cx.simulate_keystrokes("menu");
        assert_eq!(menu_name(cx).as_deref(), Some("Row 1"));
        // Row 0 is above the menu, which hangs under row 1.
        right_click(cx, "row-0");
        assert_eq!(
            menu_name(cx).as_deref(),
            Some("Row 0"),
            "one menu at a time"
        );
    }

    #[gpui::test]
    fn the_menu_says_where_it_is_and_forgets_itself_quietly(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let at = cx.debug_bounds("row-0").expect("drawn").center();
        right_click(cx, "row-0");
        assert_eq!(
            view.read_with(cx, |v, _| v.menu.point()),
            Some(at),
            "at the pointer"
        );

        let row = focus_row(&view, 1, cx);
        cx.simulate_keystrokes("shift-f10");
        let under = cx.debug_bounds("row-1").expect("drawn").bottom_right();
        assert_eq!(
            view.read_with(cx, |v, _| v.menu.point()),
            Some(under),
            "under the row's right end"
        );

        view.update(cx, |v, _| v.menu.dismiss());
        assert_eq!(view.read_with(cx, |v, _| v.menu.target().copied()), None);
        cx.update(|window, cx| view.update(cx, |v, cx| v.menu.settle(window, cx)));
        let focused = cx.update(|window, cx| window.focused(cx));
        assert_eq!(
            focused,
            Some(row),
            "settling gives the keys back to the row"
        );
    }

    #[gpui::test]
    fn however_it_was_opened_a_press_on_what_opens_it_closes_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let button = cx.debug_bounds("more-1").expect("drawn").center();
        focus_row(&view, 1, cx);
        cx.simulate_keystrokes("shift-f10");
        assert_eq!(menu_name(cx).as_deref(), Some("Row 1"));
        cx.simulate_click(button, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(menu_name(cx), None, "opened by the keys");

        // One that opens it somewhere else than under itself.
        let away = point(px(300.0), px(200.0));
        let press = |cx: &mut VisualTestContext, outside: bool| {
            cx.update(|window, cx| {
                view.update(cx, |v, cx| {
                    if outside {
                        v.menu.pressed_outside(Some(button), window, cx);
                    }
                    let pressed = Some(button);
                    v.menu.button_clicked_at(1, away, pressed, window, cx);
                    cx.notify();
                })
            });
            cx.run_until_parked();
            menu_name(cx)
        };
        assert_eq!(press(cx, false).as_deref(), Some("Row 1"));
        assert_eq!(press(cx, true), None, "the press that closed it");
        assert_eq!(press(cx, false).as_deref(), Some("Row 1"), "the next");
        right_click(cx, "row-0");
        assert_eq!(press(cx, true).as_deref(), Some("Row 1"), "another's");
    }

    #[gpui::test]
    fn a_click_on_the_open_menus_own_button_closes_it_and_it_stays_shut(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let button = cx.debug_bounds("more-0").expect("drawn").center();
        cx.simulate_click(button, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            menu_name(cx).as_deref(),
            Some("Row 0"),
            "the button opens it"
        );

        // One press: outside the menu first (it closes), then the button's click.
        cx.simulate_click(button, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(menu_name(cx), None, "the same button closes it");

        cx.simulate_click(button, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            menu_name(cx).as_deref(),
            Some("Row 0"),
            "and opens it again"
        );

        let other = cx.debug_bounds("more-1").expect("drawn").center();
        let elsewhere = cx.debug_bounds("elsewhere").expect("drawn").center();
        cx.simulate_click(elsewhere, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_click(other, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            menu_name(cx).as_deref(),
            Some("Row 1"),
            "another row's button opens"
        );
    }
}
