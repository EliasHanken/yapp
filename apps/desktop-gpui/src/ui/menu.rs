//! A menu: a short list of actions that floats over the page, opened by a button (the
//! status menu) or, as a context menu, at the pointer (right-click menus, #144). Items
//! have an icon, words, an optional second line, a tick or a shortcut hint; separators
//! group them; danger items are red. ↑ ↓ (or Tab, Shift-Tab) move, Home and End jump,
//! Enter chooses, Esc closes. A [`MenuSlider`] is set in place, with ← → while it's
//! highlighted.
//!
//! Some items open a page of choices in the menu's place ([`MenuItem::submenu`]); → does
//! too. That page starts with the way back ([`Menu::back`]), which ←, Esc, the back key and
//! a mouse's back button take as well, and then the keys are on the item it was opened from.
//!
//! The owner keeps a [`MenuState`] (the highlight and focus) and builds the menu with
//! each draw, so its items always show the current state. Focus the state when the menu
//! opens. A press outside is the owner's to handle (`.on_mouse_down_out`), since only it
//! knows what the press closed. A menu for a thing, opened by right-click, its ⋯ button
//! or the keyboard, keeps a [`ContextMenu`] instead, which does all of that.

mod context;
mod lit;
mod model;
mod slider;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Context, Div, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, NavigationDirection, ParentElement as _, Pixels,
    Point, RenderOnce, Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Toggled, Window, actions, anchored, deferred, div, prelude::FluentBuilder as _,
    px,
};

pub use context::{ContextMenu, ShowMenu};
pub use model::MenuModel;
pub use slider::{MenuSlider, Scale};

use crate::back_key::GoBack;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::shortcut;
use lit::{Lit, Rows};
use slider::Move;

actions!(
    yapp_menu,
    [Up, Down, Less, More, First, Last, Choose, Dismiss]
);

const KEY_CONTEXT: &str = "Menu";

/// How many entries the way back takes, at the top of a page: its row, and the line.
const BACK_ENTRIES: usize = 2;

/// The narrowest a menu gets.
const MIN_WIDTH: f32 = 200.0;

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        // Tab moves through the items too, so focus can't wander off an open menu.
        KeyBinding::new("tab", Down, context),
        KeyBinding::new("shift-tab", Up, context),
        KeyBinding::new("left", Less, context),
        KeyBinding::new("right", More, context),
        KeyBinding::new("home", First, context),
        KeyBinding::new("end", Last, context),
        KeyBinding::new("enter", Choose, context),
        KeyBinding::new("space", Choose, context),
        KeyBinding::new("escape", Dismiss, context),
    ]);
    context::bind_keys(cx);
}

/// What an open menu keeps between draws: the highlight, and focus for its keys.
pub struct MenuState {
    lit: Option<Lit>,
    focus: FocusHandle,
    /// Where it's scrolled to, in a window too low for all of it.
    scroll: ScrollHandle,
    /// Scroll to what's lit, once it's drawn.
    show_lit: Cell<bool>,
    /// The items that led to the page it shows, from its first page on.
    trail: Vec<Lit>,
}

impl MenuState {
    pub fn new(cx: &mut App) -> Self {
        MenuState {
            lit: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            show_lit: Cell::default(),
            trail: Vec::new(),
        }
    }

    /// Which of `rows` is lit.
    fn lit_among<A: PartialEq + 'static>(&self, rows: &Rows<A>) -> Option<usize> {
        self.lit.as_ref()?.among(rows)
    }

    /// The keys move: `to` changes the highlight among `rows`, and it's one you can see.
    fn move_to<A: Clone + PartialEq + 'static>(
        &mut self,
        rows: &Rows<A>,
        to: impl FnOnce(&mut MenuModel),
    ) {
        lit::change(&mut self.lit, rows, to);
        self.show_lit.set(true);
    }

    /// The menu opened: its keys work from now on, starting with nothing highlighted
    /// (and nothing drawn lit: the first Down lights the first entry).
    pub fn opened(&mut self, window: &mut Window, cx: &mut App) {
        self.trail.clear();
        self.turned_page(window, cx);
    }

    /// The open menu shows another page: its keys start again from the top.
    pub fn turned_page(&mut self, window: &mut Window, cx: &mut App) {
        self.lit = None;
        self.scroll.set_offset(Point::default());
        window.focus(&self.focus, cx);
    }

    /// Whether the page it shows was opened from another, rather than by itself.
    pub fn is_inside(&self) -> bool {
        !self.trail.is_empty()
    }

    /// Back on the page before: the keys are on the item that led from it. The menu does
    /// this for its way back; an owner that goes back by itself calls it after
    /// [`Self::turned_page`].
    pub fn returned(&mut self) {
        self.lit = self.trail.pop();
        self.show_lit.set(true);
    }

    /// Whether the menu's keys have focus.
    pub fn has_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }
}

/// What the menu tells its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEvent<A> {
    /// An item was chosen: its action. Or a slider was moved: the owner keeps the menu
    /// open for those.
    Chose(A),
    /// Back from a page inside the menu ([`Menu::back`]) to the one before.
    Back,
    /// Escape on its first page: close without choosing.
    Dismissed,
}

/// One action in a menu; `action` is what the owner hears when it's chosen.
pub struct MenuItem<A> {
    action: A,
    label: SharedString,
    detail: Option<SharedString>,
    glyph: Option<Icon>,
    lead: Option<AnyElement>,
    keys: Option<&'static str>,
    hint: Option<SharedString>,
    checked: Option<bool>,
    danger: bool,
    enabled: bool,
    submenu: bool,
}

impl<A> MenuItem<A> {
    pub fn new(action: A, label: impl Into<SharedString>) -> Self {
        MenuItem {
            action,
            label: label.into(),
            detail: None,
            glyph: None,
            lead: None,
            keys: None,
            hint: None,
            checked: None,
            danger: false,
            enabled: true,
            submenu: false,
        }
    }

    /// An icon in front of the words.
    pub fn icon(mut self, glyph: Icon) -> Self {
        self.glyph = Some(glyph);
        self
    }

    /// Anything in front of the words (a status badge).
    pub fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    /// A second, quieter line under the words.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The shortcut that does the same, as GPUI writes key bindings (`"mod-z"`).
    pub fn shortcut(mut self, keys: &'static str) -> Self {
        self.keys = Some(keys);
        self
    }

    /// Quiet words at the end that teach the fast way, where it isn't a key: a
    /// command (`/poll`), what to type (`` ``` ``).
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// One choice of several (a status): ticked when it's the current one.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Something that removes or ends: in the danger colour.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Opens a choice of options in the menu's place (Mute for…): a chevron at the end,
    /// and told to screen readers as something that opens. → opens it too.
    pub fn submenu(mut self) -> Self {
        self.submenu = true;
        self
    }

    /// Shown but can't be chosen now (and the keys skip it).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

enum Entry<A> {
    /// The way back, over all the rest of a page.
    Back,
    Item(MenuItem<A>),
    Slider(MenuSlider<A>),
    Separator,
    Note(SharedString, Hsla),
}

/// A menu, set up by its methods and made by [`Menu::build`].
pub struct Menu<A> {
    id: SharedString,
    name: SharedString,
    entries: Vec<Entry<A>>,
    width: f32,
}

impl<A: Clone + PartialEq + 'static> Menu<A> {
    /// `name` is what assistive technology calls it ("Status").
    pub fn new(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Menu {
            id: id.into(),
            name: name.into(),
            entries: Vec::new(),
            width: MIN_WIDTH,
        }
    }

    pub fn item(mut self, item: MenuItem<A>) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    /// This is a page inside the menu, with the way back to the one before
    /// ([`MenuEvent::Back`]) at the top, over a line. The first Down passes it for the first
    /// choice.
    pub fn back(mut self) -> Self {
        let top: [_; BACK_ENTRIES] = [Entry::Back, Entry::Separator];
        self.entries.splice(0..0, top);
        self
    }

    /// Something set in place, while the menu stays open.
    pub fn slider(mut self, slider: MenuSlider<A>) -> Self {
        self.entries.push(Entry::Slider(slider));
        self
    }

    /// A hairline between groups of items.
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// A line of words that isn't an action (why the items can't be chosen now).
    pub fn note(mut self, text: impl Into<SharedString>, color: Hsla) -> Self {
        self.entries.push(Entry::Note(text.into(), color));
        self
    }

    /// Wider than the narrowest, so long words stay on one line.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(MIN_WIDTH);
        self
    }

    /// The menu, drawn with `state` (which the owner keeps where `slot` finds it); `on`
    /// hears what was chosen.
    pub fn build<V: 'static>(
        self,
        state: &MenuState,
        slot: impl Fn(&mut V) -> &mut MenuState + Copy + 'static,
        on: impl Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>) + 'static,
        t: &Theme,
        cx: &mut Context<V>,
    ) -> Stateful<Div> {
        let c = t.colors;
        let on = Rc::new(on);
        let rows = Rc::new(Rows::of(&self.entries));
        let sliders: Rc<[Option<_>]> = self
            .entries
            .iter()
            .map(|e| match e {
                Entry::Slider(slider) => Some(slider.mover()),
                _ => None,
            })
            .collect();
        let inside = matches!(self.entries.first(), Some(Entry::Back));
        // Whether there was a page to go back to.
        let go_back = {
            let on = on.clone();
            Rc::new(
                move |this: &mut V, window: &mut Window, cx: &mut Context<V>| {
                    if inside {
                        on(this, MenuEvent::Back, window, cx);
                        slot(this).returned();
                        cx.notify();
                    }
                    inside
                },
            )
        };
        // Back a page, or out of the menu from its first.
        let leave = {
            let (on, go_back) = (on.clone(), go_back.clone());
            Rc::new(
                move |this: &mut V, window: &mut Window, cx: &mut Context<V>| {
                    if !go_back(this, window, cx) {
                        on(this, MenuEvent::Dismissed, window, cx)
                    }
                },
            )
        };
        // Row `i` was pressed, or chosen by the keys.
        let press = {
            let (on, rows, go_back) = (on.clone(), rows.clone(), go_back.clone());
            Rc::new(
                move |this: &mut V, i: usize, window: &mut Window, cx: &mut Context<V>| {
                    let Some(action) = rows.actions[i].clone() else {
                        go_back(this, window, cx);
                        return;
                    };
                    if rows.opens[i] {
                        slot(this).trail.push(Lit::new(i, &rows));
                    }
                    on(this, MenuEvent::Chose(action), window, cx);
                },
            )
        };
        // Whether the keys are on a slider, which then goes to `to`.
        let slide = {
            let (on, rows) = (on.clone(), rows.clone());
            Rc::new(
                move |this: &mut V, to: Move, window: &mut Window, cx: &mut Context<V>| {
                    let lit = slot(this).lit_among(&rows);
                    let slider = lit.and_then(|i| sliders.get(i)?.clone());
                    if let Some(moved) = &slider {
                        on(this, MenuEvent::Chose(moved(to)), window, cx);
                    }
                    slider.is_some()
                },
            )
        };
        let highlighted = state.lit_among(&rows);
        if let Some(i) = highlighted.filter(|_| state.show_lit.take()) {
            state.scroll.scroll_to_item(i);
        }
        let step = |by: isize| {
            let rows = rows.clone();
            move |this: &mut V, cx: &mut Context<V>| {
                slot(this).move_to(&rows, |model| match model.highlighted() {
                    None if by > 0 && inside => model.first_from(BACK_ENTRIES, &rows.choosable),
                    _ => model.step(by, &rows.choosable),
                });
                cx.notify();
            }
        };
        let (down, up) = (step(1), step(-1));
        let ends = |last: bool| {
            let (rows, slide) = (rows.clone(), slide.clone());
            move |this: &mut V, window: &mut Window, cx: &mut Context<V>| {
                let end = if last { Move::Most } else { Move::Least };
                if slide(this, end, window, cx) {
                    return;
                }
                slot(this).move_to(&rows, |model| match last {
                    true => model.last(&rows.choosable),
                    false => model.first(&rows.choosable),
                });
                cx.notify();
            }
        };
        let (first, last) = (ends(false), ends(true));
        let set: slider::Set<V, A> = {
            let on = on.clone();
            Rc::new(move |this, action, window, cx| on(this, MenuEvent::Chose(action), window, cx))
        };
        let over = |i: usize| {
            let rows = rows.clone();
            move |this: &mut V, over: &bool, _: &mut Window, cx: &mut Context<V>| {
                let state = slot(this);
                if *over && state.lit_among(&rows) != Some(i) {
                    lit::change(&mut state.lit, &rows, |m| m.hover(i, &rows.choosable));
                    cx.notify();
                }
            }
        };
        // One that's chosen by a press, and lit by the pointer.
        let choice = |row: Stateful<Div>, i: usize, cx: &mut Context<V>| {
            let press = press.clone();
            row.on_click(cx.listener(move |this, _, window, cx| press(this, i, window, cx)))
                .on_hover(cx.listener(over(i)))
        };
        let drawn: Vec<AnyElement> = self
            .entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| match entry {
                Entry::Separator => {
                    let line = div().flex_none().my(px(3.0)).h(px(1.0));
                    line.bg(c.line).into_any_element()
                }
                Entry::Note(text, color) => div()
                    .px(Theme::space(2))
                    .py(px(4.0))
                    .text_size(px(t.size.caption))
                    .text_color(color)
                    .child(text)
                    .into_any_element(),
                Entry::Back => {
                    let lit = highlighted == Some(i);
                    let id = SharedString::from(format!("{}-{i}", self.id));
                    let row = MenuItem::new((), "Back").icon(Icon::Previous);
                    choice(item_row(row, id, lit, t), i, cx).into_any_element()
                }
                Entry::Item(item) => {
                    let (lit, enabled) = (highlighted == Some(i), item.enabled);
                    let id = SharedString::from(format!("{}-{i}", self.id));
                    let row = item_row(item, id, lit, t);
                    match enabled {
                        true => choice(row, i, cx).into_any_element(),
                        false => row.into_any_element(),
                    }
                }
                Entry::Slider(slider) => {
                    let lit = highlighted == Some(i);
                    let id = SharedString::from(format!("{}-{i}", self.id));
                    slider::row(slider, id, lit, set.clone(), t, cx)
                        .on_hover(cx.listener(over(i)))
                        .into_any_element()
                }
            })
            .collect();
        let choose = {
            let (press, rows) = (press.clone(), rows.clone());
            cx.listener(move |this, _: &Choose, window, cx| {
                let lit = slot(this).lit_among(&rows);
                if let Some(i) = MenuModel::on(lit).choose(&rows.choosable) {
                    press(this, i, window, cx);
                }
            })
        };
        let less = {
            let (slide, go_back) = (slide.clone(), go_back.clone());
            cx.listener(move |this, _: &Less, window, cx| {
                if !slide(this, Move::Less, window, cx) {
                    go_back(this, window, cx);
                }
            })
        };
        let more = cx.listener(move |this, _: &More, window, cx| {
            if slide(this, Move::More, window, cx) {
                return;
            }
            let lit = slot(this).lit_among(&rows);
            if let Some(i) = MenuModel::on(lit).choose(&rows.opens) {
                press(this, i, window, cx);
            }
        });
        // The back key and a mouse's back button are the menu's while it's open, wherever the
        // pointer is.
        let back_key = {
            let leave = leave.clone();
            cx.listener(move |this, _: &GoBack, window, cx| leave(this, window, cx))
        };
        let back_button = || {
            let leave = leave.clone();
            cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                if press.button == MouseButton::Navigate(NavigationDirection::Back) {
                    leave(this, window, cx);
                    cx.stop_propagation();
                }
            })
        };
        let (pressed_in, pressed_out) = (back_button(), back_button());
        div()
            .id(self.id)
            .key_context(KEY_CONTEXT)
            .track_focus(&state.focus)
            .track_scroll(&state.scroll)
            .role(Role::Menu)
            .aria_label(self.name)
            .on_action(cx.listener(move |this, _: &Down, _, cx| down(this, cx)))
            .on_action(cx.listener(move |this, _: &Up, _, cx| up(this, cx)))
            .on_action(cx.listener(move |this, _: &First, window, cx| first(this, window, cx)))
            .on_action(cx.listener(move |this, _: &Last, window, cx| last(this, window, cx)))
            .on_action(less)
            .on_action(more)
            .on_action(choose)
            .on_action(cx.listener(move |this, _: &Dismiss, window, cx| leave(this, window, cx)))
            .on_action(back_key)
            .on_any_mouse_down(pressed_in)
            .on_mouse_down_out(pressed_out)
            .w(px(self.width))
            .p(Theme::space(1))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_color(c.text)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(drawn)
    }
}

/// One item's row.
fn item_row<A>(item: MenuItem<A>, id: SharedString, lit: bool, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let words = if item.danger { c.danger } else { c.text };
    let glyph = if item.danger { c.danger } else { c.muted };
    let label = item.label.clone();
    div()
        .id(id)
        .role(match item.checked {
            Some(_) => Role::MenuItemRadio,
            None => Role::MenuItem,
        })
        .aria_label(label.clone())
        .when_some(item.checked, |d, checked| {
            d.aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
        })
        .when(lit, |d| d.aria_active_descendant().bg(c.hover))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .px(Theme::space(2))
        .py(px(5.0))
        .rounded(px(t.radius.sm))
        .text_size(px(t.size.body))
        .text_color(words)
        .map(|d| match item.enabled {
            // The pointer moves the highlight (its on_hover), so there's no hover
            // style of its own: one row is ever drawn lit, the one Enter takes.
            true => d.cursor_pointer(),
            // GPUI has no disabled state for an element; AccessKit's lets screen readers
            // say the item can't be chosen now rather than skip it.
            false => d
                .opacity(0.5)
                .a11y_synthetic_children(|b| b.parent_node().set_disabled()),
        })
        .child(
            div()
                .w(px(16.0))
                .flex_none()
                .flex()
                .justify_center()
                .children(item.glyph.map(|g| icon(g, 14.0, glyph).into_any_element()))
                .children(item.lead),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().child(label))
                .children(item.detail.map(|detail| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(detail)
                })),
        )
        .children(
            (item
                .keys
                .map(|keys| SharedString::from(shortcut::label(keys))))
            .or(item.hint)
            .map(|hint| {
                div()
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(hint)
            }),
        )
        .when(item.checked == Some(true), |d| {
            d.child(icon(Icon::Check, 14.0, c.accent))
        })
        .when(item.submenu, |d| {
            d.aria_expanded(false)
                .child(icon(Icon::Disclose, 12.0, c.muted))
        })
}

/// `menu` floating over the window, kept inside it: from its owner's corner (`anchor`)
/// when `at` is `None` (a menu from a button; put it in the owner's tree where it opens
/// from), or with that corner at the point `at` in the window (a context menu, at the
/// pointer). `offset` moves it from there. In a window too low for it, it scrolls.
pub fn floating(
    menu: Stateful<Div>,
    anchor: Anchor,
    offset: Point<Pixels>,
    at: Option<Point<Pixels>>,
) -> impl IntoElement {
    Floating {
        menu,
        anchor,
        offset,
        at,
    }
}

/// Room left between what floats and the window's edges.
const MARGIN: Pixels = px(8.0);

/// [`floating`]: how high it may be is known only once there's a window to draw it in.
#[derive(IntoElement)]
struct Floating {
    menu: Stateful<Div>,
    anchor: Anchor,
    offset: Point<Pixels>,
    at: Option<Point<Pixels>>,
}

impl RenderOnce for Floating {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let room = window.viewport_size().height - MARGIN * 2.0;
        deferred(
            anchored()
                .anchor(self.anchor)
                .when_some(self.at, |a, at| a.position(at))
                .offset(self.offset)
                .snap_to_window_with_margin(MARGIN)
                .child(self.menu.max_h(room).overflow_y_scroll()),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;

    type Heard = Rc<RefCell<Vec<MenuEvent<&'static str>>>>;

    struct Actions {
        keys: MenuState,
        heard: Heard,
    }

    impl Render for Actions {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let heard = self.heard.clone();
            Menu::new("actions", "Message")
                .item(MenuItem::new("copy", "Copy text").shortcut("mod-c"))
                .item(MenuItem::new("pin", "Pin").enabled(false))
                .separator()
                .item(
                    MenuItem::new("delete", "Delete")
                        .icon(Icon::Delete)
                        .danger(),
                )
                .build(
                    &self.keys,
                    |this: &mut Self| &mut this.keys,
                    move |_, event, _, _| heard.borrow_mut().push(event),
                    &t,
                    cx,
                )
        }
    }

    fn open(cx: &mut TestAppContext) -> (&mut VisualTestContext, Heard) {
        cx.update(bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Actions {
            keys: MenuState::new(cx),
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    /// More than fits in a low window.
    struct Long(MenuState);

    impl Render for Long {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let mut menu = Menu::new("long", "Tom");
            for i in 0..30 {
                let row = div()
                    .size(px(4.0))
                    .debug_selector(move || format!("row-{i}"));
                menu = menu.item(MenuItem::new(i, format!("Item {i}")).lead(row));
            }
            let menu = menu.build(&self.0, |v: &mut Self| &mut v.0, |_, _, _, _| {}, &t, cx);
            div()
                .size_full()
                .child(floating(menu, Anchor::TopLeft, Point::default(), None))
        }
    }

    /// In a window as low as it goes, the wheel and the keys reach what's below.
    #[gpui::test]
    fn a_menu_too_high_for_the_window_scrolls(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| Long(MenuState::new(cx)));
        cx.simulate_resize(gpui::size(px(700.0), px(400.0)));
        cx.update(|window, cx| view.update(cx, |v, cx| v.0.opened(window, cx)));
        cx.run_until_parked();
        let shows = |cx: &mut VisualTestContext, row: &'static str| {
            let row = cx.debug_bounds(row).expect("drawn");
            row.top() >= MARGIN && row.bottom() <= px(400.0) - MARGIN
        };
        assert!(shows(cx, "row-0") && !shows(cx, "row-29"));
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        assert!(shows(cx, "row-29"), "by the keys");
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(60.0), px(200.0)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(2000.0))),
            ..Default::default()
        });
        assert!(shows(cx, "row-0"), "by the wheel");
    }

    #[gpui::test]
    fn it_is_a_named_menu_of_its_items(cx: &mut TestAppContext) {
        let (cx, _) = open(cx);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("Menu").label.as_deref(), Some("Message"));
        let items: Vec<_> = tree
            .with_role("MenuItem")
            .iter()
            .map(|i| i.label.clone())
            .collect();
        assert_eq!(
            items,
            ["Copy text", "Pin", "Delete"].map(|n| Some(n.to_owned()))
        );
    }

    #[gpui::test]
    fn the_keys_skip_a_disabled_item_and_escape_closes(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        cx.simulate_keystrokes("down down enter");
        cx.simulate_keystrokes("end enter home enter escape");
        assert_eq!(
            *heard.borrow(),
            [
                MenuEvent::Chose("delete"),
                MenuEvent::Chose("delete"),
                MenuEvent::Chose("copy"),
                MenuEvent::Dismissed,
            ]
        );
    }

    /// What's drawn lit is what the keys are on: nothing when it opens (the pointer
    /// resting over an entry doesn't light it either; there's no hover style), so the
    /// first Down lights the first entry, and the next moves on from it.
    #[gpui::test]
    fn an_opened_menu_lights_nothing_until_the_first_key(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        let lit = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let active = tree.active.clone()?;
            tree.nodes.iter().find(|n| n.key == active)?.label.clone()
        };
        assert_eq!(lit(cx), None);
        cx.simulate_keystrokes("down");
        assert_eq!(lit(cx).as_deref(), Some("Copy text"));
        cx.simulate_keystrokes("down enter");
        assert_eq!(*heard.borrow(), [MenuEvent::Chose("delete")]);
    }

    /// A menu whose Mute opens a page of choices, with a page inside that.
    struct Pages {
        keys: MenuState,
        page: usize,
        heard: Heard,
    }

    impl Render for Pages {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let menu = Menu::new("pages", format!("Page {}", self.page));
            let menu = match self.page {
                0 => menu
                    .item(MenuItem::new("copy", "Copy"))
                    .item(MenuItem::new("mute", "Mute").submenu()),
                1 => menu
                    .item(MenuItem::new("hour", "An hour"))
                    .item(MenuItem::new("longer", "Longer").submenu())
                    .back(),
                _ => menu
                    .item(MenuItem::new("never", "Never").enabled(false))
                    .back(),
            };
            menu.build(
                &self.keys,
                |this: &mut Self| &mut this.keys,
                |this, event, window, cx| {
                    match event {
                        MenuEvent::Chose("mute" | "longer") => this.page += 1,
                        MenuEvent::Back => this.page -= 1,
                        event => return this.heard.borrow_mut().push(event),
                    }
                    this.keys.turned_page(window, cx);
                    cx.notify();
                },
                &t,
                cx,
            )
        }
    }

    /// [`Pages`] open, and what was chosen in it.
    fn pages(cx: &mut TestAppContext) -> (&mut VisualTestContext, Heard) {
        cx.update(bind_keys);
        let heard = Heard::default();
        let log = heard.clone();
        let (view, cx) = cx.add_window_view(move |_, cx| Pages {
            keys: MenuState::new(cx),
            page: 0,
            heard: log,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        cx.run_until_parked();
        (cx, heard)
    }

    /// The menu's name, and the item the keys are on.
    fn at(cx: &mut VisualTestContext) -> (String, Option<String>) {
        let tree = a11y_tree::tree(cx);
        let lit = tree.active.clone();
        let lit = lit.and_then(|key| tree.nodes.iter().find(|n| n.key == key)?.label.clone());
        (tree.one("Menu").label.clone().expect("a name"), lit)
    }

    #[gpui::test]
    fn a_page_starts_with_the_way_back_and_the_keys_with_the_first_choice(cx: &mut TestAppContext) {
        let (cx, heard) = pages(cx);
        cx.simulate_keystrokes("end enter");
        let tree = a11y_tree::tree(cx);
        let items = tree.with_role("MenuItem").into_iter();
        let items: Vec<_> = items.filter_map(|i| i.label.clone()).collect();
        assert_eq!(items, ["Back", "An hour", "Longer"]);
        assert_eq!(at(cx), ("Page 1".into(), None));
        cx.simulate_keystrokes("down enter");
        assert_eq!(*heard.borrow(), [MenuEvent::Chose("hour")]);
        cx.simulate_keystrokes("up");
        assert_eq!(at(cx).1.as_deref(), Some("Back"));
    }

    /// A list of things to open, which comes and goes while the menu is open.
    struct Things {
        keys: MenuState,
        list: Vec<&'static str>,
        open: Option<&'static str>,
    }

    impl Render for Things {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let menu = Menu::new("things", self.open.unwrap_or("Things"));
            let menu = match self.open {
                Some(_) => menu.item(MenuItem::new("remove", "Remove")).back(),
                None => (self.list.iter()).fold(menu, |menu, thing| {
                    menu.item(MenuItem::new(*thing, *thing).submenu())
                }),
            };
            menu.build(
                &self.keys,
                |this: &mut Self| &mut this.keys,
                |this, event, window, cx| {
                    match event {
                        MenuEvent::Back => this.open = None,
                        MenuEvent::Chose("remove") | MenuEvent::Dismissed => return,
                        MenuEvent::Chose(thing) => this.open = Some(thing),
                    }
                    this.keys.turned_page(window, cx);
                    cx.notify();
                },
                &t,
                cx,
            )
        }
    }

    #[gpui::test]
    fn the_keys_stay_on_an_item_when_the_ones_above_it_go(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| Things {
            keys: MenuState::new(cx),
            list: vec!["one", "two", "three", "four"],
            open: None,
        });
        cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
        let gone = |cx: &mut VisualTestContext, thing| {
            view.update(cx, |v, cx| {
                v.list.retain(|t| *t != thing);
                cx.notify();
            });
            cx.run_until_parked();
        };
        cx.simulate_keystrokes("down down down");
        gone(cx, "one");
        assert_eq!(at(cx).1.as_deref(), Some("three"));
        cx.simulate_keystrokes("enter");
        assert_eq!(at(cx).0, "three");
        // And back on it, wherever it is by now.
        gone(cx, "two");
        cx.simulate_keystrokes("left");
        assert_eq!(at(cx), ("Things".into(), Some("three".into())));
        // It goes itself: the one in its place.
        gone(cx, "three");
        assert_eq!(at(cx).1.as_deref(), Some("four"));
    }

    #[gpui::test]
    fn right_opens_a_page_and_left_escape_or_back_return_to_what_opened_it(
        cx: &mut TestAppContext,
    ) {
        let (cx, heard) = pages(cx);
        // Copy opens nothing, and there's nowhere to go back to.
        cx.simulate_keystrokes("down right left");
        assert_eq!(at(cx), ("Page 0".into(), Some("Copy".into())));
        cx.simulate_keystrokes("down");
        for back in ["left", "escape", "home enter"] {
            cx.simulate_keystrokes("right");
            assert_eq!(at(cx).0, "Page 1", "{back}");
            cx.simulate_keystrokes(back);
            assert_eq!(at(cx), ("Page 0".into(), Some("Mute".into())), "{back}");
        }
        // And from a page inside that one, a step at a time.
        cx.simulate_keystrokes("right end right");
        assert_eq!(at(cx).0, "Page 2");
        cx.simulate_keystrokes("down");
        assert_eq!(at(cx).1.as_deref(), Some("Back"), "nothing else to be on");
        cx.simulate_keystrokes("escape");
        assert_eq!(at(cx), ("Page 1".into(), Some("Longer".into())));
        assert!(heard.borrow().is_empty());
        cx.simulate_keystrokes("escape escape");
        assert_eq!(*heard.borrow(), [MenuEvent::Dismissed]);
    }

    #[gpui::test]
    fn tab_moves_through_the_items_like_the_arrows(cx: &mut TestAppContext) {
        let (cx, heard) = open(cx);
        cx.simulate_keystrokes("tab tab enter");
        cx.simulate_keystrokes("shift-tab enter");
        assert_eq!(
            *heard.borrow(),
            [MenuEvent::Chose("delete"), MenuEvent::Chose("copy")],
            "the disabled item is skipped, as with the arrows"
        );
    }
}
