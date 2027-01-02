//! The opened picture's right-click menu: what's in it, and that it and the viewer under it
//! don't take each other's presses and keys.

use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px};

use super::*;
use crate::composer::ComposeTarget;
use crate::image_zoom::Zoom;

/// The zoom's rows, then the file's.
const PICTURE_ROWS: [&str; 6] = [
    "Zoom in",
    "Zoom out",
    "Copy image",
    "Save…",
    "Show in folder",
    "Open in default app",
];

/// General with `pictures`, one a message from Mira, and those here.
pub(super) fn with_pictures<'a>(
    cx: &'a mut TestAppContext,
    pictures: &[&str],
) -> (Opened<'a>, Vec<MessageDto>) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let messages: Vec<_> = (1..)
        .zip(pictures)
        .map(|(n, name)| {
            let mut m = message(channel, n, &person("Mira"), "look");
            m.attachments = vec![image(name)];
            m
        })
        .collect();
    let mut o = open(cx, vec![home], messages.clone());
    let files: Vec<_> = messages.iter().map(|m| m.attachments[0].id).collect();
    // The look for them ends first, or it would say that they couldn't be fetched.
    assert!(o.until(|s| !(s.local_files.values()).any(|f| matches!(f, LocalFile::Loading))));
    o.shell(|s, window, cx| {
        for file in files {
            let here = LocalFile::Ready("/nowhere/picture.png".into());
            s.local_files.insert(file, here);
        }
        s.focus_composer(window, cx);
    });
    (o, messages)
}

/// Beside the picture, on the backdrop.
const BACKDROP: Point<Pixels> = point(px(90.0), px(100.0));

fn right_click(o: &mut Opened<'_>, at: Point<Pixels>) {
    let none = Modifiers::none();
    o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    o.cx.run_until_parked();
}

/// The open menu's rows, none without one.
fn rows(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("MenuItem").into_iter();
    rows.filter_map(|r| r.label.clone()).collect()
}

/// Those of them that can be chosen now: the keys skip the rest.
fn choosable(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("MenuItem").into_iter();
    rows.filter(|r| r.accepts("Click"))
        .filter_map(|r| r.label.clone())
        .collect()
}

fn viewer_is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.image_viewer.is_some())
}

/// Go down the open menu to `row`, and choose it.
fn choose(o: &mut Opened<'_>, row: &str) {
    let down = (choosable(o).iter()).position(|r| r == row);
    let down = down.unwrap_or_else(|| panic!("{row} in {:?}", choosable(o)));
    for _ in 0..=down {
        o.cx.simulate_keystrokes("down");
    }
    o.cx.simulate_keystrokes("enter");
    o.cx.run_until_parked();
}

#[gpui::test]
fn a_right_click_offers_what_the_buttons_do_and_what_its_message_does(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    right_click(&mut o, BACKDROP);
    let mut all = PICTURE_ROWS.to_vec();
    all.extend(["Reply", "Go to the message", "Close"]);
    assert_eq!(rows(&mut o), all);
}

#[gpui::test]
fn the_press_that_closes_the_menu_leaves_the_viewer_open(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    right_click(&mut o, BACKDROP);
    assert!(viewer_is_open(&mut o), "a right-click isn't a click");
    let elsewhere = point(px(90.0), px(700.0));
    o.cx.simulate_click(elsewhere, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(rows(&mut o), [""; 0]);
    assert!(viewer_is_open(&mut o));
    o.cx.simulate_click(elsewhere, Modifiers::none());
    o.cx.run_until_parked();
    assert!(!viewer_is_open(&mut o), "the next one closes it");
}

#[gpui::test]
fn a_second_right_click_moves_the_menu(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    right_click(&mut o, point(px(90.0), px(700.0)));
    right_click(&mut o, BACKDROP);
    assert_eq!(o.shell(|s, _, _| s.picture_menu.point()), Some(BACKDROP));
    assert!(viewer_is_open(&mut o));
}

#[gpui::test]
fn escape_closes_the_menu_then_the_viewer(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    o.cx.simulate_keystrokes("shift-f10");
    assert!(!rows(&mut o).is_empty(), "the keyboard's way in");
    o.cx.simulate_keystrokes("escape");
    assert_eq!(rows(&mut o), [""; 0]);
    assert!(viewer_is_open(&mut o));
    let back = o.shell(|s, window, _| {
        let viewer = s.image_viewer.as_ref().expect("open");
        viewer.focus.is_focused(window)
    });
    assert!(back, "the viewer has the keys again");
    o.cx.simulate_keystrokes("escape");
    assert!(!viewer_is_open(&mut o));
}

/// They'd zoom and step behind it.
#[gpui::test]
fn the_viewers_keys_wait_while_the_menu_is_open(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png", "dog.png"]);
    view_newest(&mut o, &messages);
    o.cx.simulate_keystrokes("shift-f10");
    o.cx.simulate_keystrokes("+ left");
    assert!(shows(&mut o, "dog.png"));
    let zoom = o.shell(|s, _, _| s.image_viewer.as_ref().map(|v| v.zoom));
    assert!(zoom == Some(Zoom::FIT));
    assert!(!rows(&mut o).is_empty());
}

#[gpui::test]
fn close_in_the_menu_closes_the_viewer_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Close");
    assert!(!viewer_is_open(&mut o));
    let writing = o.shell(|s, window, cx| {
        let input = &s
            .composer(ComposeTarget::Channel)
            .expect("a composer")
            .input;
        gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
    });
    assert!(writing, "where they were before it opened");
}

/// The one shown, not the one it opened at.
#[gpui::test]
fn reply_answers_the_message_of_the_picture_stepped_to(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png", "dog.png"]);
    view_newest(&mut o, &messages);
    step(&mut o, "left");
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Reply");
    assert!(!viewer_is_open(&mut o), "to write it");
    let goes = o.shell(|s, _, _| s.goes(ComposeTarget::Channel));
    assert_eq!(goes.reply_to, Some(messages[0].id));
}

/// Its row was never on screen.
#[gpui::test]
fn it_goes_to_the_message_of_a_picture_far_up(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(1..=600, &[2, 600], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    step(&mut o, "left");
    assert!(shows(&mut o, "2.png"));
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Go to the message");
    assert!(!viewer_is_open(&mut o));
    let id = messages[1].id;
    let shown = o.shell(|s, _, _| {
        let held = s.client.message(id).unwrap().expect("held");
        s.found_row() == Some(held.local_id)
    });
    assert!(shown, "lit where it is");
}

#[gpui::test]
fn a_reply_to_a_picture_in_a_thread_is_written_there(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let root = message(channel, 1, &person("Mira"), "look");
    let mut answer = message(channel, 2, &person("Mira"), "here");
    answer.seq = None;
    answer.thread_root = Some(root.id);
    answer.thread_seq = Some(crate::shell_fixture::seq(1));
    answer.attachments = vec![image("cat.png")];
    let (file, id) = (answer.attachments[0].clone(), answer.id);
    let mut o = open(cx, vec![home], vec![root.clone(), answer]);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let root = s.client.message(root.id).unwrap().expect("held");
        s.open_thread(&root, window, cx);
    });
    o.shell(|s, window, cx| s.open_image_viewer(file, window, cx));
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Reply");
    let goes = o.shell(|s, _, _| {
        (
            s.goes(ComposeTarget::Thread),
            s.goes(ComposeTarget::Channel),
        )
    });
    assert_eq!(goes.0.reply_to, Some(id));
    assert_eq!(goes.1.reply_to, None);
}

#[gpui::test]
fn one_seen_by_itself_has_no_rows_for_a_message(cx: &mut TestAppContext) {
    let (mut o, _) = with_pictures(cx, &["cat.png"]);
    let mut sticker = image("wave.png");
    sticker.sticker = true;
    let here = LocalFile::Ready("/nowhere/wave.png".into());
    o.shell(|s, window, cx| {
        s.local_files.insert(sticker.id, here);
        s.open_image_viewer(sticker, window, cx)
    });
    right_click(&mut o, BACKDROP);
    let mut all = PICTURE_ROWS.to_vec();
    all.push("Close");
    assert_eq!(rows(&mut o), all);
}

/// Someone took it back while you looked at its picture.
#[gpui::test]
fn a_deleted_message_isnt_offered(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    let mut gone = messages[0].clone();
    (gone.deleted, gone.rev) = (true, 1);
    let deleted = o.cache.apply_messages(vec![gone]);
    o.rt.block_on(deleted).expect("deleted");
    right_click(&mut o, BACKDROP);
    let rows = rows(&mut o);
    assert!(rows.contains(&"Close".to_owned()));
    assert!(!rows.contains(&"Reply".to_owned()), "{rows:?}");
}

#[gpui::test]
fn one_that_didnt_load_offers_to_try_again_first(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    let id = messages[0].attachments[0].id;
    o.shell(|s, _, _| s.local_files.insert(id, LocalFile::Failed));
    view_newest(&mut o, &messages);
    right_click(&mut o, BACKDROP);
    let offered = rows(&mut o);
    assert_eq!(offered[..2], ["Try again", "Save…"]);
    choose(&mut o, "Try again");
    let trying = o.shell(|s, _, _| matches!(s.local_files.get(&id), Some(LocalFile::Loading)));
    assert!(trying);
    assert!(viewer_is_open(&mut o));
}

#[gpui::test]
fn copy_works_by_its_key_and_from_the_menu(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("cat.png");
    std::fs::write(&path, b"a picture").unwrap();
    let id = messages[0].attachments[0].id;
    o.shell(|s, _, _| s.local_files.insert(id, LocalFile::Ready(path)));
    view_newest(&mut o, &messages);
    let copied = |o: &mut Opened<'_>| {
        o.cx.run_until_parked();
        let held = o.cx.read_from_clipboard();
        o.cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        let mut held = held.into_iter().flat_map(|c| c.into_entries());
        held.any(|e| matches!(e, gpui::ClipboardEntry::Image(i) if i.bytes == b"a picture"))
    };
    o.cx.simulate_keystrokes("cmd-c");
    assert!(copied(&mut o), "by its key");
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Copy image");
    assert!(copied(&mut o), "from the menu");
    assert!(viewer_is_open(&mut o));
}

#[gpui::test]
fn the_menu_zooms_as_the_keys_do(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    o.cx.simulate_keystrokes("+");
    let once = zoom(&mut o).scale();
    o.cx.simulate_keystrokes("0");
    right_click(&mut o, BACKDROP);
    choose(&mut o, "Zoom in");
    assert_eq!(zoom(&mut o).scale(), once);
    o.cx.simulate_keystrokes("shift-f10");
    choose(&mut o, "Zoom out");
    assert!(zoom(&mut o).is_fitted());
    assert!(viewer_is_open(&mut o));
}

/// They stay where they are, as the buttons do.
#[gpui::test]
fn a_zoom_with_nowhere_to_go_cant_be_chosen(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    view_newest(&mut o, &messages);
    let zooms = |o: &mut Opened<'_>| {
        o.cx.simulate_keystrokes("shift-f10");
        let all = rows(o);
        for row in ["Zoom in", "Zoom out"] {
            assert!(all.contains(&row.to_owned()), "{row} in {all:?}");
        }
        let can = choosable(o);
        o.cx.simulate_keystrokes("escape");
        ["Zoom in", "Zoom out"].map(|row| can.contains(&row.to_owned()))
    };
    assert_eq!(zooms(&mut o), [true, false], "fitted");
    o.cx.simulate_keystrokes("+");
    assert_eq!(zooms(&mut o), [true, true]);
    o.hold("+", 20);
    assert_eq!(zooms(&mut o), [false, true], "at its largest");
}

#[gpui::test]
fn a_picture_that_doesnt_say_its_size_has_no_zoom_rows(cx: &mut TestAppContext) {
    let (mut o, _) = with_pictures(cx, &["cat.png"]);
    let mut unsized_image = image("unknown.png");
    unsized_image.image = None;
    let here = LocalFile::Ready("/nowhere/unknown.png".into());
    o.shell(|s, window, cx| {
        s.local_files.insert(unsized_image.id, here);
        s.open_image_viewer(unsized_image, window, cx)
    });
    right_click(&mut o, BACKDROP);
    assert_eq!(rows(&mut o)[0], "Copy image");
}
