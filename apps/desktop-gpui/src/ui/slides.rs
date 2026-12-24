//! What a screen reader can do with a slider: move it a step, or set it to a number.
//! Without it, a slider only says where it is.

use std::rc::Rc;

use gpui::accesskit::ActionData;
use gpui::{
    AccessibleAction, Context, Div, Stateful, StatefulInteractiveElement as _, WeakEntity, Window,
};

/// Where a slider is asked to go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Slide {
    Less,
    More,
    /// To this, on the scale its `aria_numeric_value` is on. Any number: the slider keeps
    /// it within its ends.
    To(f64),
}

impl Slide {
    /// What `action` asks for, with the value that came with it: a number, or text that
    /// is one.
    fn asked(action: AccessibleAction, data: Option<&ActionData>) -> Option<Slide> {
        let number = match (action, data) {
            (AccessibleAction::Increment, _) => return Some(Slide::More),
            (AccessibleAction::Decrement, _) => return Some(Slide::Less),
            (AccessibleAction::SetValue, Some(ActionData::NumericValue(number))) => *number,
            (AccessibleAction::SetValue, Some(ActionData::Value(text))) => {
                text.trim().parse().ok()?
            }
            _ => return None,
        };
        number.is_finite().then_some(Slide::To(number))
    }
}

/// `slider` goes where a screen reader asks; `go` takes it there.
pub fn slides<V: 'static>(
    slider: Stateful<Div>,
    go: impl Fn(&mut V, Slide, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let owner: WeakEntity<V> = cx.weak_entity();
    let go = Rc::new(go);
    [
        AccessibleAction::Increment,
        AccessibleAction::Decrement,
        AccessibleAction::SetValue,
    ]
    .into_iter()
    .fold(slider, |slider, action| {
        let (owner, go) = (owner.clone(), go.clone());
        slider.on_a11y_action(action, move |data, window, cx| {
            if let Some(slide) = Slide::asked(action, data) {
                // Gone means what it's on closed meanwhile: nothing to do.
                let _ = owner.update(cx, |this, cx| go(this, slide, window, cx));
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_and_a_number_are_understood_and_nothing_else() {
        let asked = |action, data: Option<ActionData>| Slide::asked(action, data.as_ref());
        let set = AccessibleAction::SetValue;
        assert_eq!(asked(AccessibleAction::Increment, None), Some(Slide::More));
        assert_eq!(asked(AccessibleAction::Decrement, None), Some(Slide::Less));
        let number = |n| Some(ActionData::NumericValue(n));
        assert_eq!(asked(set, number(-32.5)), Some(Slide::To(-32.5)));
        let text = |t: &str| Some(ActionData::Value(t.into()));
        assert_eq!(asked(set, text(" -32 ")), Some(Slide::To(-32.0)));
        for nothing in [None, text("loud"), text("NaN"), number(f64::INFINITY)] {
            assert_eq!(asked(set, nothing), None);
        }
        assert_eq!(asked(AccessibleAction::Click, None), None);
    }
}
