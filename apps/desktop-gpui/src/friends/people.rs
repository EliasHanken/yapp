//! A list of friends by keyboard. It's one Tab stop: the arrows go by where people stand, in
//! one column or two, and Tab goes on to the buttons of the one they're on. The keys hold on
//! to a person, not to a place.

use gpui::{App, FocusHandle, ScrollHandle, Window};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use crate::ui::grid::Grid;

/// A button on a person's row, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Does {
    Wave,
    Message,
    More,
}

/// What of a person's row has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Has {
    Row,
    Button(Does),
}

pub(super) struct People {
    pub grid: Grid,
    pub shown: Vec<UserDto>,
    /// Others are about to be shown, from the first.
    anew: bool,
    /// The buttons of the row the keys are on, one per [`Does`].
    buttons: [FocusHandle; 3],
}

impl People {
    pub fn new(scroll: ScrollHandle, cx: &mut App) -> Self {
        People {
            grid: Grid::new(scroll, cx),
            shown: Vec::new(),
            anew: false,
            buttons: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }

    pub fn button(&self, does: Does) -> &FocusHandle {
        &self.buttons[does as usize]
    }

    pub fn has_keys(&self, window: &Window) -> Option<Has> {
        let buttons = [Does::Wave, Does::Message, Does::More];
        let on = |does: &Does| self.button(*does).is_focused(window);
        match buttons.into_iter().find(on) {
            Some(does) => Some(Has::Button(does)),
            None => self.grid.has_keys(window).then_some(Has::Row),
        }
    }

    pub fn lit(&self) -> Option<&UserDto> {
        self.shown.get(self.grid.lit()?)
    }

    fn place_of(&self, user: UserId) -> Option<usize> {
        self.shown.iter().position(|shown| shown.id == user)
    }

    /// Whoever is shown next, begin at the first of them: not at the one it was on.
    pub fn begin(&mut self) {
        self.grid.begin();
        self.anew = true;
    }

    /// Show `people`, still on the one it was on.
    fn show(&mut self, people: Vec<UserDto>) {
        let anew = std::mem::take(&mut self.anew);
        let lit = self.lit().filter(|_| !anew).map(|user| user.id);
        self.shown = people;
        self.grid.holds(self.shown.len());
        if let Some(at) = lit.and_then(|lit| self.place_of(lit)) {
            self.grid.light(at);
        }
    }
}

/// `lists` show `now`. The keys stay with the person they're on, in whichever list, on
/// the same button; with them gone, on whoever is near; and with nobody there, on `page`.
pub(super) fn settle<const N: usize>(
    lists: &mut [People; N],
    now: [Vec<UserDto>; N],
    page: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let held = (lists.iter().enumerate()).find_map(|(n, list)| {
        let has = list.has_keys(window)?;
        Some((n, has, list.lit().map(|user| user.id)))
    });
    for (list, people) in lists.iter_mut().zip(now) {
        list.show(people);
    }
    let Some((n, held, user)) = held else {
        return;
    };
    let place = user.and_then(|user| {
        let mut lists = lists.iter().enumerate();
        lists.find_map(|(n, list)| Some((n, list.place_of(user)?)))
    });
    let Some((n, at)) = place else {
        if !lists[n].grid.enter(window, cx) {
            window.focus(page, cx);
        }
        return;
    };
    let list = &mut lists[n];
    list.grid.light(at);
    match held {
        Has::Button(does) if !list.button(does).is_focused(window) => {
            window.focus(&list.button(does).clone(), cx)
        }
        Has::Row if !list.grid.has_keys(window) => drop(list.grid.enter(window, cx)),
        _ => {}
    }
}
