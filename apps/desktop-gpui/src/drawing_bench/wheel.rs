//! What a push of the wheel costs until the page is drawn anew: the event's way through the app
//! and the frame after it. For the chat and for the longest pages of Settings.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, IntoElement, ListAlignment, ListOffset, ListState, Pixels,
    PlatformInput, Render, ScrollDelta, ScrollEvent, Styled as _, Window, div, list, point, px,
    size,
};

use super::{Chat, FRAMES, WARM_UP, print};
use crate::settings::SettingsTab;
use crate::ui::scrollbar::HasScrollbar as _;

/// As far as a trackpad goes in a frame at a brisk pace, and there and back again.
const STEP: f32 = 50.0;
const TURNS_AFTER: usize = 100;

/// In the chat, and in Settings over it.
pub(super) fn run(chat: &mut Chat) -> Result<(), String> {
    let middle = size(px(700.0), px(400.0));
    print("wheel, chat", &wheel(chat, middle, FRAMES, 1.0)?);
    for (name, tab) in [
        ("notifications", SettingsTab::Notifications),
        ("voice", SettingsTab::Voice),
        ("appearance", SettingsTab::Appearance),
    ] {
        chat.frames(1, |_, shell, window, cx| {
            shell.show_settings_at(tab, window, cx);
        })?;
        wheel(chat, middle, WARM_UP, -1.0)?;
        let took = wheel(chat, middle, FRAMES, -1.0)?;
        print(&format!("wheel, settings, {name}"), &took);
    }
    many_rows(chat)
}

/// A list as long as a channel gets, by itself, scrolled up to its middle.
struct Rows(ListState);

const ROWS: usize = 100_000;

impl Render for Rows {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::appearance::theme(window, cx);
        list(self.0.clone(), |ix, _, _| {
            div()
                .h(px(20.0 + (ix % 5) as f32 * 10.0))
                .into_any_element()
        })
        .size_full()
        .scrollbar("rows", &self.0, &t)
    }
}

/// What a message costs that comes while you read older ones: its height isn't known, and the
/// scrollbar has it guessed.
fn many_rows(chat: &mut Chat) -> Result<(), String> {
    let state = ListState::new(ROWS, ListAlignment::Bottom, px(800.0));
    let rows = state.clone();
    let window = chat
        .cx
        .open_window(size(px(1200.0), px(800.0)), |_, cx| cx.new(|_| Rows(rows)))
        .map_err(|e| e.to_string())?;
    state.scroll_to(ListOffset {
        item_ix: ROWS / 2,
        offset_in_item: px(0.0),
    });
    for (name, comes) in [("still", false), ("one more comes", true)] {
        let frame = |_| {
            let from = Instant::now();
            let one = window.update(&mut chat.cx, |rows, _, cx| {
                let end = rows.0.item_count();
                rows.0.splice(end..end, usize::from(comes));
                cx.notify();
            });
            one.map_err(|e| e.to_string())?;
            let took = from.elapsed();
            chat.cx.run_until_parked();
            Ok(took)
        };
        let took: Result<Vec<Duration>, String> = (0..WARM_UP).map(frame).collect();
        print(&format!("100,000 rows, {name}"), &took?);
    }
    Ok(())
}

/// `n` pushes over `at`, first `way` (up is 1), and how long each took until it was drawn.
fn wheel(
    chat: &mut Chat,
    at: gpui::Size<Pixels>,
    n: usize,
    way: f32,
) -> Result<Vec<Duration>, String> {
    let push = |nth: usize| {
        let turned = (nth / TURNS_AFTER) % 2 == 1;
        let by = STEP * if turned { -way } else { way };
        let event = PlatformInput::Scroll(ScrollEvent {
            position: point(at.width, at.height),
            delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..Default::default()
        });
        let window = chat.window;
        let from = Instant::now();
        // What changed is drawn as the update ends.
        chat.cx
            .update_window(window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .map_err(|e| e.to_string())?;
        let took = from.elapsed();
        chat.cx.run_until_parked();
        Ok(took)
    };
    (0..n).map(push).collect()
}
