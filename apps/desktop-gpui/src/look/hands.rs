//! A window that isn't there: GPUI's headless platform with the system's own text and
//! renderer, hands for its mouse and keys, and time that passes.
//!
//! Its clipboard, notifications and file dialogs are pretend. Its clock stands still unless
//! it's moved, so nothing here happens but in [`Hands::live`].

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, Bounds, DivInspectorState, Empty, Entity, HeadlessAppContext,
    InspectorElementId, IntoElement as _, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, PlatformTextSystem, Point, Render, ScrollDelta,
    ScrollEvent, Size, TestAppContext, TestDispatcher, VisualTestContext, Window, WindowHandle,
    point, px,
};
use image::RgbaImage;

use super::steps::{Press, key_named};
use crate::a11y_tree::{self, A11yNode, A11yTree};

/// Between two frames, as on a 60 Hz display.
pub(super) const FRAME: Duration = Duration::from_millis(16);
/// How long to wait for what has to come.
const PATIENCE: Duration = Duration::from_secs(20);
/// Stops the search for a control that Tab never reaches.
const MOST_TABS: usize = 400;
/// Further down than anything is under what's in front.
const DEEPEST: usize = 200;
/// How far GPUI's inspector is scrolled for the next element down.
const ONE_DOWN: Pixels = px(36.0);

pub(super) struct Hands<V> {
    cx: HeadlessAppContext,
    /// The same app, for what GPUI lets only a test's window do.
    hands: VisualTestContext,
    window: WindowHandle<V>,
    /// The element GPUI's inspector was on when last drawn.
    inspected: Rc<RefCell<Option<InspectorElementId>>>,
    /// Where the pointer is, while the left button is down.
    held: Option<Point<Pixels>>,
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
        let inspected = Rc::new(RefCell::new(None));
        let on = inspected.clone();
        cx.update(|cx| {
            cx.set_inspector_renderer(Box::new(move |inspector, _, _| {
                *on.borrow_mut() = inspector.active_element_id().cloned();
                Empty.into_any_element()
            }));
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
            inspected,
            held: None,
            at: Instant::now(),
        })
    }

    /// Lets `time` pass for the app as it does here, a frame at a time.
    pub(super) fn live(&mut self, time: Duration) {
        let end = Instant::now() + time;
        loop {
            std::thread::sleep(FRAME);
            let now = Instant::now();
            self.pass(now - self.at);
            self.at = now;
            if now >= end {
                return;
            }
        }
    }

    /// Lets one frame's time pass for the app, however long it took here.
    pub(super) fn frame(&mut self) {
        self.pass(FRAME);
        self.at = Instant::now();
    }

    fn pass(&mut self, time: Duration) {
        self.cx.advance_clock(time);
        self.cx.run_until_parked();
        // What waits for a frame gets one; what that changes is drawn as this ends.
        let frame = |_, window: &mut Window, cx: &mut App| window.simulate_next_frame(cx);
        let _ = self.cx.update_window(self.window.into(), frame);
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

    /// The middle of what the code gave `name` as its `debug_selector`, where the mouse
    /// gets at it.
    pub(super) fn middle_of(&mut self, name: &str) -> Result<Point<Pixels>, String> {
        // GPUI wants one that lives for good, and a walk has few.
        let selector: &'static str = name.to_owned().leak();
        let bounds = self.wait_for(|this| this.hands.debug_bounds(selector));
        let middle = bounds
            .ok_or_else(|| format!("there's no @{name}"))?
            .center();
        self.inside(middle).map_err(|e| format!("@{name}: {e}"))?;
        self.reaches(selector, middle)?;
        Ok(middle)
    }

    /// Whether `at` is in the window.
    pub(super) fn inside(&mut self, at: Point<Pixels>) -> Result<(), String> {
        let size = self.update(|_, window, _| window.viewport_size())?;
        match Bounds::new(Point::default(), size).contains(&at) {
            true => Ok(()),
            false => Err(format!(
                "{} is outside the window, which is {}x{}",
                spot(at),
                f32::from(size.width),
                f32::from(size.height)
            )),
        }
    }

    /// Whether the mouse at `at` gets to what's called `selector`: nothing in front keeps it,
    /// and it isn't cut off there. GPUI's inspector knows, which every debug build has: it
    /// picks what's in front at a point, and going down from there ends where the mouse does.
    /// The app hears nothing of it.
    fn reaches(&mut self, selector: &'static str, at: Point<Pixels>) -> Result<(), String> {
        // It takes 30 rem of the window for itself. Nothing in the app is measured in rem.
        let rem = self.inspect(px(0.0))?;
        self.hands.simulate_mouse_move(at, None, Modifiers::none());
        let front = self.inspected.borrow().clone();
        let mut there = false;
        let mut before = None;
        for _ in 0..DEEPEST {
            let on = self.inspected.borrow().clone();
            if on.is_none() || on == before {
                break;
            }
            let wanted = self.hands.debug_bounds(selector);
            there = wanted.is_some() && self.bounds_of(on.as_ref())? == wanted;
            if there {
                break;
            }
            before = on;
            self.hands.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.0), ONE_DOWN)),
                ..Default::default()
            });
        }
        self.inspect(rem)?;
        self.inspected.take();
        if there {
            return Ok(());
        }
        let by = front.map_or_else(String::new, |front| {
            format!(", which is drawn at {}", front.path.source_location)
        });
        Err(format!(
            "@{selector} can't be reached at {}: it's cut off there, or behind what's in front{by}",
            spot(at)
        ))
    }

    /// Opens or closes GPUI's inspector, with `rem` as the window's. Gives what it was.
    fn inspect(&mut self, rem: Pixels) -> Result<Pixels, String> {
        let was = self.update(|_, window, cx| {
            let was = window.rem_size();
            window.set_rem_size(rem);
            window.toggle_inspector(cx);
            was
        })?;
        self.cx.run_until_parked();
        Ok(was)
    }

    /// Where the element is that the inspector is on.
    fn bounds_of(
        &mut self,
        element: Option<&InspectorElementId>,
    ) -> Result<Option<Bounds<Pixels>>, String> {
        self.update(|_, window, cx| {
            let bounds = |state: &mut Option<DivInspectorState>, _: &mut Window| {
                state.as_ref().map(|state| state.bounds)
            };
            window.with_inspector_state(element, cx, bounds).flatten()
        })
    }

    /// Moves the pointer to `at`, and lets what's under it know.
    pub(super) fn point_at(&mut self, at: Point<Pixels>) {
        let held = self.held.is_some().then_some(MouseButton::Left);
        self.hands.simulate_mouse_move(at, held, Modifiers::none());
        self.held = self.held.map(|_| at);
    }

    /// The left button goes down at `position`, and stays down.
    pub(super) fn hold(&mut self, position: Point<Pixels>) {
        self.point_at(position);
        self.live(FRAME);
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        self.hands.simulate_mouse_down(position, button, modifiers);
        self.held = Some(position);
    }

    /// It comes up again, where the pointer is.
    pub(super) fn let_go(&mut self) -> Result<(), String> {
        let at = self.held.take().ok_or("nothing is held")?;
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        self.hands.simulate_mouse_up(at, button, modifiers);
        Ok(())
    }

    pub(super) fn click(&mut self, press: Press, position: Point<Pixels>) {
        self.point_at(position);
        self.live(FRAME);
        let (button, times) = match press {
            Press::Left => (MouseButton::Left, 1),
            Press::Double => (MouseButton::Left, 2),
            Press::Right => (MouseButton::Right, 1),
        };
        let modifiers = Modifiers::none();
        for click_count in 1..=times {
            if click_count > 1 {
                self.live(FRAME);
            }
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
        }
    }

    /// The wheel at `position`: down for a positive `by`.
    pub(super) fn scroll(&mut self, position: Point<Pixels>, by: Pixels) {
        self.point_at(position);
        self.live(FRAME);
        self.hands.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), -by)),
            ..Default::default()
        });
    }

    /// Presses `keys` one after the other.
    pub(super) fn keys(&mut self, keys: &[Keystroke]) {
        for (n, key) in keys.iter().enumerate() {
            if n > 0 {
                self.live(FRAME);
            }
            self.key(key.clone());
        }
    }

    fn key(&mut self, key: Keystroke) {
        let window = self.window.into();
        self.hands.dispatch_keystroke(window, key.clone());
        // A button is pressed as Enter or Space comes up.
        self.hands.simulate_event(KeyUpEvent { keystroke: key });
    }

    pub(super) fn type_out(&mut self, words: &str) {
        for c in words.chars() {
            self.key(Keystroke {
                modifiers: Modifiers::none(),
                key: c.to_lowercase().to_string(),
                key_char: Some(c.to_string()),
            });
            self.live(FRAME);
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
            if !self.goes_to_its_row(&names, name)? {
                self.key(key_named("tab")?);
            }
            self.live(FRAME);
        }
        Err(format!("Tab never came to {name:?}"))
    }

    /// If the keys are on a list with the control called `name` on one of its rows, goes to
    /// that row with the arrows and from there to it. Whether it did.
    fn goes_to_its_row(&mut self, names: &A11yTree, name: &str) -> Result<bool, String> {
        let list = (names.nodes.iter()).find(|n| Some(&n.key) == names.focus.as_ref());
        let rows = list.map_or_else(Vec::new, |list| names.children_of(list));
        let has = |row: &A11yNode| {
            let mut inside = names.children_of(row).into_iter();
            row.role == "ListItem" && inside.any(|n| n.label.as_deref() == Some(name))
        };
        let Some(at) = rows.into_iter().position(has) else {
            return Ok(false);
        };
        self.key(key_named("home")?);
        for key in std::iter::repeat_n("down", at).chain(["right"]) {
            self.live(FRAME);
            self.key(key_named(key)?);
        }
        Ok(true)
    }

    pub(super) fn picture(&mut self) -> Result<RgbaImage, String> {
        self.picture_of(self.window.into())
    }

    pub(super) fn picture_of(&mut self, window: AnyWindowHandle) -> Result<RgbaImage, String> {
        let picture = self.cx.capture_screenshot(window);
        picture.map_err(|e| format!("no picture: {e:#}"))
    }
}

/// A point as a steps file has it.
fn spot(at: Point<Pixels>) -> String {
    format!("{} {}", f32::from(at.x).round(), f32::from(at.y).round())
}
