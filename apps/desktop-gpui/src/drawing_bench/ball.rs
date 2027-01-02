//! All that an agent's ball does, as pictures, and what one costs a frame.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, AppContext as _, Context, HeadlessAppContext, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window, div, px, size,
};

use yapp_protocol::panels::RowTone;

use crate::ball::{Pattern, State, ball};
use crate::theme::Theme;
use crate::ui_font::ui_font;

/// The pictures: every state at the size of a list and larger, and every pattern.
struct Sheet {
    dark: bool,
    /// The one state all balls are in, if the patterns are shown.
    patterns: Option<State>,
    /// Before it, all were at rest: what's done when it's first seen isn't shown.
    began: bool,
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(self.dark);
        let began = self.began;
        let cell = |name: String, pattern, state| {
            let state = if began { state } else { State::Idle };
            let balls = div().h(px(60.0)).flex().items_center().gap(px(10.0));
            let [small, large] = [20.0, 56.0].map(|side| {
                let id = SharedString::from(format!("{name}-{side}"));
                ball(id, pattern, Some(state), side, &t.colors)
            });
            div()
                .w(px(120.0))
                .child(balls.child(small).child(large))
                .child(div().text_size(px(11.0)).child(name))
        };
        let cells: Vec<_> = match self.patterns {
            Some(state) => (Pattern::ALL.into_iter())
                .map(|pattern| {
                    let rests = Pattern::FULL.contains(&pattern);
                    let only = if rests { "" } else { ", at work only" };
                    cell(format!("{pattern:?}{only}"), pattern, state)
                })
                .collect(),
            None => (State::ALL.into_iter())
                .map(|state| cell(format!("{state:?}"), Pattern::Even, state))
                .collect(),
        };
        let sheet = div()
            .size_full()
            .p(px(16.0))
            .flex()
            .flex_wrap()
            .gap(px(8.0));
        sheet
            .font(ui_font())
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .children(cells)
    }
}

/// With the graphics card, for pictures.
pub(super) fn with_pictures() -> HeadlessAppContext {
    let text = gpui_platform::current_platform(true).text_system();
    let assets = Arc::new(crate::icons::Assets);
    HeadlessAppContext::with_platform(text, assets, gpui_platform::current_headless_renderer)
}

pub(super) fn save(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    to: &Path,
) -> Result<(), String> {
    let picture = cx.capture_screenshot(window);
    let picture = picture.map_err(|e| format!("{e:#}"))?;
    picture.save(to).map_err(|e| e.to_string())
}

/// Puts the pictures in `folder`. With a `fixture`, those of a job's page in the chat too, and
/// prints what a frame of it costs, which is what each move of its ball does.
pub fn run(folder: &Path, fixture: Option<&Path>) -> Result<(), String> {
    for (name, dark, patterns) in [
        ("states-dark", true, None),
        ("states-light", false, None),
        ("patterns-dark", true, Some(State::Idle)),
        ("patterns-light", false, Some(State::Idle)),
        ("patterns-editing", true, Some(State::Editing)),
    ] {
        let mut cx = with_pictures();
        let sheet = |_: &mut Window, cx: &mut gpui::App| {
            cx.new(|_| Sheet {
                dark,
                patterns,
                began: false,
            })
        };
        let window = cx.open_window(size(px(1060.0), px(420.0)), sheet);
        let window = window.map_err(|e| format!("{e:#}"))?;
        cx.run_until_parked();
        let began = window.update(&mut cx, |sheet, _, cx| {
            sheet.began = true;
            cx.notify();
        });
        began.map_err(|e| format!("{e:#}"))?;
        save(
            &mut cx,
            window.into(),
            &folder.join(name).with_extension("png"),
        )?;
    }
    fixture.map_or(Ok(()), |fixture| job(folder, fixture))
}

/// The agent works for an hour with its page open, or asked from the field, as the app's own timers have it drawn: how
/// much of a processor that takes, in the first minute and in all. What the graphics card does
/// isn't in it.
pub(super) fn an_hour(chat: &mut super::Chat) {
    const FRAME: Duration = Duration::from_millis(5);
    let minute = |chat: &mut super::Chat| {
        let from = Instant::now();
        for _ in 0..60_000 / FRAME.as_millis() {
            chat.cx.advance_clock(FRAME);
            chat.cx.run_until_parked();
        }
        from.elapsed().as_secs_f64() / 60.0 * 100.0
    };
    let minutes: Vec<f64> = (0..60).map(|_| minute(chat)).collect();
    let all = minutes.iter().sum::<f64>() / 60.0;
    let (first, last) = (minutes[0], minutes[59]);
    println!("an hour of work: {all:.2} % of a core (first minute {first:.2}, last {last:.2})");
}

fn job(folder: &Path, fixture: &Path) -> Result<(), String> {
    let (mut chat, client, _rt) = super::open(fixture, super::WIDE, with_pictures)?;
    let places = client.workspaces().map_err(|e| e.to_string())?;
    let channel = places.iter().flat_map(|w| &w.channels).next();
    let channel = channel.ok_or("a fixture without a channel")?.id;
    let window = chat.window;
    let tab = window.update(&mut chat.cx, |shell, window, cx| {
        window.activate_window();
        shell.job_for_bench(channel, window, cx)
    });
    let tab = tab.map_err(|e| format!("{e:#}"))?;
    chat.cx.run_until_parked();
    for (name, stands) in [
        ("job-working", ("Working", RowTone::Busy, false)),
        (
            "job-waits",
            ("Waits for its owner", RowTone::Warning, false),
        ),
        ("job-done", ("Done", RowTone::Good, true)),
    ] {
        let says = window.update(&mut chat.cx, |shell, _, cx| {
            shell.job_stands_for_bench((channel, &tab), stands, cx)
        });
        says.map_err(|e| format!("{e:#}"))?;
        // The ball turns to it, a frame at a time.
        for _ in 0..50 {
            chat.cx.advance_clock(Duration::from_millis(16));
            chat.cx.run_until_parked();
        }
        save(
            &mut chat.cx,
            window.into(),
            &folder.join(name).with_extension("png"),
        )?;
        if name == "job-working" {
            let frames = chat.frames(super::FRAMES, |_, _, _, cx| cx.notify())?;
            super::print("a job's page", &frames);
            an_hour(&mut chat);
        }
    }
    Ok(())
}
