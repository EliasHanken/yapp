//! Whether what others share gets quieter while people talk
//! ([`yapp_client_core::ClientHandle::quieter_shares`]). It's in the menu of a share you
//! watch too (`crate::share_volume`).

use gpui::{AnyElement, Context};

use super::super::SettingsPanel;
use super::super::check::Check;
use super::super::find::QUIETER;

const DETAIL: &str = "The sound of a screen someone shares steps back while anyone you hear \
     talks, and comes back when they stop. Only for you.";

impl SettingsPanel {
    pub(super) fn render_quieter(&self, cx: &mut Context<Self>) -> AnyElement {
        self.check_row(
            Check {
                id: "voice-quieter-shares",
                label: QUIETER,
                detail: DETAIL,
                checked: self.client.quieter_shares(),
                enabled: true,
            },
            |this, on, cx| {
                // Kept and applied at once; the redraw also comes with the event.
                this.client.set_quieter_shares(on);
                cx.notify();
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable as _, TestAppContext};

    use super::*;
    use crate::a11y_tree::tree;
    use crate::reach_tests::press;
    use crate::settings::SettingsTab;
    use crate::settings::tests::{everything_on, panel};

    #[gpui::test]
    fn its_on_until_you_turn_it_off_with_the_keys(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Voice);
        everything_on(&view, cx, &rt, &client);
        let is_on = |cx: &mut gpui::VisualTestContext| {
            let tree = tree(cx);
            let boxes = tree.with_role("CheckBox").into_iter();
            let mut its =
                boxes.filter(|n| n.label.as_ref().is_some_and(|l| l.starts_with(QUIETER)));
            its.next().expect("its row").toggled.clone()
        };
        assert_eq!(is_on(cx).as_deref(), Some("True"));
        cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        let on_it = |cx: &mut gpui::VisualTestContext| {
            let tree = tree(cx);
            let mut focused = tree
                .nodes
                .iter()
                .filter(|n| Some(&n.key) == tree.focus.as_ref());
            let label = focused.next().and_then(|n| n.label.clone());
            label.is_some_and(|label| label.starts_with(QUIETER))
        };
        let tabs = (0..60).take_while(|_| {
            cx.simulate_keystrokes("tab");
            !on_it(cx)
        });
        assert!(tabs.count() < 60, "Tab never reached it");
        press(cx, "space");
        cx.run_until_parked();
        assert!(!client.quieter_shares());
        assert_eq!(is_on(cx).as_deref(), Some("False"));
    }
}
