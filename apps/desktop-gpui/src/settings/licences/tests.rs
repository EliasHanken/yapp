use std::sync::{Arc, Weak};

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::*;
use crate::a11y_tree;
use crate::paged::Paged as _;
use crate::reach_tests::press;
use crate::settings::SettingsTab;
use crate::settings::tests::panel;

/// Settings with the page open and everything unpacked.
fn opened(cx: &mut TestAppContext) -> (Entity<SettingsPanel>, &mut VisualTestContext, impl Sized) {
    let (view, cx, rt, _client) = panel(cx, SettingsTab::About);
    view.update(cx, |p, cx| p.open_licences(cx));
    cx.run_until_parked();
    (view, cx, rt)
}

fn page(view: &Entity<SettingsPanel>, cx: &mut VisualTestContext) -> Entity<LicencesPage> {
    view.read_with(cx, |p, _| p.licences.page().cloned())
        .expect("it's open")
}

/// What the rows that are drawn say.
fn rows(cx: &mut VisualTestContext) -> Vec<String> {
    let tree = a11y_tree::tree(cx);
    let rows = tree.with_role("ListItem").into_iter();
    rows.filter_map(|row| row.label.clone()).collect()
}

fn type_in(view: &Entity<SettingsPanel>, words: &str, cx: &mut VisualTestContext) {
    let find = page(view, cx).read_with(cx, |page, _| page.find.clone());
    find.update(cx, |find, cx| find.set_text(words.to_owned(), cx));
    cx.run_until_parked();
}

fn read(view: &Entity<SettingsPanel>, name: &str, cx: &mut VisualTestContext) {
    type_in(view, name, cx);
    page(view, cx).update(cx, |page, cx| {
        let listed = |row: &usize| page.listed(*row).is_some_and(|l| l.thing.name == name);
        let row = (0..page.shown.len()).find(listed).expect("it's listed");
        page.read_on(row, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn yapp_is_first_and_only_whats_in_sight_is_drawn(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    let all = page(&view, cx).read_with(cx, |page, _| page.shown.len());
    assert!(all > 400, "{all}");
    let drawn = rows(cx);
    assert_eq!(drawn[0], "YAPP. By The YAPP contributors. AGPL-3.0-only");
    assert!(drawn.len() < 40, "{} rows drawn", drawn.len());
    a11y_tree::tree(cx).explains(&[OURS]);
}

#[gpui::test]
fn the_search_finds_by_name_maker_and_licence(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    type_in(&view, "ffmpeg", cx);
    assert!(rows(cx)[0].starts_with("FFmpeg 8.0"), "{:?}", rows(cx));
    type_in(&view, "xiph", cx);
    assert!(!rows(cx).is_empty());
    for licence in ["MPL", "LGPL"] {
        type_in(&view, licence, cx);
        let found = rows(cx);
        assert!(found[0].contains(licence), "{licence}: {found:?}");
        // All under it stand before what only has the letters in its name.
        let under: Vec<bool> = found
            .iter()
            .map(|row| row.contains(&format!("{licence}-")))
            .collect();
        assert!(under.is_sorted_by(|a, b| a >= b), "{licence}: {found:?}");
    }
    type_in(&view, "no such thing", cx);
    assert_eq!(rows(cx), Vec::<String>::new());
    a11y_tree::tree(cx).explains(&[NONE_FOUND]);
}

#[gpui::test]
fn it_goes_by_keyboard(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    let licences = page(&view, cx);
    cx.update(|window, cx| {
        let find = licences.read(cx).find.focus_handle(cx);
        window.focus(&find, cx);
    });
    let at = |cx: &mut VisualTestContext| licences.read_with(cx, |page, _| page.at);
    let in_list = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| licences.read(cx).rows.is_focused(window))
    };
    cx.simulate_keystrokes("down");
    assert!(in_list(cx));
    cx.simulate_keystrokes("down down");
    assert_eq!(at(cx), 2);
    cx.simulate_keystrokes("end");
    let last = licences.read_with(cx, |page, _| page.shown.len() - 1);
    assert_eq!(at(cx), last);
    let name = licences.read_with(cx, |page, _| page.listed(last).unwrap().says());
    assert!(rows(cx).contains(&name), "the last row is in sight");

    cx.simulate_keystrokes("enter");
    let open = licences.read_with(cx, |page, _| page.reading_name());
    assert!(open.is_some_and(|open| name.starts_with(open.as_ref())));
    // Back is to the list, on that row, and then to About, on the button.
    view.update(cx, |p, cx| p.go_back(cx));
    cx.run_until_parked();
    assert!(in_list(cx) && at(cx) == last);
    assert!(rows(cx).contains(&name), "the list is as it was left");
    view.update(cx, |p, cx| p.go_back(cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |p, _| p.licences.page().is_none()));
    assert!(cx.update(|window, cx| view.read(cx).licences.button.is_focused(window)));

    // Up from the first is the field again.
    press(cx, "enter");
    let licences = page(&view, cx);
    cx.update(|window, cx| {
        let rows = licences.read(cx).rows.clone();
        window.focus(&rows, cx);
    });
    cx.simulate_keystrokes("up");
    let in_field = |window: &mut Window, cx: &mut App| {
        licences.read(cx).find.focus_handle(cx).is_focused(window)
    };
    assert!(cx.update(in_field));
}

#[gpui::test]
fn a_thing_says_all_there_is_to_know(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    read(&view, "FFmpeg", cx);
    let tree = a11y_tree::tree(cx);
    assert!(tree.has("Heading", "FFmpeg"));
    assert!(tree.has("Note", "Licence: LGPL-2.1-or-later"));
    assert!(tree.has("List", "Build YAPP with a changed one"));
    let links = tree.with_role("Button").into_iter();
    let links: Vec<&str> = links.filter_map(|link| link.label.as_deref()).collect();
    let source = "Source: chromium.googlesource.com/chromium/third_party/ffmpeg.git/+/ad41607c";
    assert!(
        links.iter().any(|link| link.starts_with(source)),
        "{links:?}"
    );
    assert!(links.iter().any(|link| link.contains("livekit/rust-sdks")));

    view.update(cx, |p, cx| p.go_back(cx));
    read(&view, "libjpeg-turbo", cx);
    a11y_tree::tree(cx).explains(&[
        "In WebRTC. This software is based in part on the work of the Independent JPEG Group.",
    ]);
}

#[gpui::test]
fn a_long_text_can_be_read_to_its_end(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    read(&view, YAPP, cx);
    let parts = |cx: &mut VisualTestContext| {
        let tree = a11y_tree::tree(cx);
        let parts = tree.with_role("Paragraph").into_iter();
        parts
            .filter_map(|part| part.label.clone())
            .collect::<Vec<String>>()
    };
    let first = parts(cx);
    assert!(
        first
            .iter()
            .any(|p| p.contains("GNU AFFERO GENERAL PUBLIC LICENSE"))
    );
    assert!(first.len() < 60, "{} parts drawn", first.len());
    cx.simulate_keystrokes("end");
    let last = parts(cx);
    assert!(
        last.iter()
            .any(|p| p.contains("limitations under the License")),
        "{last:?}"
    );
    assert!(last.len() < 60, "{} parts drawn", last.len());
}

#[gpui::test]
fn the_texts_go_with_the_page(cx: &mut TestAppContext) {
    for leave in [
        |p: &mut SettingsPanel, cx: &mut Context<SettingsPanel>| {
            p.go_back(cx);
            p.go_back(cx);
        },
        |p: &mut SettingsPanel, cx: &mut Context<SettingsPanel>| {
            p.select_tab(SettingsTab::Sounds, cx)
        },
    ] {
        let (view, cx, _rt) = opened(cx);
        read(&view, YAPP, cx);
        let text: Weak<str> = page(&view, cx).read_with(cx, |page, _| {
            Arc::downgrade(&page.all.as_ref().unwrap()[0].thing.texts[0])
        });
        assert!(text.upgrade().is_some());
        view.update(cx, leave);
        cx.run_until_parked();
        assert!(text.upgrade().is_none(), "the texts are still there");
    }
}

#[gpui::test]
fn abouts_own_entry_leads_back_to_about(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    read(&view, "FFmpeg", cx);
    view.update(cx, |p, cx| p.go_to(SettingsTab::About, cx));
    cx.run_until_parked();
    assert!(a11y_tree::tree(cx).has("Button", "See all licences"));
}

#[gpui::test]
fn what_was_typed_stays_while_you_read(cx: &mut TestAppContext) {
    let (view, cx, _rt) = opened(cx);
    read(&view, "FFmpeg", cx);
    view.update(cx, |p, cx| p.go_back(cx));
    cx.run_until_parked();
    assert!(
        rows(cx)
            .iter()
            .all(|row| row.to_lowercase().contains("ffmpeg"))
    );
}

#[test]
fn a_licence_is_said_in_words() {
    assert_eq!(in_words("MIT OR Apache-2.0"), "MIT or Apache-2.0");
    assert_eq!(in_words("LicenseRef-public-domain"), "Public domain");
    assert_eq!(in_words("LicenseRef-PortAudio"), "Its own terms");
}
