//! A menu: a short list of actions that floats over the page, opened by a button (the
//! Send ▾ menu) or, as a context menu, at the pointer (right-click menus, #144). Items
//! have an icon, words, an optional second line, a tick or a shortcut hint; separators
//! group them; danger items are red. ↑ ↓ (or Tab, Shift-Tab) move, Home and End jump,
//! Enter chooses, Esc closes. A [`MenuSlider`] is set in place, with ← → while it's
//! highlighted.
//!
//! An item can have a submenu ([`MenuItem::submenu`]), which opens beside the menu: when
//! the pointer rests on the item, at a click, or with → or Enter, which go to its first
//! choice. ←, Esc, the back key and a mouse's back button close it, and then the keys are on
//! the item it was opened from. On its way there the pointer may cross other items (`aim`).
//! In a window with no room beside the menu, it takes the menu's place and starts with a way
//! back.
//!
//! The owner keeps a [`MenuState`] (what's open and lit, and focus) and builds the menu with
//! each draw, so its items always show the current state; it hears what happens as
//! [`MenuEvent`]s. Tell the state when the menu opens. A menu for a thing, opened by
//! right-click, its ⋯ button or the keyboard, keeps a [`ContextMenu`] instead, which does
//! more of that.

mod aim;
mod around;
mod beside;
mod context;
mod fit;
mod hands;
mod likeness;
mod lit;
mod model;
mod owner;
mod row;
pub(super) mod slider;
mod state;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnimationExt as _, AnyElement, App, Bounds, Context, Div, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point,
    RenderOnce, Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, actions, anchored, canvas, deferred, div, point,
    prelude::FluentBuilder as _, px,
};

pub(crate) use aim::{Side, heads_for};
pub use context::{ContextMenu, Edge, Opener, ShowMenu};
pub use slider::{MenuSlider, Scale};
pub use state::MenuState;

use crate::icons::Icon;
use crate::motion::{SMALL, in_turn};
use crate::theme::Theme;
use crate::ui::grows::{Begins, Grows, Opening, Shown, grows};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::shortcut;
use crate::ui::way_back::GoBack;
use aim::MARGIN;
use beside::{Beside, highest};
use hands::Hands;
use likeness::Likeness;
use lit::Rows;
use owner::{Action, Reach, reach};
use row::Look;

actions!(
    yapp_menu,
    [Up, Down, Less, More, First, Last, Choose, Dismiss]
);

pub const KEY_CONTEXT: &str = "Menu";

/// How many entries the way back takes, at the top of a submenu in its menu's place: its
/// row, and the line.
const BACK_ENTRIES: usize = 2;

/// The narrowest a menu gets.
const MIN_WIDTH: f32 = 200.0;

/// What the menu tells its owner.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEvent<A> {
    /// An item was chosen: its action. Or a slider was moved: the owner keeps the menu
    /// open for those.
    Chose(A),
    /// The submenu of the item with this action opened, for an owner that has something to
    /// fetch for it.
    Opened(A),
    /// Escape, with no submenu open: close without choosing.
    Dismissed,
    /// The mouse went down outside the menu and its submenus: close. Where, if that can go on
    /// to click something ([`may_click`](crate::popover::may_click)).
    PressedOutside(Option<Point<Pixels>>),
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
    /// `checked` is whether it's on, not that it's the one picked of several.
    switch: bool,
    danger: bool,
    enabled: bool,
    submenu: Option<Box<Menu<A>>>,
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
            switch: false,
            danger: false,
            enabled: true,
            submenu: None,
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

    /// Something of its own that's on or off, drawn as a switch.
    pub fn switch(mut self, on: bool) -> Self {
        (self.checked, self.switch) = (Some(on), true);
        self
    }

    /// Something that removes or ends: in the danger colour.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Opens `menu` beside this one, a choice of options (Mute for…): a chevron at the end,
    /// and told to screen readers as something that opens.
    pub fn submenu(mut self, menu: Menu<A>) -> Self {
        self.submenu = Some(Box::new(menu));
        self
    }

    /// Shown but can't be chosen now (and the keys skip it).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What a screen reader says after its words.
    fn described(&self) -> Option<SharedString> {
        let hint = self.hint.as_ref().filter(|_| self.keys.is_none());
        match (hint, &self.detail) {
            (Some(hint), Some(detail)) => Some(format!("{hint}. {detail}").into()),
            (one, other) => one.or(other.as_ref()).cloned(),
        }
    }

    /// The same, with its action as the menu keeps it.
    fn plain(self) -> MenuItem<Action>
    where
        A: PartialEq + 'static,
    {
        MenuItem {
            action: Action::of(self.action),
            label: self.label,
            detail: self.detail,
            glyph: self.glyph,
            lead: self.lead,
            keys: self.keys,
            hint: self.hint,
            checked: self.checked,
            switch: self.switch,
            danger: self.danger,
            enabled: self.enabled,
            submenu: self.submenu.map(|menu| Box::new(menu.plain())),
        }
    }
}

enum Entry<A> {
    /// The way back, over all the rest of a submenu in its menu's place.
    Back,
    Item(MenuItem<A>),
    Slider(MenuSlider<A>),
    Separator,
    Note(SharedString, Hsla),
    /// What a press on the menu's button does, with its keys, over all the rest.
    Title(SharedString, Option<SharedString>),
    /// Only to be looked at.
    Picture(AnyElement),
}

/// A menu, set up by its methods and made by [`Menu::build`].
pub struct Menu<A> {
    id: SharedString,
    name: SharedString,
    entries: Vec<Entry<A>>,
    width: f32,
}

impl<A: PartialEq + 'static> Menu<A> {
    /// The same, with its actions as the menu keeps them.
    fn plain(self) -> Menu<Action> {
        let entries = self.entries.into_iter().map(|entry| match entry {
            Entry::Back => Entry::Back,
            Entry::Item(item) => Entry::Item(item.plain()),
            Entry::Slider(slider) => Entry::Slider(slider.plain()),
            Entry::Separator => Entry::Separator,
            Entry::Note(text, color) => Entry::Note(text, color),
            Entry::Title(text, keys) => Entry::Title(text, keys),
            Entry::Picture(shown) => Entry::Picture(shown),
        });
        Menu {
            entries: entries.collect(),
            id: self.id,
            name: self.name,
            width: self.width,
        }
    }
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

    /// The words of its button's tooltip, whose place the menu takes: `keys` as GPUI writes
    /// key bindings.
    pub fn title(mut self, text: impl Into<SharedString>, keys: Option<&str>) -> Self {
        let keys = keys.map(|keys| SharedString::from(shortcut::label(keys)));
        self.entries.push(Entry::Title(text.into(), keys));
        self.separator()
    }

    /// Something that shows how things are, and can't be chosen.
    pub fn picture(mut self, shown: impl IntoElement) -> Self {
        self.entries.push(Entry::Picture(shown.into_any_element()));
        self
    }

    /// At least this wide; it grows by itself for longer items.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(MIN_WIDTH);
        self
    }

    /// The menu, drawn with `state` (which the owner keeps where `slot` finds it), with the
    /// submenus open from it; `on` hears what happens.
    pub fn build<V: 'static>(
        self,
        state: &MenuState,
        slot: impl Fn(&mut V) -> &mut MenuState + 'static,
        on: impl Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>) + 'static,
        t: &Theme,
        cx: &mut Context<V>,
    ) -> Floats {
        let reach = reach(slot, on, cx);
        self.plain().fitted(t, cx).drawn(state, reach, t)
    }
}

/// The same for every owner and all actions, so it's in the app once.
impl Menu<Action> {
    fn drawn(self, state: &MenuState, reach: Reach, t: &Theme) -> Floats {
        let (mut menus, levels) = self.open_ones(state);
        let in_place = |i: usize| state.levels.get(i).is_some_and(|l| l.in_place.get());
        let last = menus.len() - 1;
        let drawn = (0..=last).filter(|&i| i == last || !in_place(i + 1));
        let drawn: Vec<_> = drawn.collect();
        // With nothing lit in the last yet, the keys are still on what opened it.
        let waits = last > 0 && !in_place(last);
        let waits = waits && state.levels[last].lit_among(&levels[last]).is_none();
        let keyed = if waits { last - 1 } else { last };
        let hands = Rc::new(Hands {
            reach,
            levels,
            drawn: drawn.clone(),
            keyed,
            turn: state.turn,
        });
        // From the last to the first, each beside its row in the one before.
        let mut beside = None;
        for (nth, &i) in drawn.iter().enumerate().rev() {
            let (menu, likeness) = menus.remove(i).draw(i, beside.take(), state, &hands, t);
            // The menu the keys are in has focus: a screen reader follows what's lit only
            // inside that, and a submenu isn't inside the menu it's beside.
            let menu = menu.when(i == keyed, |menu| menu.track_focus(state.focus()));
            menus.truncate(i);
            let Some(before) = nth.checked_sub(1).map(|n| drawn[n]) else {
                return Floats {
                    what: with_keys(menu, &hands),
                    scroll: Some(state.levels[i].scroll.clone()),
                    opening: None,
                    likeness: Some(Rc::new(likeness)),
                };
            };
            // It's where the submenu of the menu before is, if not that one itself.
            let place = &state.levels[before + 1];
            let of = &state.levels[before];
            beside = Some(Beside::new(
                menu,
                place.scroll.clone(),
                of.scroll.clone(),
                of.side.get(),
                place.side.clone(),
                place.in_place.clone(),
            ));
        }
        unreachable!("the first of them returns")
    }

    /// This menu and the submenus open from it, each after the one it was opened from, and
    /// their rows. One whose item has gone isn't open any more, nor what it led to.
    fn open_ones(self, state: &MenuState) -> (Vec<Self>, Vec<Rows>) {
        let mut rows = vec![Rows::of(&self, None)];
        let mut menus = vec![self];
        for level in &state.levels[1..] {
            let (Some(menu), Some(before)) = (menus.last_mut(), rows.last()) else {
                break;
            };
            let opener = level.opener.as_ref().and_then(|item| item.itself(before));
            let Some((i, mut submenu)) = opener.and_then(|i| Some((i, menu.take_submenu(i)?)))
            else {
                break;
            };
            if level.in_place.get() {
                let way_back: [_; BACK_ENTRIES] = [Entry::Back, Entry::Separator];
                submenu.entries.splice(0..0, way_back);
            }
            rows.push(Rows::of(&submenu, Some(i)));
            menus.push(submenu);
        }
        (menus, rows)
    }

    fn take_submenu(&mut self, i: usize) -> Option<Self> {
        match self.entries.get_mut(i)? {
            Entry::Item(item) if item.enabled => item.submenu.take().map(|menu| *menu),
            _ => None,
        }
    }

    /// Menu `depth` of the open ones: its panel and rows, `beside` the one whose submenu
    /// that is.
    fn draw(
        self,
        depth: usize,
        mut beside: Option<Beside>,
        state: &MenuState,
        hands: &Rc<Hands>,
        t: &Theme,
    ) -> (Stateful<Div>, Likeness) {
        let c = t.colors;
        let (level, rows) = (&state.levels[depth], &hands.levels[depth]);
        let open = hands.open_row(depth);
        let lit = level.lit_among(rows);
        level.show(lit);
        let lit = open.or(lit);
        let active = lit.filter(|_| depth == hands.keyed);
        let ids: Vec<_> = (0..self.entries.len())
            .map(|i| SharedString::from(format!("{}-{i}", self.id)))
            .collect();
        let rooms: Vec<_> = (0..self.entries.len())
            .map(|i| row::room(&self.entries, i, c.line))
            .collect();
        let name = self.name.clone();
        let many = self.entries.len();
        let opens = rows.opens.iter().map(Option::is_some).collect();
        let likeness = Likeness::of(&self.entries, opens, lit, level.scroll.clone(), t);
        let entries = self.entries.into_iter().zip(ids).zip(rooms).enumerate();
        let drawn = entries.map(|(i, ((entry, id), room))| {
            let look = Look {
                lit: lit == Some(i),
                active: active == Some(i),
                opens: rows.opens[i].as_ref().map(|_| open == Some(i)),
            };
            let (area, row, can) = match entry {
                // Drawn with the row after it.
                Entry::Separator => return div().flex_none().into_any_element(),
                Entry::Note(text, color) => {
                    // The menu's own name is said already.
                    let says_more = text != name;
                    let words = note_words(text.clone(), color, t)
                        .id(SharedString::from(format!("{id}-note")))
                        .when(says_more, |d| d.role(Role::Label).aria_value(text));
                    return room.child(words).into_any_element();
                }
                Entry::Title(text, keys) => {
                    return room.child(title(text, keys, id, t)).into_any_element();
                }
                Entry::Picture(shown) => {
                    let shown = div().px(Theme::space(2)).pb(px(6.0)).child(shown);
                    return room.child(shown).into_any_element();
                }
                Entry::Slider(slider) => {
                    let set = hands.clone();
                    let set: slider::Set = Rc::new(move |action, window, cx| {
                        let chose = || MenuEvent::Chose(action.clone());
                        set.act(|_, owner, w| owner.tell(chose(), w), window, cx)
                    });
                    let area = room.id(SharedString::from(format!("{id}-row")));
                    let slider = slider::row(slider, id, look.lit, set, t);
                    return under_pointer(area, (depth, i), hands)
                        .child(slider)
                        .into_any_element();
                }
                Entry::Back => {
                    let back = MenuItem::new((), "Back").icon(Icon::Previous);
                    let (area, row) = row::item(back, id, room, look, t);
                    (area, row, true)
                }
                Entry::Item(item) => {
                    let can = item.enabled;
                    let (area, row) = row::item(item, id, room, look, t);
                    (area, row, can)
                }
            };
            let beside = beside.take_if(|_| open == Some(i));
            let beside = beside.map(|b| deferred(b).with_priority(depth + 2));
            under_pointer(area, (depth, i), hands)
                .when(can, |area| pressable(area, (depth, i), hands))
                // It follows the box: only how it shows, so a click finds it at once. Around the
                // row, which may be dimmed itself.
                .child(div().child(row.children(beside)).with_spring(
                    ("follows", i),
                    SMALL.once(),
                    move |follows, at| follows.opacity(in_turn(at.0, i, many)),
                ))
                .into_any_element()
        });
        let drawn: Vec<_> = drawn.collect();
        let pressed = hands.clone();
        let menu = div()
            .debug_selector({
                let id = self.id.clone();
                move || id.to_string()
            })
            .id(self.id)
            .role(Role::Menu)
            .aria_label(self.name)
            // A press on the menu stays in it: a click on an item would otherwise also reach
            // what's under it.
            .occlude()
            .on_any_mouse_down(move |press, window, cx| {
                pressed.act(|h, owner, w| h.pressed_inside(owner, press, w), window, cx)
            })
            .w(px(self.width))
            .min_h(level.at_least)
            .py(Theme::space(1))
            .rounded(px(t.radius.menu))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .text_color(c.text)
            .shadow_lg()
            .flex()
            .flex_col()
            .children(drawn);
        (menu, likeness)
    }
}

/// A line of words in a menu.
fn note_words(text: SharedString, color: Hsla, t: &Theme) -> Div {
    div()
        .px(Theme::space(2))
        .py(px(4.0))
        .text_size(px(t.size.caption))
        .text_color(color)
        .child(text)
}

/// The line over a menu that says what its button does.
fn title(text: SharedString, keys: Option<SharedString>, id: SharedString, t: &Theme) -> Div {
    let words = div()
        .id(SharedString::from(format!("{id}-title")))
        .debug_selector({
            let text = text.clone();
            move || format!("menu title: {text}")
        })
        .role(Role::Label)
        .aria_value(text.clone())
        .child(text);
    title_row(words, keys, t)
}

/// The same to look at, with `words` in it.
fn title_row(words: impl IntoElement, keys: Option<SharedString>, t: &Theme) -> Div {
    let words = div()
        .flex_1()
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .child(words);
    div()
        .flex()
        .items_baseline()
        .gap(row::BETWEEN)
        .px(Theme::space(2))
        .py(px(5.0))
        .text_size(px(t.size.body))
        .child(words)
        .children(keys.map(|keys| {
            div()
                .flex_none()
                .text_size(px(t.size.caption))
                .text_color(t.colors.muted)
                .child(keys)
        }))
}

/// Row `i` of menu `depth`, `area`, hears the pointer come and go.
fn under_pointer(
    area: Stateful<Div>,
    (depth, i): (usize, usize),
    hands: &Rc<Hands>,
) -> Stateful<Div> {
    let (moves, leaves) = (hands.clone(), hands.clone());
    area.on_mouse_move(move |e, window, cx| {
        moves.act(|h, owner, w| h.moved(owner, (depth, i), e, w), window, cx)
    })
    .on_hover(move |over, window, cx| {
        if !over {
            leaves.act(|h, owner, _| h.left(owner, depth, i), window, cx)
        }
    })
}

/// ...and presses.
fn pressable(area: Stateful<Div>, (depth, i): (usize, usize), hands: &Rc<Hands>) -> Stateful<Div> {
    let (pressed, clicked) = (hands.clone(), hands.clone());
    area.on_mouse_down(MouseButton::Left, move |press, window, cx| {
        let at = press.position;
        pressed.act(|h, owner, _| h.pressed(owner, depth, i, at), window, cx)
    })
    .on_click(move |click, window, cx| {
        clicked.act(
            |h, owner, w| h.clicked(owner, (depth, i), click, w),
            window,
            cx,
        )
    })
}

/// `menu`, the first of the open ones, has the keys for all of them.
fn with_keys(menu: Stateful<Div>, hands: &Rc<Hands>) -> Stateful<Div> {
    macro_rules! on {
        (|$hands:ident, $owner:ident, $w:ident| $does:expr) => {{
            let hands = hands.clone();
            move |_, window, cx| {
                hands.act(
                    |$hands, $owner, $w| {
                        $does;
                    },
                    window,
                    cx,
                )
            }
        }};
    }
    let outside = hands.clone();
    menu.key_context(KEY_CONTEXT)
        .on_action::<Down>(on!(|h, owner, _w| h.step(owner, 1)))
        .on_action::<Up>(on!(|h, owner, _w| h.step(owner, -1)))
        .on_action::<First>(on!(|h, owner, w| h.end(owner, false, w)))
        .on_action::<Last>(on!(|h, owner, w| h.end(owner, true, w)))
        .on_action::<Less>(on!(|h, owner, w| h.less(owner, w)))
        .on_action::<More>(on!(|h, owner, w| h.more(owner, w)))
        .on_action::<Choose>(on!(|h, owner, w| h.choose(owner, w)))
        .on_action::<Dismiss>(on!(|h, owner, w| h.leave(owner, w)))
        .on_action::<GoBack>(on!(|h, owner, w| h.leave(owner, w)))
        .on_mouse_down_out(move |press, window, cx| {
            outside.act(|h, owner, w| h.pressed_outside(owner, press, w), window, cx)
        })
}

/// Where a menu opens that belongs to a button but is drawn elsewhere, over the window: under
/// the button, so that a second press still reaches it.
#[derive(Clone, Default)]
pub struct UnderButton(Rc<Cell<Point<Pixels>>>);

impl UnderButton {
    /// Put in the button, it tells where the button is.
    pub fn watch(&self) -> impl IntoElement + use<> {
        let corner = self.0.clone();
        let tell = move |at: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            corner.set(at.bottom_left());
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset_0()
    }

    /// Just below its left edge.
    pub fn at(&self) -> Point<Pixels> {
        self.0.get() + point(px(0.0), px(4.0))
    }
}

/// `menu` floating over the window, kept inside it: from its owner's corner (`anchor`)
/// when `at` is `None` (a menu from a button; put it in the owner's tree where it opens
/// from), or with that corner at the point `at` in the window (a context menu, at the
/// pointer). `offset` moves it from there. In a window too low for it, it scrolls.
pub fn floating(
    menu: impl Into<Floats>,
    anchor: Anchor,
    offset: Point<Pixels>,
    at: Option<Point<Pixels>>,
) -> impl IntoElement {
    Floating {
        menu: menu.into(),
        anchor,
        offset,
        at,
    }
}

/// What floats over the window: a menu, which knows where it's scrolled to, or something else.
pub struct Floats {
    what: Stateful<Div>,
    scroll: Option<ScrollHandle>,
    opening: Option<Opening>,
    /// What of it goes along as it leaves.
    likeness: Option<Rc<dyn Shown>>,
}

impl Floats {
    /// It's open this time: it goes back where it came from once that's over.
    pub(crate) fn opened(mut self, opening: Option<Opening>) -> Floats {
        self.opening = opening;
        self
    }

    /// The box that grows `from` there, no higher than `most`.
    fn grows(self, from: Begins, most: Pixels, window: &Window, cx: &App) -> Grows {
        let t = crate::appearance::theme(window, cx);
        let scroll = self.scroll;
        grows(
            self.what.max_h(most),
            from,
            self.opening,
            self.likeness,
            window,
            |what| match &scroll {
                Some(scroll) => what.scrolls_with(scroll, &t),
                None => what.scrolls(&t),
            },
        )
    }
}

impl From<Stateful<Div>> for Floats {
    fn from(what: Stateful<Div>) -> Floats {
        Floats {
            what,
            scroll: None,
            opening: None,
            likeness: None,
        }
    }
}

/// Tests draw a menu by itself, where there's room for all of it.
#[cfg(test)]
impl IntoElement for Floats {
    type Element = Stateful<Div>;

    fn into_element(self) -> Stateful<Div> {
        match &self.scroll {
            Some(scroll) => self.what.track_scroll(scroll),
            None => self.what,
        }
    }
}

/// [`floating`]: how high it may be is known only once there's a window to draw it in.
#[derive(IntoElement)]
struct Floating {
    menu: Floats,
    anchor: Anchor,
    offset: Point<Pixels>,
    at: Option<Point<Pixels>>,
}

impl RenderOnce for Floating {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let from = match self.at {
            Some(at) => Begins::pointer(at),
            None => Begins::Corner(self.anchor, self.offset),
        };
        let menu = self.menu.grows(from, highest(window), window, cx);
        deferred(
            anchored()
                .anchor(self.anchor)
                .when_some(self.at, |a, at| a.position(at))
                .offset(self.offset)
                .snap_to_window_with_margin(MARGIN)
                .child(menu),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod submenu_tests;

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
        cx.update(crate::keys::bind_keys);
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
        cx.update(crate::keys::bind_keys);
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
        assert!(tree.labelled("Pin").disabled && !tree.labelled("Delete").disabled);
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
