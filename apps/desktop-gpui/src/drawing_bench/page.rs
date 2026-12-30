//! What writing in a doc costs (`docs/text_editor.rs`), in the Docs editor as it is in the app
//! and at the most a doc may hold: 50,000 characters. A letter has to be there within one
//! frame of a 60 Hz screen, 16 ms, however long the page is and wherever in it one writes.
//!
//! Each letter comes as a key does, through the window and to the text field as an input
//! method writes in it, and the time goes on until the frame with it is laid out and painted.

mod reading;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext as _, EntityInputHandler as _, Focusable as _,
    HeadlessAppContext, Keystroke, TestAppContext, TestDispatcher, VisualTestContext, Window,
    WindowHandle, px, size,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{DocEdit, DocId, DocKind, MAX_DOC_CHARS, UserId, WorkspaceId};
use yapp_protocol::docs::{DocDto, DocSummaryDto};

use super::print;
use crate::docs::{DocEditor, Subject};
use crate::job::Jobs;
use crate::theme::Theme;

const LETTERS: usize = 300;
/// A page is opened anew this many times.
const OPENED: usize = 20;
/// What a frame of a 60 Hz screen may take.
const FRAME: Duration = Duration::from_millis(16);
const WORDS: &str = "the raid starts at nine and everyone brings two torches, some rope and ";

/// Prints it for a page of many short lines, as lists are, one of long paragraphs, one with
/// Markdown in every line, and one that is a single paragraph, which nobody writes but which
/// can be pasted.
pub fn run() -> Result<(), String> {
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_asset_source(text, Arc::new(crate::icons::Assets));
    cx.update(|cx| {
        crate::flags::register(cx);
        crate::keys::bind_keys(cx);
    });
    let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let cache = folder.path().join("cache.db");
    let client = rt.block_on(ClientHandle::open_offline(&cache, UserId::new()));
    let client = client.map_err(|e| e.to_string())?;
    let jobs = Jobs::on(rt.handle());
    for (name, text) in [
        ("2,000 lines", lines(2_000, |_| "")),
        ("60 long paragraphs", lines(60, |_| "")),
        ("2,000 lines of Markdown", lines(2_000, marks)),
        ("one paragraph", lines(1, |_| "")),
    ] {
        page(&mut cx, &jobs, &client, name, &text)?;
    }
    reading::run(&mut cx, &jobs, &client)?;
    edits(&lines(2_000, |_| ""))
}

/// A text as long as may be, less the letters that are written here, in `count` lines that
/// each start with a `mark`.
fn lines(count: usize, mark: fn(usize) -> &'static str) -> String {
    let long = (MAX_DOC_CHARS - 4 * LETTERS) / count - 1;
    let line = |n: usize| {
        let words = mark(n).chars().chain(WORDS.chars().cycle().skip(n % 40));
        words.take(long).collect::<String>()
    };
    (0..count).map(line).collect::<Vec<_>>().join("\n")
}

fn marks(n: usize) -> &'static str {
    [
        "# ",
        "- **a** ",
        "> *b* ",
        "- [ ] `c` ",
        "[d](https://e.f) ",
    ][n % 5]
}

fn page(
    cx: &mut HeadlessAppContext,
    jobs: &Jobs,
    client: &ClientHandle,
    name: &str,
    text: &str,
) -> Result<(), String> {
    let chars = text.chars().count();
    println!("page of {name}, {chars} characters");
    let open = |cx: &mut HeadlessAppContext| open(cx, jobs, client, text);
    let mut took = Vec::new();
    for _ in 0..OPENED {
        let (window, one) = open(cx)?;
        took.push(one);
        close(cx, window.into())?;
    }
    report("opened", &took);
    let (window, _) = open(cx)?;
    for (place, at) in [("start", 0), ("middle", chars / 2), ("end", chars)] {
        caret(cx, window, at)?;
        report(&format!("a letter at the {place}"), &letters(cx, window)?);
    }
    caret(cx, window, 0)?;
    report("a page down", &keys(cx, window, "pagedown", 60)?);
    report("a line up", &keys(cx, window, "up", LETTERS)?);
    // The same app, for what GPUI lets only a test's window do.
    let mut same = TestAppContext::build(TestDispatcher::new(0), None);
    same.app = cx.app.clone();
    same.background_executor = cx.background_executor.clone();
    same.foreground_executor = cx.foreground_executor.clone();
    let mut width = Vec::new();
    for n in 0..OPENED {
        let from = Instant::now();
        // Narrower than the column, so that all of the text wraps anew.
        same.simulate_window_resize(window.into(), size(px(600.0 - n as f32), px(800.0)));
        width.push(from.elapsed() + frame(cx, window.into(), |window, _| window.refresh())?);
    }
    report("another width", &width);
    // The page is told to a screen reader as well.
    VisualTestContext::from_window(window.into(), &same).simulate_accessibility_activation();
    caret(cx, window, chars / 2)?;
    let read = letters(cx, window)?;
    report("a letter in the middle, with a screen reader", &read);
    close(cx, window.into())
}

/// A window with `text` to write in, and how long until it was drawn.
fn open(
    cx: &mut HeadlessAppContext,
    jobs: &Jobs,
    client: &ClientHandle,
    text: &str,
) -> Result<(WindowHandle<DocEditor>, Duration), String> {
    let from = Instant::now();
    let (jobs, client, doc) = (jobs.clone(), client.clone(), doc(text));
    let window = cx.open_window(size(px(1200.0), px(800.0)), |window, cx| {
        let subject = Subject::Change(Box::new(doc));
        let theme = Theme::load(true);
        let editor = cx.new(|cx| DocEditor::new(jobs, client, theme, subject, window, cx));
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    let took = from.elapsed();
    cx.run_until_parked();
    window.map(|w| (w, took)).map_err(|e| e.to_string())
}

fn doc(text: &str) -> DocDto {
    DocDto {
        summary: DocSummaryDto {
            id: DocId::new(),
            workspace_id: WorkspaceId::new(),
            kind: DocKind::Page,
            parent: None,
            closed: false,
            may_change: Some(true),
            may_delete: None,
            title: "Raids".into(),
            version: 1,
            changed_by: None,
            changed_at: time::OffsetDateTime::UNIX_EPOCH,
            authors: Vec::new(),
            more_authors: 0,
        },
        text: text.into(),
        number: None,
    }
}

/// Does `one` to the window and draws what changed: how long both took.
fn frame(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    one: impl FnOnce(&mut Window, &mut App),
) -> Result<Duration, String> {
    let from = Instant::now();
    // What changed is drawn as the update ends.
    cx.update_window(window, |_, window, cx| one(window, cx))
        .map_err(|e| e.to_string())?;
    let took = from.elapsed();
    cx.run_until_parked();
    Ok(took)
}

fn close(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Result<(), String> {
    frame(cx, window, |window, _| window.remove_window()).map(|_| ())
}

fn caret(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<DocEditor>,
    at: usize,
) -> Result<(), String> {
    let set = window.update(cx, |editor, window, cx| {
        editor.text_for_bench().clone().update(cx, |text, cx| {
            text.set_selected_text_range(at..at, window, cx);
        })
    });
    set.map_err(|e| e.to_string())?;
    // Two frames, until what's around it is measured and in view.
    for _ in 0..2 {
        frame(cx, window.into(), |window, _| window.refresh())?;
    }
    Ok(())
}

/// Writes words where the caret is, a letter a frame, and says so if one didn't go in.
fn letters(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<DocEditor>,
) -> Result<Vec<Duration>, String> {
    let long = |cx: &mut HeadlessAppContext| {
        let long = window.update(cx, |e, _, cx| e.text_for_bench().read(cx).chars());
        long.map_err(|e| e.to_string())
    };
    let before = long(cx)?;
    let write = |c: char| {
        let key = Keystroke {
            key: if c == ' ' { "space".into() } else { c.into() },
            key_char: Some(c.into()),
            ..Keystroke::default()
        };
        frame(cx, window.into(), |window, cx| {
            window.dispatch_keystroke(key, cx);
        })
    };
    let took = WORDS.chars().cycle().take(LETTERS).map(write).collect();
    match long(cx)? - before {
        LETTERS => took,
        n => Err(format!("{n} of {LETTERS} letters went in")),
    }
}

fn keys(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<DocEditor>,
    key: &'static str,
    n: usize,
) -> Result<Vec<Duration>, String> {
    let key = Keystroke::parse(key).map_err(|e| e.to_string())?;
    let press = |_| {
        frame(cx, window.into(), |window, cx| {
            window.dispatch_keystroke(key.clone(), cx);
        })
    };
    (0..n).map(press).collect()
}

fn report(what: &str, took: &[Duration]) {
    let late = took.iter().filter(|took| **took > FRAME).count();
    print(&format!("  {what}, {late} over 16 ms"), took);
}

/// The rule for writing together (`yapp_domain::DocEdit`), for one letter in the middle.
fn edits(text: &str) -> Result<(), String> {
    let middle = text.chars().count() / 2;
    let (letter, next) = (
        DocEdit::replacing(middle, 0, "a"),
        DocEdit::replacing(middle + 1, 0, "b"),
    );
    let theirs = DocEdit::replacing(10, 3, "their words");
    println!("one letter as an edit, on 2,000 lines");
    let time = |what: &str, one: &dyn Fn() -> bool| {
        let took: Vec<Duration> = (0..LETTERS)
            .map(|_| {
                let from = Instant::now();
                std::hint::black_box(one());
                from.elapsed()
            })
            .collect();
        report(what, &took);
    };
    time("apply", &|| letter.apply(text).is_ok());
    time("undoing", &|| letter.undoing(text).is_ok());
    time("then", &|| letter.then(&next).is_empty());
    time("past each other", &|| {
        DocEdit::past_each_other(&theirs, &letter).0.is_empty()
    });
    let after = letter.apply(text).map_err(|e| e.to_string())?;
    time("between two texts", &|| {
        DocEdit::between(text, &after).is_empty()
    });
    Ok(())
}
