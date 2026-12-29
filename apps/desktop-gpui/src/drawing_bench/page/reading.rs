//! What a push of the wheel costs on a page of Docs, to read and to write: the event's way through
//! the app and the frame after it.

use gpui::{
    HeadlessAppContext, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, TestDispatcher,
    VisualTestContext, WindowHandle, point, px,
};
use yapp_client_core::ClientHandle;

use super::{close, frame, open, report};
use crate::docs::DocEditor;
use crate::job::Jobs;

const PUSHES: usize = 600;
/// There and back again.
const TURNS_AFTER: usize = 100;
const STEP: f32 = 50.0;

/// For a page of 40 parts and one of 400.
pub(super) fn run(
    cx: &mut HeadlessAppContext,
    jobs: &Jobs,
    client: &ClientHandle,
) -> Result<(), String> {
    for parts in [40, 400] {
        println!("page of {parts} parts");
        let (window, _) = open(cx, jobs, client, &page(parts))?;
        report("the wheel, writing", &wheel(cx, window)?);
        let read = window.update(cx, |editor, window, cx| editor.read_for_bench(window, cx));
        read.map_err(|e| e.to_string())?;
        report("the wheel, reading", &wheel(cx, window)?);
        let mut same = TestAppContext::build(TestDispatcher::new(0), None);
        same.app = cx.app.clone();
        VisualTestContext::from_window(window.into(), &same).simulate_accessibility_activation();
        report(
            "the wheel, reading, with a screen reader",
            &wheel(cx, window)?,
        );
        close(cx, window.into())?;
    }
    Ok(())
}

/// What a page about a project has: headings, paragraphs, lists, and now and then a quote, a
/// piece of code or a table.
fn page(parts: usize) -> String {
    let part = |n: usize| match n % 20 {
        0 => format!("## Part {n}\n\n"),
        9 => "```rust\nfn main() {\n    println!(\"torches\");\n}\n```\n\n".to_owned(),
        14 => "> Bring **two** torches and some rope.\n\n".to_owned(),
        19 => "| Boss | Tries |\n|--|--:|\n| Zul | 12 |\n| Ash | 3 |\n\n".to_owned(),
        4..=8 => format!("- [ ] Item {n} with `code`\n\n"),
        _ => format!(
            "Words {n} with a [link](https://e.f). {}\n\n",
            super::WORDS.repeat(2)
        ),
    };
    (0..parts).map(part).collect()
}

fn wheel(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<DocEditor>,
) -> Result<Vec<std::time::Duration>, String> {
    let push = |nth: usize| {
        let by = match (nth / TURNS_AFTER).is_multiple_of(2) {
            true => -STEP,
            false => STEP,
        };
        let event = PlatformInput::Scroll(ScrollEvent {
            position: point(px(600.0), px(400.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..Default::default()
        });
        frame(cx, window.into(), |window, cx| {
            window.dispatch_event(event, cx);
        })
    };
    (0..PUSHES).map(push).collect()
}
