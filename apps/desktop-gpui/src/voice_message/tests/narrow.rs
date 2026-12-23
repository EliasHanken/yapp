//! The recording line and a recording that waits, in the narrowest message box.

use gpui::{px, size};

use super::*;
use crate::composer_tools::fits::assert_inside;

#[gpui::test]
fn a_recording_fits_in_a_small_window_and_so_does_one_that_waits(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(800.0)));
    o.record();
    let line = ["voice-meter", "voice-delete", "voice-stop"];
    assert_inside(o.cx, "composer-box", &line, "recording");
    let meter = o.cx.debug_bounds("voice-meter").expect("drawn");
    assert!(meter.size.width >= px(36.0), "you see that it hears you");

    o.update(|s, _, cx| s.stop_voice_message(cx));
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    assert_inside(o.cx, "composer-box", &["voice-delete"], "waiting");
    o.update(|s, window, cx| s.focus_composer(window, cx));
    let tools = ["composer-add", "send", "send-options"];
    assert_inside(o.cx, "composer-box", &tools, "waiting");
    o.cx.simulate_input("From the train");
    assert_inside(o.cx, "composer-box", &tools, "with a caption");
}
