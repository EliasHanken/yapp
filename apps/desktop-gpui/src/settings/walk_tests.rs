//! Every page of Settings with the keys only, as [`crate::reach_tests`] has the dialogs.

use gpui::{Focusable as _, TestAppContext};

use super::SettingsTab;
use super::tests::{ALL_TABS, everything_on, panel};
use crate::reach_tests::wrongs;

#[gpui::test]
fn every_page_can_be_walked(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    let mut wrong = Vec::new();
    for tab in ALL_TABS {
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.select_tab(tab, cx);
                p.voice.show_advanced();
            })
        });
        everything_on(&view, cx, &rt, &client);
        cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        wrong.extend(wrongs(cx).iter().map(|w| format!("{tab:?}: {w}")));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
