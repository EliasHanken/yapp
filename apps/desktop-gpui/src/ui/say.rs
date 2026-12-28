//! What a screen reader says by itself, without anyone being on it: the systems read out
//! what's marked `live` when it appears and when its words change. GPUI has no word for
//! that; AccessKit's is set here.
//!
//! - [`politely`]: once it's done with what it's saying: that something happened.
//! - [`at_once`]: over what it's saying: why something didn't work.
//! - [`quiet`]: for a button in one of those, which would be said along with the words.
//! - [`line`]: words for a screen reader alone, for what is on the screen in another shape.

use gpui::accesskit::{Live, Node};
use gpui::{
    Div, ElementId, InteractiveElement as _, IntoElement, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

/// `element`, named `words`, which are said when there's time for it. It needs a role. What
/// shows the same words twice in a row is said twice only if its id is another.
pub fn politely(element: Stateful<Div>, words: impl Into<SharedString>) -> Stateful<Div> {
    heard(element, words.into(), Live::Polite)
}

/// `element`, named `words`, which are said at once. As [`politely`] otherwise.
pub fn at_once(element: Stateful<Div>, words: impl Into<SharedString>) -> Stateful<Div> {
    heard(element, words.into(), Live::Assertive)
}

/// `button`, which is in something said ([`politely`], [`at_once`]) and isn't said with it:
/// the systems say all that has a name in there, a button before the words it goes with.
pub fn quiet(button: Stateful<Div>) -> Stateful<Div> {
    button.a11y_synthetic_children(|b| speaks(b.parent_node(), Live::Off))
}

/// `words` said, and nothing drawn. `nth`: another for each time, so that the same words are
/// said again.
pub(crate) fn line(nth: usize, words: SharedString, live: Live) -> impl IntoElement {
    div()
        .id(ElementId::NamedInteger("said".into(), nth as u64))
        .role(Role::Label)
        .absolute()
        .size(px(1.0))
        .a11y_synthetic_children(move |b| {
            // A label's words are its value, on every system.
            b.parent_node().set_value(words.as_str());
            speaks(b.parent_node(), live);
        })
}

fn heard(element: Stateful<Div>, words: SharedString, live: Live) -> Stateful<Div> {
    element
        .aria_label(words.clone())
        .a11y_synthetic_children(move |b| {
            // On macOS what's said is a node's value, never its name. Elsewhere it would be
            // read a second time.
            if cfg!(target_os = "macos") {
                b.parent_node().set_value(words.as_str());
            }
            speaks(b.parent_node(), live);
        })
}

fn speaks(node: &mut Node, live: Live) {
    node.set_live(live);
    // GPUI's dump of the tree leaves `live` out: this is how tests see it (`a11y_tree`).
    #[cfg(test)]
    node.set_role_description(format!("{}{live:?}", crate::a11y_tree::LIVE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_speaks_is_live_for_the_system_too() {
        for live in [Live::Polite, Live::Assertive] {
            let mut node = Node::new(Role::Status);
            speaks(&mut node, live);
            assert_eq!(node.live(), Some(live));
        }
    }
}
