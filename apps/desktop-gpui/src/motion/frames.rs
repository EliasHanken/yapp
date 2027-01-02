//! Time for tests of what moves, a frame at a time.

use std::time::Duration;

use gpui::VisualTestContext;

/// Lets a frame's time pass, and draws it if anybody asked for one. Whether somebody did.
pub(crate) fn frame(cx: &mut VisualTestContext) -> bool {
    cx.executor().advance_clock(Duration::from_millis(16));
    let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    asked > 0
}

/// Draws until nobody asks for more, and says how many frames that were: 0 at rest.
pub(crate) fn until_still(cx: &mut VisualTestContext) -> usize {
    let frames = (0..300).take_while(|_| frame(cx)).count();
    assert!(frames < 300, "it never comes to rest");
    frames
}

/// A second's frames, in which what opens or changes has come to rest. For the whole shell, where
/// one frame after the other is asked for: the mark of its first frame (`shell::when_painted`) is
/// given by the window's root, which its tests don't have.
pub(crate) fn a_second(cx: &mut VisualTestContext) {
    (0..60).for_each(|_| _ = frame(cx));
}
