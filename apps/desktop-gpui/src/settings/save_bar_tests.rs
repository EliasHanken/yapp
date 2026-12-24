//! Profile's save bar comes under what has the keys.

use gpui::{Focusable as _, TestAppContext};

use super::SettingsTab;
use super::tests::{everything_on, panel};
use crate::paged::at_the_edge::AtTheEdge;

#[gpui::test]
fn your_status_stays_in_sight_as_you_write_it(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    everything_on(&view, cx, &rt, &client);
    let (field, page) = view.read_with(cx, |p, cx| {
        let field = p.profile.read(cx).status_field().clone();
        (field, p.frame.scroll.clone())
    });
    AtTheEdge::new(page, cx).writes_in_sight(field);
}

#[gpui::test]
fn a_choice_stays_in_sight_as_you_make_it(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    everything_on(&view, cx, &rt, &client);
    cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
    let page = view.read_with(cx, |p, _| p.frame.scroll.clone());
    AtTheEdge::new(page, cx).turns_in_sight("local-time-toggle");
}
