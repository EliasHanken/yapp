//! What a frame costs the processor, without a window: the whole chat over a fixture, laid
//! out and painted into GPUI's list of things to draw, which nobody then draws.
//!
//! `--bench-scroll` and its kind (`bench.rs`) need the front of an unlocked screen, and
//! there a frame waits for the display, so a slower one looks the same until it's late.
//! This tells what they can't: `docs/benchmarks/README.md`, "Drawing without a window".

pub mod ai;
pub mod ball;
pub mod beside;
pub mod card;
pub mod fields;
pub mod gifs;
pub mod lines;
pub mod page;
pub mod sends;
mod wheel;
pub mod work;
mod work_in_chat;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, HeadlessAppContext, Window, WindowHandle, px, size};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, UserId};

use crate::bench::{SCROLL_PX_PER_S, summarize};
use crate::job::Jobs;
use crate::shell::Shell;

/// As `--bench-scroll` has them on a 60 Hz display.
const FRAMES: usize = 1200;
const STEP: f64 = SCROLL_PX_PER_S / 60.0;
/// Drawn before any is counted, so every glyph has been shaped once.
const WARM_UP: usize = 60;
const SWITCHES: usize = 200;
const PICTURES: usize = 50;

/// As wide as the window is here.
const WIDE: f32 = 1200.0;

/// The chat over `fixture`, offline, in a window so `wide`. Its jobs run as long as the runtime is kept.
fn open(
    fixture: &Path,
    wide: f32,
    with: impl FnOnce() -> HeadlessAppContext,
) -> Result<(Chat, ClientHandle, tokio::runtime::Runtime), String> {
    let said = |e: &dyn std::fmt::Display| e.to_string();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| said(&e))?;
    let client = rt
        .block_on(ClientHandle::open_offline(
            fixture,
            UserId::from_uuid(uuid::Uuid::nil()),
        ))
        .map_err(|e| said(&e))?;
    let mut cx = with();
    cx.update(|cx| {
        crate::flags::register(cx);
        crate::keys::bind_keys(cx);
    });
    let (jobs, theirs) = (Jobs::on(rt.handle()), client.clone());
    let window = cx
        .open_window(size(px(wide), px(800.0)), |window, cx| {
            cx.new(|cx| Shell::new(jobs, theirs, true, None, Rc::default(), window, cx))
        })
        .map_err(|e| said(&e))?;
    Ok((Chat { cx, window }, client, rt))
}

/// Draws the chat over `fixture` and prints, for each thing done to it, the middle, the
/// slow and the slowest frame.
pub fn run(fixture: &Path) -> Result<(), String> {
    let said = |e: &dyn std::fmt::Display| e.to_string();
    let (mut chat, client, _rt) = open(fixture, WIDE, || {
        let text = gpui_platform::current_platform(true).text_system();
        HeadlessAppContext::with_asset_source(text, Arc::new(crate::icons::Assets))
    })?;
    chat.frames(WARM_UP, |_, shell, _, cx| shell.scroll_for_bench(STEP, cx))?;
    let scrolled = chat.frames(FRAMES, |_, shell, _, cx| shell.scroll_for_bench(STEP, cx))?;
    print("scroll", &scrolled);
    let still = chat.frames(FRAMES, |_, _, _, cx| cx.notify())?;
    print("still", &still);
    let channels: Vec<ChannelId> = (client.workspaces().map_err(|e| said(&e))?.into_iter())
        .flat_map(|w| w.channels)
        .filter(|c| c.latest_seq.get() > 0)
        .map(|c| c.id)
        .take(crate::bench::SWITCH_CHANNELS)
        .collect();
    let mut switch = |nth: usize, shell: &mut Shell, _: &mut Window, cx: &mut gpui::Context<_>| {
        shell.select_channel(channels[(nth + 1) % channels.len()], cx)
    };
    chat.frames(channels.len(), &mut switch)?;
    print("switch", &chat.frames(SWITCHES, &mut switch)?);
    wheel::run(&mut chat)?;
    print("picture", &pictures_made_small()?);
    lines::run()?;
    page::run()
}

/// A profile picture straight from a camera, read and made as small as it's drawn. That's
/// `yapp-rendition`'s work, as all that goes over a large picture's pixels is: here to show
/// that it stays fast when the app's windows are built for size.
fn pictures_made_small() -> Result<Vec<Duration>, String> {
    let drawn = image::RgbImage::from_fn(1500, 1500, |x, y| {
        image::Rgb([(x / 7) as u8, (y / 5) as u8, (x * y / 900) as u8])
    });
    let mut file = std::io::Cursor::new(Vec::new());
    let written = drawn.write_to(&mut file, image::ImageFormat::Jpeg);
    written.map_err(|e| e.to_string())?;
    let small = |_| {
        let from = Instant::now();
        let made = yapp_rendition::rendition(file.get_ref(), 80);
        made.map_err(|e| e.to_string())?;
        Ok(from.elapsed())
    };
    (0..PICTURES).map(small).collect()
}

fn print(what: &str, frames: &[Duration]) {
    let ms: Vec<f64> = frames.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    if let Some(s) = summarize(&ms) {
        let (n, p50, p95, max) = (s.n, s.p50, s.p95, s.max);
        println!("{what}: n {n}, p50 {p50:.3} ms, p95 {p95:.3} ms, max {max:.3} ms");
    }
}

struct Chat {
    cx: HeadlessAppContext,
    window: WindowHandle<Shell>,
}

impl Chat {
    /// Does `one` to the chat `n` times, each followed by a frame: how long both took.
    fn frames(
        &mut self,
        n: usize,
        mut one: impl FnMut(usize, &mut Shell, &mut Window, &mut gpui::Context<Shell>),
    ) -> Result<Vec<Duration>, String> {
        let window = self.window;
        let frame = |nth| {
            let from = Instant::now();
            // What changed is drawn as the update ends.
            self.cx
                .update_window(window.into(), |view, window, cx| {
                    let shell: Entity<Shell> = view.downcast().expect("the chat");
                    shell.update(cx, |shell, cx| one(nth, shell, window, cx))
                })
                .map_err(|e| e.to_string())?;
            let took = from.elapsed();
            self.cx.run_until_parked();
            Ok(took)
        };
        (0..n).map(frame).collect()
    }
}
