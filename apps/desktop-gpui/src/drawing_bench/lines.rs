//! What a box of lines on a panel costs (`panels/lines.rs`): 60 letters by 14 rows, which is
//! as much as it shows at once, of 200 lines and of 2,000. The page holds 200; more only come
//! once lines are live, and must cost no more.

use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, HeadlessAppContext, WindowHandle, px, size};
use yapp_protocol::lines::{Ink, Line, LineMark, Run, Sheet};

use super::{FRAMES, print};
use crate::panels::lines::LinesBox;

const LETTERS: usize = 60;
const INKS: [Ink; 6] = [
    Ink::Red,
    Ink::Green,
    Ink::Yellow,
    Ink::Blue,
    Ink::Purple,
    Ink::Teal,
];

/// Prints it for plain lines, for a new colour every four letters, and for letters that are
/// all different, which a font has to be found for: nobody writes so, but a bot may.
pub fn run() -> Result<(), String> {
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx =
        HeadlessAppContext::with_asset_source(text, std::sync::Arc::new(crate::icons::Assets));
    cx.update(|cx| {
        crate::flags::register(cx);
        crate::keys::bind_keys(cx);
    });
    for count in [200, 2_000] {
        frames(&mut cx, "plain", count, plain)?;
        frames(&mut cx, "in colours", count, colours)?;
    }
    frames(&mut cx, "all letters different", 200, different)?;
    pages(&mut cx)
}

/// Draws a new page a frame, a line longer each time as a log grows, all of it in letters that
/// have to be measured: that must cost no more than the lines in view.
fn pages(cx: &mut HeadlessAppContext) -> Result<(), String> {
    const LINES: usize = 200;
    let page = |nth: usize| sheet((nth..nth + LINES).map(different).collect());
    let window = open(cx, page(0))?;
    let mut took = Vec::with_capacity(FRAMES);
    for nth in 0..FRAMES {
        let page = [page(nth + 1)];
        let from = Instant::now();
        cx.update_window(window.into(), |view, _, cx| {
            let lines: Entity<LinesBox> = view.downcast().expect("the lines");
            lines.update(cx, |lines, cx| {
                lines.set(&page, None);
                cx.notify();
            });
        })
        .map_err(|e| e.to_string())?;
        took.push(from.elapsed());
        cx.run_until_parked();
    }
    print("lines, a new page of 200 all letters different", &took);
    Ok(())
}

fn sheet(lines: Vec<Line>) -> Sheet {
    Sheet {
        id: "log".into(),
        title: "Game log".into(),
        lines,
        ..Sheet::default()
    }
}

fn open(cx: &mut HeadlessAppContext, sheet: Sheet) -> Result<WindowHandle<LinesBox>, String> {
    cx.open_window(size(px(480.0), px(320.0)), |_, cx| {
        cx.new(|cx| {
            let mut lines = LinesBox::new(cx);
            lines.set(&[sheet], None);
            lines
        })
    })
    .map_err(|e| e.to_string())
}

/// Draws a sheet of `count` lines, each made by `line`, while it scrolls by one a frame.
fn frames(
    cx: &mut HeadlessAppContext,
    what: &str,
    count: usize,
    line: fn(usize) -> Line,
) -> Result<(), String> {
    let window = open(cx, sheet((0..count).map(line).collect()))?;
    let mut took = Vec::with_capacity(FRAMES);
    for nth in 0..FRAMES {
        let from = Instant::now();
        cx.update_window(window.into(), |view, _, cx| {
            let lines: Entity<LinesBox> = view.downcast().expect("the lines");
            lines.update(cx, |lines, cx| lines.go_to(nth % count, cx));
        })
        .map_err(|e| e.to_string())?;
        took.push(from.elapsed());
        cx.run_until_parked();
    }
    let slow = took.iter().filter(|took| **took > Duration::from_millis(4));
    let slow = slow.count();
    print(&format!("lines, {count} {what}, {slow} over 4 ms"), &took);
    Ok(())
}

/// What every frame says anew, so that nothing is drawn from what's kept.
fn words(i: usize) -> String {
    let words = format!("{i:05} saved the world in {} ms, ", i * 7 % 1_000);
    words.chars().cycle().take(LETTERS).collect()
}

fn plain(i: usize) -> Line {
    Line::plain(words(i))
}

fn colours(i: usize) -> Line {
    let words: Vec<char> = words(i).chars().collect();
    let runs = words.chunks(4).enumerate().map(|(n, words)| {
        let words: String = words.iter().collect();
        Run::inked(words, INKS[(i + n) % INKS.len()])
    });
    Line {
        text: runs.collect(),
        n: Some(i as u32),
        mark: Some(LineMark::Added),
    }
}

fn different(i: usize) -> Line {
    let letters = (0..LETTERS).map(|n| 0x4E00 + (i * LETTERS + n) as u32);
    Line::plain(letters.filter_map(char::from_u32).collect::<String>())
}
