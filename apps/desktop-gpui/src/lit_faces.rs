//! The rings of whoever is speaking, over the sidebar. In a call someone begins, stops or
//! gets louder many times a second, and the sidebar isn't drawn again for that (it's a
//! cached view, `sections.rs`). As it's drawn it notes where its faces are, and
//! [`FaceLight`], over it, draws the lit ones again there, ring and all.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Bounds, ContentMask, Context, Div, Entity, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, WeakEntity, Window, canvas, div,
};
use yapp_domain::UserId;

use crate::shell::Shell;

#[cfg(test)]
mod tests;

/// A face that lights while its person speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Face {
    /// Under a voice room, where who's in it is listed.
    InRoom(UserId),
    /// In the box of your call (`call_faces.rs`).
    InBox(UserId),
    /// Yours, at the foot of the sidebar (`profile_bar.rs`).
    You,
    /// Not a face, but it changes as often: how long you've been in your call.
    Lasted,
}

/// Where a face was last drawn, and the part of the window it shows in.
#[derive(Clone)]
struct Spot {
    face: Face,
    at: Bounds<Pixels>,
    shows_in: ContentMask<Pixels>,
}

pub(crate) struct LitFaces {
    spots: Rc<RefCell<Vec<Spot>>>,
    pub light: Entity<FaceLight>,
}

impl LitFaces {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        let spots = Rc::<RefCell<Vec<Spot>>>::default();
        let (shell, noted) = (cx.weak_entity(), spots.clone());
        LitFaces {
            spots,
            light: cx.new(|_| FaceLight {
                shell,
                noted,
                #[cfg(test)]
                drawn: 0,
            }),
        }
    }

    /// The sidebar is being drawn again: where its faces were no longer counts.
    pub(crate) fn begin(&self) {
        self.spots.borrow_mut().clear();
    }

    /// How many places are noted, for tests.
    #[cfg(test)]
    pub(crate) fn noted(&self) -> usize {
        self.spots.borrow().len()
    }

    /// Whether `face` was drawn with the sidebar.
    pub(crate) fn has(&self, face: Face) -> bool {
        self.spots.borrow().iter().any(|spot| spot.face == face)
    }

    /// `picture`, noting where it's drawn as `face`'s.
    pub(crate) fn note(&self, face: Face, picture: impl IntoElement) -> Div {
        let spots = self.spots.clone();
        let note = canvas(
            move |at, window, _| {
                let shows_in = window.content_mask();
                spots.borrow_mut().push(Spot { face, at, shows_in });
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .flex_none()
            .child(picture)
            .child(note.absolute().top_0().left_0().size_full())
    }
}

/// Draws the lit faces. Told when who speaks changes, or how loud.
pub(crate) struct FaceLight {
    shell: WeakEntity<Shell>,
    noted: Rc<RefCell<Vec<Spot>>>,
    /// How often it was drawn.
    #[cfg(test)]
    pub(crate) drawn: usize,
}

impl Render for FaceLight {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.drawn += 1;
        }
        let (shell, noted) = (self.shell.clone(), self.noted.clone());
        // The sidebar notes its faces as it's laid out, just before this is.
        canvas(
            move |_, window, cx| {
                let mut lit: Vec<(Spot, AnyElement)> = Vec::new();
                for spot in noted.borrow().iter() {
                    let face = shell.update(cx, |s, cx| s.render_lit_face(spot.face, cx));
                    if let Ok(Some(mut face)) = face {
                        window.with_content_mask(Some(spot.shows_in), |window| {
                            face.prepaint_as_root(spot.at.origin, spot.at.size.into(), window, cx)
                        });
                        lit.push((spot.clone(), face));
                    }
                }
                lit
            },
            |_, lit, window, cx| {
                for (spot, mut face) in lit {
                    window.with_content_mask(Some(spot.shows_in), |window| face.paint(window, cx));
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_0()
    }
}
