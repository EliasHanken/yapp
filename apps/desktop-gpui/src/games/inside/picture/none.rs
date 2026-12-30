//! Where no other program's picture can be shown in ours, so every game has its own window. A
//! test makes believe that it can, and names the keys itself.

use gpui::{AnyElement, App, Hsla, IntoElement as _, Window, div};
use yapp_client_core::game_inside::PictureId;
#[cfg(test)]
use yapp_client_core::game_inside::Press;

use super::super::hands::Struck;

/// Set in a test, as if this were a Mac where it can.
#[cfg(test)]
pub(in crate::games) struct CanBe;

#[cfg(test)]
impl gpui::Global for CanBe {}

pub(in crate::games) fn can_be(_cx: &App) -> bool {
    #[cfg(test)]
    return _cx.has_global::<CanBe>();
    #[cfg(not(test))]
    false
}

pub(super) struct Picture {
    #[cfg(test)]
    pub shows: Option<PictureId>,
}

impl Picture {
    pub fn new(_: &mut Window, _: &mut App) -> Option<Picture> {
        #[cfg(test)]
        return Some(Picture { shows: None });
        #[cfg(not(test))]
        None
    }

    pub fn show(&mut self, _picture: Option<PictureId>) {
        #[cfg(test)]
        {
            self.shows = _picture;
        }
    }

    pub fn draw(&self, _: Hsla, _: &mut App) -> AnyElement {
        div().into_any_element()
    }
}

#[cfg(not(test))]
pub(super) fn struck(_up: bool) -> Option<Struck> {
    None
}

#[cfg(not(test))]
pub(super) fn struck_modifier(_: gpui::Modifiers) -> Option<Struck> {
    None
}

#[cfg(test)]
pub(in crate::games::inside) use pretended::{repeats, strikes};
#[cfg(test)]
pub(super) use pretended::{struck, struck_modifier};

#[cfg(test)]
mod pretended {
    use std::cell::RefCell;

    use yapp_client_core::game_inside::Held;

    use super::{Press, Struck};

    thread_local! {
        static NEXT: RefCell<Option<Struck>> = const { RefCell::new(None) };
    }

    /// The system's own word of the next key: its number and what it types.
    pub(in crate::games::inside) fn strikes(code: u16, text: &str, command: bool) {
        NEXT.set(Some(Struck {
            press: Press::Down,
            code,
            text: text.into(),
            plain: text.into(),
            held: Held::default(),
            command,
        }));
    }

    /// The system's own word is that it's held.
    pub(in crate::games::inside) fn repeats(code: u16) {
        strikes(code, "", false);
        NEXT.with_borrow_mut(|next| next.as_mut().expect("a key").press = Press::Again);
    }

    pub(in crate::games::inside) fn struck(up: bool) -> Option<Struck> {
        let struck = NEXT.with_borrow(Clone::clone)?;
        let press = if up { Press::Up } else { struck.press };
        Some(Struck { press, ..struck })
    }

    pub(in crate::games::inside) fn struck_modifier(held: gpui::Modifiers) -> Option<Struck> {
        let code = match held.platform {
            true => 55,
            false => 56,
        };
        Some(Struck {
            press: Press::Down,
            code,
            text: String::new(),
            plain: String::new(),
            held: super::super::super::hands::held(held, gpui::Capslock::default()),
            command: held.platform,
        })
    }
}
