//! A picture on its way from the chat to the viewer and back.

use gpui::TestAppContext;

use super::menu::with_pictures;
use super::*;
use crate::beside_chat::tests::SEEN;
use crate::composer::ComposeTarget;
use crate::motion::frames::{a_second, frame};

/// Draws until it's where it goes, and says how many frames that were.
fn until_there(o: &mut Opened<'_>) -> usize {
    let mut frames = 0;
    while o.shell(|s, _, _| s.beside.moves()) {
        frame(o.cx);
        frames += 1;
        assert!(frames < 300, "it never comes to rest");
    }
    frames
}

#[gpui::test]
fn it_grows_from_its_place_in_the_chat_and_goes_back_there(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    let file = messages[0].attachments[0].clone();
    let lies = o.cx.debug_bounds("picture-cat.png").expect("in the chat");
    SEEN.set(None);
    o.shell(|s, window, cx| s.open_image_viewer(file.clone(), window, cx));
    let first = SEEN.get().expect("it's on its way");
    assert!(
        (first.origin.x - lies.origin.x).abs() < px(3.0),
        "{first:?}"
    );
    assert!(
        (first.origin.y - lies.origin.y).abs() < px(3.0),
        "{first:?}"
    );
    assert!(o.shell(|s, _, _| s.beside.has_picture(file.id, ComposeTarget::Channel)));
    assert!(until_there(&mut o) > 5);
    let in_viewer = SEEN.get().unwrap();
    assert!(in_viewer.origin != lies.origin);

    o.cx.simulate_keystrokes("escape");
    assert!(
        o.shell(|s, _, _| s.image_viewer.is_none()),
        "it's closed at once"
    );
    assert!(until_there(&mut o) > 5);
    let last = SEEN.get().unwrap();
    assert!((last.origin.y - lies.origin.y).abs() < px(6.0), "{last:?}");
    assert!(!o.shell(|s, _, _| s.beside.has_picture(file.id, ComposeTarget::Channel)));
}

#[gpui::test]
fn with_less_motion_its_there_at_once(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    let file = messages[0].attachments[0].clone();
    o.shell(|s, window, cx| s.open_image_viewer(file, window, cx));
    assert!(!o.shell(|s, _, _| s.beside.moves()));
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.beside.moves()));
}

/// Two messages with a picture each, the first one on its way to the viewer.
fn with_one_growing<'a>(cx: &'a mut TestAppContext) -> Opened<'a> {
    let (mut o, messages) = with_pictures(cx, &["cat.png", "dog.png"]);
    let first = messages[0].attachments[0].clone();
    o.shell(|s, window, cx| s.open_image_viewer(first, window, cx));
    assert!(o.until(|s| {
        let gallery = &s.image_viewer.as_ref().unwrap().gallery;
        gallery.left(yapp_client_core::Toward::Newer) > 0
    }));
    assert!(grows(&mut o));
    o
}

/// Whether the viewer's picture is still on its way there.
fn grows(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.viewer_is().picture.is_some())
}

#[gpui::test]
fn the_next_one_is_there_at_once_while_the_first_still_grows(cx: &mut TestAppContext) {
    let mut o = with_one_growing(cx);
    o.cx.simulate_keystrokes("right");
    let shown = o.shell(|s, _, _| s.image_viewer.as_ref().unwrap().gallery.current().clone());
    assert_eq!(shown.name, "dog.png");
    assert!(!grows(&mut o), "the first is still drawn");
}

#[gpui::test]
fn zoomed_while_it_grows_its_there_at_once(cx: &mut TestAppContext) {
    let mut o = with_one_growing(cx);
    let zoom = |o: &mut Opened<'_>| o.shell(|s, _, _| s.image_viewer.as_ref().unwrap().zoom);
    let fitted = zoom(&mut o);
    o.cx.simulate_keystrokes("+");
    assert!(zoom(&mut o) != fitted, "zoomed");
    assert!(!grows(&mut o), "it's still drawn on its way");
}

#[gpui::test]
fn one_thats_in_the_open_thread_too_grows_from_where_it_was_pressed(cx: &mut TestAppContext) {
    let (mut o, messages) = with_pictures(cx, &["cat.png"]);
    o.cx.simulate_resize(gpui::size(px(1280.0), px(832.0)));
    a_second(o.cx);
    let (root, file) = (messages[0].id, messages[0].attachments[0].id);
    let in_chat = o.cx.debug_bounds("picture-cat.png").expect("in the chat");
    o.shell(|s, window, cx| {
        let root = s.client.message(root).unwrap().unwrap();
        s.open_thread(&root, window, cx);
    });
    a_second(o.cx);
    // Drawn last, the thread's is found by the name both have.
    let in_thread = o.cx.debug_bounds("picture-cat.png").expect("in the thread");
    assert!(in_thread.left() > in_chat.right());

    let (chat, thread) = (ComposeTarget::Channel, ComposeTarget::Thread);
    for (lies, pane, other) in [(in_chat, chat, thread), (in_thread, thread, chat)] {
        let is_there = |at: gpui::Bounds<gpui::Pixels>| {
            (at.origin.x - lies.origin.x).abs() < px(20.0)
                && (at.origin.y - lies.origin.y).abs() < px(20.0)
        };
        let only_it_went = |o: &mut Opened<'_>| {
            let has = |pane| o.shell(|s, _, _| s.beside.has_picture(file, pane));
            [pane, other].map(has) == [true, false]
        };
        SEEN.set(None);
        o.cx.simulate_click(lies.center(), gpui::Modifiers::default());
        let first = SEEN.get().expect("on its way");
        assert!(is_there(first), "{pane:?}: {first:?} isn't at {lies:?}");
        assert!(only_it_went(&mut o));
        until_there(&mut o);
        o.cx.simulate_keystrokes("escape");
        assert!(only_it_went(&mut o));
        until_there(&mut o);
        let last = SEEN.get().unwrap();
        assert!(is_there(last), "{pane:?}: {last:?} isn't at {lies:?}");
    }
}
