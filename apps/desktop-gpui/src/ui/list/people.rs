//! People in a list (docs/design/README.md, "Lists"): one line for each, the same wherever
//! people are listed, and one way to go through them by keyboard.
//!
//! The view keeps a [`People`] for each list, [shows](People::show) who is in it before drawing,
//! draws each as a [`Person`] in its [`frame`](People::frame), and gives the keys the frame hears
//! to [`People::hears`]. The list is one Tab stop. The arrows go from one to the next, and Tab or
//! → on to the button of whoever the keys are on. They hold on to a person, not to a place.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement as _, KeyboardButton, KeyboardClickEvent,
    ParentElement as _, Pixels, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px, relative,
};
use yapp_domain::{Status, UserId};
use yapp_protocol::http::UserDto;

use super::{AIRY, AROUND, Column, Held, ListRow, ROW, Room, Wide};
use crate::blocking::shown_name;
use crate::role_look::{self, RoleLook};
use crate::small_moves::turning::turning;
use crate::status;
use crate::theme::Theme;
use crate::theme::contrast::over;
use crate::ui::avatar::{AvatarSize, with_status};
use crate::ui::grid::{self, Grid, GridKey, Step};
use crate::ui::menu::ShowMenu;
use crate::ui::pill::{bot_tag, spoken};
use crate::ui::tooltip::{Tips as _, Tooltip};

/// A person's picture in a list.
pub(crate) const FACE: AvatarSize = AvatarSize::List;
const ROLES: Column = Column::new("Roles", 260.0)
    .in_middle(Wide::Px(220.0))
    .in_narrow(Wide::Px(130.0));
/// Roles that show, where they fit, before the rest is counted.
const ROLES_SHOWN: usize = 2;
/// How much of what's beside a face an @name may take that isn't cut for the name.
const USERNAME: f32 = 0.6;
/// How much of the picture of someone who isn't here is left: on light more of it, where
/// white initials would fade into what's under them.
pub(crate) fn faded(t: &Theme) -> f32 {
    let dark = t.colors.bg.l < 0.5;
    if dark { 0.8 } else { 0.93 }
}

/// What a key asked of a list.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PeopleKey {
    Grid(GridKey),
    /// From a button to its row, and on from there.
    Back(Option<Step>),
    Menu,
}

/// What's to be done about someone, by keyboard.
pub(crate) enum Asked {
    /// Their row was pressed.
    Press(UserId, ClickEvent),
    Menu(UserId, Bounds<Pixels>),
}

/// What a list keeps between draws. Its view may lend it out as it draws.
pub(crate) struct People {
    grid: RefCell<Grid>,
    shown: RefCell<Vec<UserId>>,
    /// Those with a name that someone else in the list has too.
    alike: RefCell<HashSet<UserId>>,
    /// The @name shows however narrow it is.
    usernames: bool,
    /// The button of the row the keys are on.
    button: RefCell<FocusHandle>,
    /// What [`Self::button`] was for someone who went while something else had the keys, as
    /// their open menu, which may give them back to it.
    gone: RefCell<Option<FocusHandle>>,
    /// Whether there is one there.
    has_button: Cell<bool>,
    /// Where that row is in the window.
    lit_at: Rc<Cell<Bounds<Pixels>>>,
    room: Rc<Cell<Room>>,
    airy: bool,
}

impl People {
    /// `scroll` is what it scrolls in; `room` is what it has until it's drawn.
    pub(crate) fn new(scroll: ScrollHandle, room: Room, cx: &mut App) -> People {
        People {
            grid: RefCell::new(Grid::new(scroll, cx)),
            shown: RefCell::default(),
            alike: RefCell::default(),
            usernames: false,
            button: RefCell::new(cx.focus_handle().tab_stop(true)),
            gone: RefCell::default(),
            has_button: Cell::new(false),
            lit_at: Rc::default(),
            room: Rc::new(Cell::new(room)),
            airy: false,
        }
    }

    /// Its rows are [airy](ListRow::airy), for a list beside a channel.
    pub(crate) fn airy(mut self) -> People {
        self.airy = true;
        self
    }

    /// The @name always shows: what's done with someone here is done at once.
    pub(crate) fn with_usernames(mut self) -> People {
        self.usernames = true;
        self
    }

    /// `all` are who may be in it. Those of one name are told apart by their @name.
    pub(crate) fn tells_apart<'a>(&self, all: impl Iterator<Item = &'a UserDto>) {
        let mut first: HashMap<String, UserId> = HashMap::new();
        let mut alike = self.alike.borrow_mut();
        alike.clear();
        for user in all {
            let name = shown_name(user).trim().to_lowercase();
            if let Some(other) = first.insert(name, user.id) {
                alike.extend([other, user.id]);
            }
        }
    }

    /// What `user` is called in the name of a button: with their @name if someone else has the
    /// same name.
    pub(crate) fn name_of(&self, user: &UserDto) -> String {
        match self.alike.borrow().contains(&user.id) {
            true => format!("{} (@{})", shown_name(user), user.username),
            false => shown_name(user).to_owned(),
        }
    }

    fn lit(&self) -> Option<UserId> {
        self.shown.borrow().get(self.grid.borrow().lit()?).copied()
    }

    /// The keys are on someone in it, or on their button.
    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        self.grid.borrow().has_keys(window) || self.on_button(window)
    }

    fn on_button(&self, window: &Window) -> bool {
        self.button.borrow().is_focused(window)
    }

    /// The keys are on a button that isn't there any more.
    pub(crate) fn lost_button(&self, window: &Window) -> bool {
        let gone = self.gone.borrow();
        (self.on_button(window) && !self.has_button.get())
            || gone.as_ref().is_some_and(|gone| gone.is_focused(window))
    }

    /// It shows `now`. The keys stay with the person they're on. With them gone they're on the
    /// row of whoever is there now, not on a button that would do the same to them, and with
    /// nobody left on `page`.
    pub(crate) fn show(
        &self,
        now: Vec<UserId>,
        page: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        let lost = self.lost_button(window);
        if now == *self.shown.borrow() && !lost {
            return;
        }
        let (held, lit) = (self.has_keys(window) || lost, self.lit());
        let mut grid = self.grid.borrow_mut();
        grid.holds(now.len());
        match lit.and_then(|lit| now.iter().position(|one| *one == lit)) {
            Some(at) => {
                grid.light(at);
                if lost {
                    grid.enter(window, cx);
                }
            }
            None => {
                if lit.is_some() {
                    let next = cx.focus_handle().tab_stop(true);
                    self.gone.replace(Some(self.button.replace(next)));
                }
                if held && !grid.enter(window, cx) {
                    window.focus(page, cx);
                }
            }
        }
        self.shown.replace(now);
    }

    /// What `key` asks for. It moves in the list by itself.
    pub(crate) fn hears(&self, key: PeopleKey, window: &mut Window, cx: &mut App) -> Option<Asked> {
        let step = match key {
            PeopleKey::Menu => return Some(Asked::Menu(self.lit()?, self.lit_at.get())),
            PeopleKey::Grid(GridKey::Pick) => {
                let press = ClickEvent::Keyboard(KeyboardClickEvent {
                    button: KeyboardButton::Enter,
                    bounds: self.lit_at.get(),
                });
                return Some(Asked::Press(self.lit()?, press));
            }
            PeopleKey::Grid(GridKey::Go(Step::Right)) => {
                self.to_button(window, cx);
                return None;
            }
            PeopleKey::Grid(GridKey::Go(step)) => Some(step),
            PeopleKey::Back(step) => {
                self.grid.borrow().enter(window, cx);
                step
            }
        };
        if let Some(step) = step {
            self.grid.borrow_mut().step(step);
        }
        None
    }

    /// The keys go to `user`, and to their button if there is one.
    pub(crate) fn pick(&self, user: UserId, window: &mut Window, cx: &mut App) {
        let at = self.shown.borrow().iter().position(|one| *one == user);
        if let Some(at) = at {
            self.grid.borrow_mut().light(at);
            self.to_button(window, cx);
        }
    }

    fn to_button(&self, window: &mut Window, cx: &mut App) {
        match self.has_button.get() {
            true => window.focus(&self.button.borrow(), cx),
            false => drop(self.grid.borrow().enter(window, cx)),
        }
    }

    /// Whether the row the keys are on is out of sight; `None` while they aren't in the list,
    /// or are on a button in it.
    #[cfg(test)]
    pub(crate) fn hidden(&self, window: &Window) -> Option<bool> {
        let grid = self.grid.borrow();
        grid.has_keys(window).then(|| grid.hidden())
    }

    /// What holds the rows, called `name`. `on` hears its keys.
    pub(crate) fn frame<V: 'static>(
        &self,
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        window: &Window,
        cx: &mut Context<V>,
        on: impl Fn(&mut V, PeopleKey, &mut Window, &mut Context<V>) + 'static,
    ) -> Stateful<Div> {
        let (on, view, room) = (Rc::new(on), cx.entity().downgrade(), self.room.clone());
        let hears = {
            let on = on.clone();
            move |key: &GridKey, window: &mut Window, cx: &mut App| {
                let key = PeopleKey::Grid(*key);
                let _ = view.update(cx, |view, cx| {
                    on(view, key, window, cx);
                    cx.notify();
                });
            }
        };
        let back = |step: Option<Step>| {
            let on = on.clone();
            move |view: &mut V, window: &mut Window, cx: &mut Context<V>| {
                on(view, PeopleKey::Back(step), window, cx);
                cx.notify();
            }
        };
        let (left, up, down) = (back(None), back(Some(Step::Up)), back(Some(Step::Down)));
        let el = div().id(id);
        // The rows are made by now: the next draw takes the keys from a button that isn't there.
        let lost = self.lost_button(window);
        (self.grid.borrow().frame(el, window, hears))
            .role(Role::List)
            .aria_label(name)
            .when(self.on_button(window), |d| {
                d.on_action(cx.listener(move |v, _: &grid::Left, window, cx| left(v, window, cx)))
                    .on_action(cx.listener(move |v, _: &grid::Up, window, cx| up(v, window, cx)))
                    .on_action(
                        cx.listener(move |v, _: &grid::Down, window, cx| down(v, window, cx)),
                    )
            })
            .on_action(cx.listener(move |view, _: &ShowMenu, window, cx| {
                on(view, PeopleKey::Menu, window, cx);
                cx.notify();
            }))
            .relative()
            // Faces and buttons line up with what's over and under the list.
            .mx(px(-AROUND))
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |at, window, _| {
                        if room.replace(Room::of(at.size.width)) != room.get() || lost {
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    /// `person` as line `at`, called `id`, for the view to say what a press on it does. `with`
    /// adds what's to be seen, which only those in view need.
    pub(crate) fn row<'a>(
        &self,
        at: usize,
        id: impl Into<ElementId>,
        person: Person<'a>,
        window: &Window,
        t: &Theme,
        with: impl FnOnce(Person<'a>) -> Person<'a>,
    ) -> Stateful<Div> {
        let grid = self.grid.borrow();
        let (room, on) = (self.room.get(), grid.lit() == Some(at));
        let has_keys = on && self.has_keys(window);
        // Out of view it keeps its place and its words, which is all anyone gets from it there.
        if !has_keys && !grid.near(at) {
            let row = div().id(id).role(Role::ListItem).aria_label(person.says());
            let row = row.relative().flex_none();
            let row = row.h(px(if self.airy { AIRY } else { ROW }));
            let wakes = grid.wakes(|cx| cx.refresh_windows());
            return grid.placed(at, row.child(wakes), window);
        }
        let person = with(person);
        if on {
            self.has_button.set(person.button.is_some());
        }
        let held = match (has_keys, person.chosen) {
            (true, _) => Held::of(true, true, window),
            (false, true) => Held::Chosen,
            (false, false) => Held::No,
        };
        let told = self.usernames || self.alike.borrow().contains(&person.user.id);
        let row = person.line(
            (room, told, held != Held::No),
            window,
            t,
            |button| match has_keys {
                true => button.track_focus(&self.button.borrow()),
                false => button.tab_stop(false),
            },
        );
        let row = if self.airy { row.airy() } else { row };
        let row = row.held(held).build(id, t);
        let lit_at = self.lit_at.clone();
        let tells = canvas(move |at, _, _| lit_at.set(at), |_, _, _, _| {});
        (grid.placed(at, row, window)).when(on, |d| d.child(tells.absolute().inset_0()))
    }
}

/// What somebody is at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Doing {
    /// As it stands at the end of their line: a word, or a few.
    pub(crate) word: SharedString,
    /// As it's read out. Empty if their status says the same.
    pub(crate) said: SharedString,
}

/// Someone to show in a list.
pub(crate) struct Person<'a> {
    user: &'a UserDto,
    /// Their picture, `face` across.
    picture: Option<AnyElement>,
    face: AvatarSize,
    /// An agent, whose list says so in its name.
    agent: bool,
    /// What they're at now, in a list that says so at the end of each line.
    doing: Option<Option<Doing>>,
    /// `None` for a bot, or where it isn't known.
    status: Option<Status>,
    /// What the list lies on, as its mark is cut out of it.
    ground: Option<Hsla>,
    /// Whether it's one of YAPP's own, if it's a bot.
    official: bool,
    /// `None` in a list that doesn't tell them.
    roles: Option<&'a [RoleLook]>,
    button: Option<Stateful<Div>>,
    /// The button is in sight only with the pointer or the keys on the line.
    tucked: bool,
    over: Option<AnyElement>,
    chosen: bool,
}

impl<'a> Person<'a> {
    pub(crate) fn new(user: &'a UserDto) -> Person<'a> {
        Person {
            user,
            picture: None,
            face: FACE,
            agent: false,
            doing: None,
            status: None,
            ground: None,
            official: false,
            roles: None,
            button: None,
            tucked: false,
            over: None,
            chosen: false,
        }
    }

    pub(crate) fn picture(mut self, picture: AnyElement) -> Self {
        self.picture = Some(picture);
        self
    }

    /// [`picture`](Self::picture) is this large.
    pub(crate) fn face(mut self, face: AvatarSize) -> Self {
        self.face = face;
        self
    }

    /// It's known to be an agent.
    pub(crate) fn agent(mut self) -> Self {
        self.agent = true;
        self
    }

    /// What they're at now stands at the end of their line, if anything is known of it.
    pub(crate) fn doing(mut self, doing: Option<Doing>) -> Self {
        self.doing = Some(doing);
        self
    }

    /// How they are, in a list that lies on `ground`.
    pub(crate) fn status(mut self, status: Status, ground: Hsla) -> Self {
        self.ground = Some(ground);
        self.status = (!self.user.bot).then_some(status);
        self
    }

    pub(crate) fn official(mut self, official: bool) -> Self {
        self.official = official;
        self
    }

    pub(crate) fn roles(mut self, roles: &'a [RoleLook]) -> Self {
        self.roles = Some(roles);
        self
    }

    /// What can be done about them, always there: ⋯, or the one thing there is.
    pub(crate) fn button(mut self, button: Stateful<Div>) -> Self {
        self.button = Some(button);
        self
    }

    /// The [`button`](Self::button) waits for the pointer or the keys, over the words at the end.
    pub(crate) fn tucked(mut self) -> Self {
        self.tucked = true;
        self
    }

    /// What's open from the button, such as its menu.
    pub(crate) fn over(mut self, over: Option<AnyElement>) -> Self {
        self.over = over;
        self
    }

    /// Something about them is open.
    pub(crate) fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    /// All of it, for a screen reader.
    fn says(&self) -> SharedString {
        let name = shown_name(self.user);
        let name = match self.user.bot {
            true if self.agent => format!("{name} (agent)"),
            true => format!("{name} {}", spoken(self.official)),
            false => name.to_owned(),
        };
        let status = self.status.map(|status| status::label(status).to_owned());
        let doing = self
            .doing
            .iter()
            .flatten()
            .map(|doing| doing.said.to_string());
        let doing = doing.filter(|said| !said.is_empty());
        let roles = self.roles.filter(|roles| !roles.is_empty());
        let roles = roles.map(|roles| role_look::said(roles).to_string());
        let all = std::iter::once(format!("{name} (@{})", self.user.username));
        let all = all.chain(status);
        let all: Vec<_> = all.chain(doing).chain(roles).collect();
        all.join(", ").into()
    }

    /// The line in a list with `room`, with its button as `held` by the keys. With `told` the
    /// @name shows in any of them, and all of it. The `chosen` one is filled.
    fn line(
        self,
        (room, told, chosen): (Room, bool, bool),
        window: &Window,
        t: &Theme,
        held: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    ) -> ListRow {
        let (c, says) = (t.colors, self.says());
        let ground = self.ground.unwrap_or(c.bg);
        let ground = match chosen {
            true => over(c.selected, ground).into(),
            false => ground,
        };
        let away = self.status == Some(Status::Offline);
        let picture = self.picture.map(|picture| match self.status {
            Some(status) => {
                // Not its mark, which has to be seen on what's under it.
                let picture = div().when(away, |d| d.opacity(faded(t))).child(picture);
                with_status(picture.into_any_element(), self.face, status, ground, t)
            }
            None => picture,
        });
        let name = div()
            .truncate()
            .when(away, |d| d.text_color(c.soft))
            .child(shown_name(self.user).to_owned());
        let id = SharedString::from(format!("roles-of-{}", self.user.id));
        let roles = self.roles.map(|roles| {
            let width = match ROLES.width(room) {
                Some(Wide::Px(width)) => width,
                _ => 0.0,
            };
            let shows = role_look::fitting(roles, ROLES_SHOWN, width, window, t);
            role_look::tags(id, roles, shows, t).map(|tags| {
                let all = role_look::said(roles);
                tags.tip(Tooltip::builder(all, *t)).into_any_element()
            })
        });
        let row =
            ListRow::new(room, Role::ListItem, name, says.into()).lead(div().children(picture));
        let row = match self.user.bot && !self.agent {
            true => row.beside(bot_tag(self.official, t)),
            false => row,
        };
        let username = format!("@{}", self.user.username);
        let row = match room {
            _ if told => {
                let username = div().max_w(relative(USERNAME)).truncate().child(username);
                let small = username.text_size(px(t.size.small)).text_color(c.muted);
                let whose = self.user.username.clone();
                let small = small.debug_selector(move || format!("username-{whose}"));
                row.beside(small.flex_none())
            }
            Room::Narrow => row,
            Room::Wide | Room::Middle => row.path(username),
        };
        let row = match roles {
            Some(roles) => row.cell(&ROLES, roles),
            None => row,
        };
        let row = match self.doing {
            Some(doing) => {
                let id = SharedString::from(format!("doing-{}", self.user.id));
                let word = doing.map_or_else(SharedString::default, |doing| doing.word);
                let says = !word.is_empty();
                row.end(turning(id, word).at_the_right(), says)
            }
            None => row,
        };
        match self.button {
            Some(button) => {
                let button = div()
                    .id("person-button")
                    .key_context(crate::panels::BUTTON_CONTEXT)
                    .relative()
                    .child(held(button))
                    .children(self.over);
                match self.tucked {
                    true => row.actions(button),
                    false => row.always(button),
                }
            }
            None => row,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_fixture::person;

    #[test]
    fn a_row_says_all_of_itself() {
        let ann = person("Ann");
        let says = |person: Person<'_>| person.says().to_string();
        assert_eq!(says(Person::new(&ann)), "Ann (@ann)");
        let away = Person::new(&ann)
            .status(Status::Offline, gpui::white())
            .roles(&[]);
        assert_eq!(says(away), "Ann (@ann), Offline");
        let bot = UserDto { bot: true, ..ann };
        // A bot isn't online or away.
        let said = says(
            Person::new(&bot)
                .status(Status::Offline, gpui::white())
                .official(true),
        );
        assert_eq!(said, format!("Ann {} (@ann)", spoken(true)));
    }
}
