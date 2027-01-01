//! Where in the chat the things lie that open beside it. Each says it as it's drawn; what isn't
//! drawn any more when its messages are drawn anew, as it was scrolled away or went, isn't there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Hsla, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _,
    canvas, div, px,
};
use yapp_client_core::panels::PanelKey;
use yapp_domain::{AttachmentId, DocId};

use super::along::Pictured;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::theme::Theme;

/// What lies in the chat.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Card {
    /// The way to an agent's job, in this row: more than one may lead there.
    Job(PanelKey, i64),
    /// What leads to a page of Docs, in this row.
    Doc(DocId, i64),
    /// The line under a message that has a thread, by the message's row.
    Thread(i64),
    /// A picture in these messages: the open thread may have it too.
    Picture(AttachmentId, ComposeTarget),
}

/// Draws what's on a card once more, for the way. None of it can be pressed.
pub(crate) type Draws = Rc<dyn Fn() -> AnyElement>;

/// How a card looks as it sets off, and as it comes back.
#[derive(Clone)]
pub(crate) struct Face {
    pub fill: Hsla,
    pub round: Pixels,
    /// The picture on it that comes along to the page.
    pub picture: Option<Pictured>,
    /// What else is on it, as large as the card.
    pub draws: Option<Draws>,
}

/// One line of words, so far from the card's left edge.
pub(crate) struct Line {
    pub glyph: Option<Icon>,
    pub words: SharedString,
    pub left: Pixels,
    /// What's between the two and doesn't come along, such as faces.
    pub between: Pixels,
    pub size: Pixels,
}

impl Line {
    pub(crate) fn draws(self, t: &Theme) -> Draws {
        let (text, soft) = (t.colors.text, t.colors.soft);
        Rc::new(move || {
            div()
                .size_full()
                .pl(self.left)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .text_size(self.size)
                .text_color(text)
                .whitespace_nowrap()
                .children(self.glyph.map(|glyph| icon(glyph, 14.0, soft)))
                .child(div().pl(self.between).child(self.words.clone()))
                .into_any_element()
        })
    }
}

/// How what's left of a card in the chat is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Left {
    /// It lies there itself.
    All,
    /// It's open: only its outline, with how much is seen of the words that say so.
    Outline(f32),
}

#[derive(Clone)]
pub(crate) struct Lies {
    /// What of it can be seen.
    pub at: Bounds<Pixels>,
    /// All of it, as far as it's under something too.
    pub whole: Bounds<Pixels>,
    pub face: Face,
}

#[derive(Clone, Default)]
pub(crate) struct Cards(Rc<RefCell<HashMap<Card, (ComposeTarget, Lies)>>>);

impl Cards {
    /// The messages of `pane` are drawn anew.
    pub(crate) fn begin(&self, pane: ComposeTarget) {
        self.0.borrow_mut().retain(|_, (of, _)| *of != pane);
    }

    pub(super) fn find(&self, card: &Card) -> Option<Lies> {
        self.0.borrow().get(card).map(|(_, lies)| lies.clone())
    }

    pub(super) fn is_seen(&self, card: &Card) -> bool {
        self.0.borrow().contains_key(card)
    }

    /// A card that nobody draws.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) fn put(&self, card: Card, pane: ComposeTarget, at: Bounds<Pixels>, face: Face) {
        self.0.borrow_mut().insert(
            card,
            (
                pane,
                Lies {
                    at,
                    whole: at,
                    face,
                },
            ),
        );
    }

    /// The last child of `card`, which is `relative` and has a line of one point round it.
    pub(crate) fn lies(
        &self,
        pane: ComposeTarget,
        card: Card,
        face: Face,
    ) -> impl IntoElement + use<> {
        let cards = self.0.clone();
        let tell = move |whole: Bounds<Pixels>, window: &mut gpui::Window, _: &mut gpui::App| {
            let at = whole.intersect(&window.content_mask().bounds);
            if at.size.width > px(0.0) && at.size.height > px(0.0) {
                cards
                    .borrow_mut()
                    .insert(card, (pane, Lies { at, whole, face }));
            }
        };
        canvas(tell, |_, _, _, _| {}).absolute().inset(px(-1.0))
    }
}
