//! A picture on its way from the chat to the viewer and back.

use gpui::TestAppContext;

use super::menu::with_pictures;
use super::*;
use crate::beside_chat::tests::SEEN;
use crate::motion::frames::frame;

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
    assert!(o.shell(|s, _, _| s.beside.has_picture(file.id)));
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
    assert!(!o.shell(|s, _, _| s.beside.has_picture(file.id)));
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
