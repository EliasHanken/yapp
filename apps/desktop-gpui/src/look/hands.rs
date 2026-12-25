//! A window that isn't there: GPUI's headless platform with the system's own text and
//! renderer, hands for its mouse and keys, and time that passes.
//!
//! Its clipboard, notifications and file dialogs are pretend. Its clock stands still unless
//! it's moved, so nothing here happens but in [`Hands::live`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Entity, HeadlessAppContext, KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, PlatformTextSystem, Point, Render, ScrollDelta, ScrollEvent, Size,
    TestAppContext, TestDispatcher, VisualTestContext, Window, WindowHandle, point, px,
};
use image::RgbaImage;

use super::steps::{Press, key_named};
use crate::a11y_tree::{self, A11yTree};

/// Between two frames, as on a 60 Hz display.
pub(super) const FRAME: Duration = Duration::from_millis(16);
/// How long to wait for what has to come.
const PATIENCE: Duration = Duration::from_secs(20);
/// Stops the search for a control that Tab never reaches.
const MOST_TABS: usize = 400;

pub(super) struct Hands<V> {
    cx: HeadlessAppContext,
    /// The same app, for what GPUI lets only a test's window do.
    hands: VisualTestContext,
    window: WindowHandle<V>,
    /// When GPUI's clock was last right.
    at: Instant,
}

impl<V: Render> Hands<V> {
    /// A window of `size` with a view in it, whose text is `text`'s: the system's own can
    /// only be had on the main thread, where a test isn't.
    pub(super) fn on(
        text: Arc<dyn PlatformTextSystem>,
        size: Size<Pixels>,
        view: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Result<Self, String> {
        let assets = Arc::new(crate::icons::Assets);
        let renderer = gpui_platform::current_headless_renderer;
        let mut cx = HeadlessAppContext::with_platform(text, assets, renderer);
        // The client's own threads wake the app's tasks.
        cx.allow_parking();
        cx.update(|cx| {
            crate::flags::register(cx);
            crate::keys::bind_keys(cx);
        });
        let window = cx.open_window(size, |window, cx| {
            window.activate_window();
            view(window, cx)
        });
        let window = window.map_err(|e| format!("no window to draw: {e:#}"))?;
        let mut same = TestAppContext::build(TestDispatcher::new(0), None);
        same.app = cx.app.clone();
        same.background_executor = cx.background_executor.clone();
        same.foreground_executor = cx.foreground_executor.clone();
        let mut hands = VisualTestContext::from_window(window.into(), &same);
        // For the names of what's there.
        hands.simulate_accessibility_activation();
        Ok(Hands {
            cx,
            hands,
            window,
            at: Instant::now(),
        })
    }

    /// Lets `time` pass for the app as it does here, a frame at a time.
    pub(super) fn live(&mut self, time: Duration) {
        let end = Instant::now() + time;
        loop {
            std::thread::sleep(FRAME);
            let now = Instant::now();
            self.cx.advance_clock(now - self.at);
            self.at = now;
            self.cx.run_until_parked();
            // What waits for a frame gets one; what that changes is drawn as this ends.
            let frame = |_, window: &mut Window, cx: &mut App| window.simulate_next_frame(cx);
            let _ = self.cx.update_window(self.window.into(), frame);
            if now >= end {
                return;
            }
        }
    }

    /// What `find` finds, once it does.
    pub(super) fn wait_for<T>(&mut self, find: impl Fn(&mut Self) -> Option<T>) -> Option<T> {
        let end = Instant::now() + PATIENCE;
        loop {
            let found = find(self);
            if found.is_some() || Instant::now() >= end {
                return found;
            }
            self.live(FRAME * 3);
        }
    }

    pub(super) fn update<T>(
        &mut self,
        change: impl FnOnce(&mut V, &mut Window, &mut gpui::Context<V>) -> T,
    ) -> Result<T, String> {
        let done = self.window.update(&mut self.cx, change);
        done.map_err(|e| format!("the window is gone: {e:#}"))
    }

    pub(super) fn resize(&mut self, size: Size<Pixels>) {
        self.hands.simulate_resize(size);
    }

    /// What a screen reader finds.
    pub(super) fn names(&mut self) -> A11yTree {
        a11y_tree::last(&mut self.hands)
    }

    /// Whether a screen reader would find `words`.
    pub(super) fn says(&mut self, words: &str) -> bool {
        self.names().nodes.iter().any(|node| {
            let said = [&node.label, &node.value, &node.description];
            said.into_iter().flatten().any(|said| said.contains(words))
        })
    }

    /// The middle of what the code gave `name` as its `debug_selector`.
    pub(super) fn middle_of(&mut self, name: &str) -> Option<Point<Pixels>> {
        // GPUI wants one that lives for good, and a walk has few.
        let selector: &'static str = name.to_owned().leak();
        let bounds = self.wait_for(|this| this.hands.debug_bounds(selector));
        Some(bounds?.center())
    }

    /// Moves the pointer to `at`, and lets what's under it know.
    pub(super) fn point_at(&mut self, at: Point<Pixels>) {
        self.hands.simulate_mouse_move(at, None, Modifiers::none());
        self.live(FRAME);
    }

    pub(super) fn click(&mut self, press: Press, position: Point<Pixels>) {
        self.point_at(position);
        let (button, times) = match press {
            Press::Left => (MouseButton::Left, 1),
            Press::Double => (MouseButton::Left, 2),
            Press::Right => (MouseButton::Right, 1),
        };
        let modifiers = Modifiers::none();
        for click_count in 1..=times {
            self.hands.simulate_event(MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            });
            self.live(FRAME);
            self.hands.simulate_event(MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            });
            self.live(FRAME);
        }
    }

    /// The wheel at `position`: down for a positive `by`.
    pub(super) fn scroll(&mut self, position: Point<Pixels>, by: Pixels) {
        self.point_at(position);
        self.hands.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), -by)),
            ..Default::default()
        });
    }

    pub(super) fn key(&mut self, key: Keystroke) {
        let window = self.window.into();
        self.hands.dispatch_keystroke(window, key.clone());
        // A button is pressed as Enter or Space comes up.
        self.hands.simulate_event(KeyUpEvent { keystroke: key });
        self.live(FRAME);
    }

    pub(super) fn type_out(&mut self, words: &str) {
        for c in words.chars() {
            self.key(Keystroke {
                modifiers: Modifiers::none(),
                key: c.to_lowercase().to_string(),
                key_char: Some(c.to_string()),
            });
        }
    }

    /// Goes to the control called `name` as someone without a mouse does, and presses it.
    pub(super) fn press(&mut self, name: &str) -> Result<(), String> {
        for _ in 0..MOST_TABS {
            let names = self.names();
            let on = (names.nodes.iter()).find(|node| Some(&node.key) == names.focus.as_ref());
            if on.is_some_and(|node| node.label.as_deref() == Some(name)) {
                self.key(key_named("enter")?);
                return Ok(());
            }
            self.key(key_named("tab")?);
        }
        Err(format!("Tab never came to {name:?}"))
    }

    pub(super) fn picture(&mut self) -> Result<RgbaImage, String> {
        let picture = self.cx.capture_screenshot(self.window.into());
        picture.map_err(|e| format!("no picture: {e:#}"))
    }
}
