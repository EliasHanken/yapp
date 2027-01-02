//! Every page of Settings with the keys only, as [`crate::reach_tests`] has the dialogs.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Focusable as _, TestAppContext};

use super::tests::{ALL_TABS, everything_on, panel, show_a_secret};
use super::{SettingsEvent, SettingsTab};
use crate::at_rest;
use crate::paged::Paged as _;
use crate::paged::leaving::testing::escape_from_each_field;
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

#[gpui::test]
fn escape_in_any_field_closes_the_window(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    let closed = Rc::new(Cell::new(0));
    let count = closed.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
            if matches!(event, SettingsEvent::Dismiss) {
                count.set(count.get() + 1);
            }
        })
        .detach();
    });
    let mut kept = Vec::new();
    for tab in ALL_TABS {
        view.update(cx, |p, cx| p.select_tab(tab, cx));
        everything_on(&view, cx, &rt, &client);
        cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        let (fields, stay) = escape_from_each_field(cx, &closed);
        assert!(
            fields.len() > usize::from(tab == SettingsTab::Profile),
            "{tab:?}: {fields:?}"
        );
        kept.extend(stay.iter().map(|name| format!("{tab:?}: {name}")));
    }
    assert!(kept.is_empty(), "{kept:#?}");
}

/// The page inside Developer, with a secret on it to copy.
#[gpui::test]
fn the_page_of_an_app_can_be_walked(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Developer);
    everything_on(&view, cx, &rt, &client);
    view.update(cx, show_a_secret);
    cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
    let inside = view.read_with(cx, |p, cx| p.inner_page(cx));
    assert!(inside.is_some());
    assert_eq!(wrongs(cx), Vec::<String>::new());
}

#[gpui::test]
fn every_page_rests(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    at_rest::watch(&view, cx);
    let mut wrong = Vec::new();
    for tab in ALL_TABS {
        view.update(cx, |p, cx| p.select_tab(tab, cx));
        everything_on(&view, cx, &rt, &client);
        wrong.extend(at_rest::wrongs(cx, &format!("Settings, {tab:?}"), &[]));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
