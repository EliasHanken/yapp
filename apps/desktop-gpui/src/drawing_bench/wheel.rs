//! What a push of the wheel costs until the page is drawn anew: the event's way through the app
//! and the frame after it. For the chat and for the longest pages of Settings.

use std::time::{Duration, Instant};

use gpui::{Pixels, PlatformInput, ScrollDelta, ScrollEvent, point, px, size};

use super::{Chat, FRAMES, WARM_UP, print};
use crate::settings::SettingsTab;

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
