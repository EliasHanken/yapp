//! What form views share: labelled fields and Tab / Shift+Tab between them. Buttons
//! are in `ui::button`.

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, actions, div, prelude::FluentBuilder as _, px,
};

use yapp_domain::NewPassword;

use crate::errors;
use crate::icons::{Icon, icon};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::focus::{reachable, says_disabled};
use crate::ui::note::note;

actions!(yapp_form, [FocusNextField, FocusPrevField]);

/// Add this to a form's `key_context` so Tab moves between its fields.
pub const KEY_CONTEXT: &str = "Form";

/// Tab (`forward`) or Shift+Tab inside a dialog whose root tracks `scope`: to the next
/// or previous control, wrapping round inside the dialog instead of reaching what's
/// behind it.
pub fn step_focus_within(scope: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let step = |window: &mut Window, cx: &mut App, ahead: bool| match ahead {
        true => window.focus_next(cx),
        false => window.focus_prev(cx),
    };
    step(window, cx, forward);
    if scope.contains_focused(window, cx) {
        return;
    }
    // Out of the dialog: we were on its last control (its first, going back). Walk back
    // through it to the control before it, then one step on: its first (or last).
    // GPUI has no tab groups to ask instead; each step only moves focus, which is
    // reported once, when the window next draws.
    let mut entered = false;
    for _ in 0..MAX_TAB_STOPS {
        step(window, cx, !forward);
        let inside = scope.contains_focused(window, cx);
        if entered && !inside {
            step(window, cx, forward);
            return;
        }
        entered |= inside;
    }
    // A dialog with no controls, or one this didn't find: keep focus on the dialog.
    window.focus(scope, cx);
}

/// [`step_focus_within`] several places, drawn apart, that are gone through as one: from the
/// last control of one to the first of the next. One with no controls, or that isn't drawn
/// now, is passed by.
pub fn step_focus_round(places: &[&FocusHandle], forward: bool, window: &mut Window, cx: &mut App) {
    let on = |window: &Window, cx: &App| places.iter().position(|p| p.contains_focused(window, cx));
    let from = on(window, cx);
    match forward {
        true => window.focus_next(cx),
        false => window.focus_prev(cx),
    }
    let to = on(window, cx);
    if to.is_some() && to == from {
        return;
    }
    let n = places.len();
    let from = from.unwrap_or(if forward { n - 1 } else { 0 });
    for step in 1..=n {
        let at = match forward {
            true => from + step,
            false => from + n - step,
        };
        let place = places[at % n];
        if enter(place, forward, window, cx) {
            return;
        }
    }
    window.focus(places[0], cx);
}

/// To the first control in `place`, or its last going back, if it has any.
fn enter(place: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) -> bool {
    window.focus(place, cx);
    window.focus_next(cx);
    if !place.contains_focused(window, cx) || place.is_focused(window) {
        return false;
    }
    if !forward {
        for _ in 0..MAX_TAB_STOPS {
            window.focus_next(cx);
            if !place.contains_focused(window, cx) {
                break;
            }
        }
        window.focus_prev(cx);
    }
    true
}

/// The most tab stops [`step_focus_within`] walks through.
const MAX_TAB_STOPS: usize = 512;

/// Make `dialog` a dialog whose root tracks `scope`: Tab and Shift+Tab walk through its
/// controls and wrap round inside it (see [`step_focus_within`]). Focus `scope` when it
/// opens so the keys reach it. For what covers the window: on a page among the rest of it
/// (For you, Friends), whoever goes by the keyboard would be caught.
///
/// Only controls with a focus handle are tab stops: a [`TextInput`], an element with
/// `track_focus`, or one with an id made [`reachable`] (or `.focusable()`).
/// `.tab_stop(true)` alone gives an element no handle, so Tab passes it by (#118, #177).
pub fn trap_focus(dialog: Stateful<Div>, scope: &FocusHandle) -> Stateful<Div> {
    let (next, prev) = (scope.clone(), scope.clone());
    dialog
        .key_context(KEY_CONTEXT)
        .track_focus(scope)
        .on_action(move |_: &FocusNextField, window, cx| step_focus_within(&next, true, window, cx))
        .on_action(move |_: &FocusPrevField, window, cx| {
            step_focus_within(&prev, false, window, cx)
        })
}

/// [`trap_focus`], but from its last control Tab goes on to `over`, what lies over the dialog
/// and may want an answer. Whoever draws that brings the keys back ([`step_focus_round`]).
pub fn trap_focus_with(
    dialog: Stateful<Div>,
    scope: &FocusHandle,
    over: &[FocusHandle],
) -> Stateful<Div> {
    let round = |forward| {
        let places: Vec<_> = std::iter::once(scope).chain(over).cloned().collect();
        move |window: &mut Window, cx: &mut App| {
            step_focus_round(&places.iter().collect::<Vec<_>>(), forward, window, cx)
        }
    };
    let (next, prev) = (round(true), round(false));
    dialog
        .key_context(KEY_CONTEXT)
        .track_focus(scope)
        .on_action(move |_: &FocusNextField, window, cx| next(window, cx))
        .on_action(move |_: &FocusPrevField, window, cx| prev(window, cx))
}

/// A labelled text field. The label also names the input for assistive technology.
pub fn field(
    label: &'static str,
    input: &Entity<TextInput>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    framed(label, input, None, t, window, cx)
}

/// [`field`] with a control at its end, inside the frame.
pub fn field_ending(
    label: &'static str,
    input: &Entity<TextInput>,
    end: AnyElement,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    framed(label, input, Some(end), t, window, cx)
}

fn framed(
    label: &'static str,
    input: &Entity<TextInput>,
    end: Option<AnyElement>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let c = t.colors;
    input.update(cx, |input, cx| input.set_label(label, cx));
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .child(
            div()
                .text_size(px(t.size.small))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .child(
            // Only the frame: the input inside is the field assistive technology sees.
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(if focused { c.focus_ring } else { c.line })
                .bg(c.bg)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(div().flex_1().min_w_0().child(input.clone()))
                .children(end),
        )
}

/// Why `password` can't be chosen as a password (`confirm` is the second entry), checked
/// before asking the server.
pub fn check_new_password(password: &str, confirm: &str) -> Result<(), String> {
    NewPassword::parse(password).map_err(|e| errors::sentence(&e.to_string()))?;
    if password != confirm {
        return Err("The passwords don't match.".into());
    }
    Ok(())
}

/// Why `invite` can't be sent yet: nothing was pasted. Anything else is left to the
/// client, which tells a mistyped invite from one the server turns down.
pub fn check_invite(invite: &str) -> Result<(), String> {
    if invite.trim().is_empty() {
        return Err("Paste the invite link you were sent.".into());
    }
    Ok(())
}

/// Why `code` can't be sent yet: nothing typed, or not the shape of a recovery code
/// (`yapp_r_` and 16 letters and digits, in any case, dashes and spaces left out).
pub fn check_recovery_code(code: &str) -> Result<(), String> {
    if code.trim().is_empty() {
        return Err("Enter one of your recovery codes.".into());
    }
    if yapp_protocol::recovery::canonical(code).is_none() {
        return Err("That doesn't look like a recovery code. They start with yapp_r_.".into());
    }
    Ok(())
}

/// What a two-step code field keeps of what was typed or pasted: its digits, six at
/// most. Apps show `123 456`; the space, and anything else, is dropped.
pub fn code_digits(typed: &str) -> String {
    typed
        .chars()
        .filter(char::is_ascii_digit)
        .take(yapp_client_core::two_factor::CODE_DIGITS)
        .collect()
}

#[cfg(test)]
mod code_digits_tests {
    use super::code_digits;

    #[test]
    fn a_code_field_keeps_six_ascii_digits() {
        assert_eq!(code_digits("123 456"), "123456");
        assert_eq!(code_digits("12a3"), "123");
        assert_eq!(code_digits("1234567"), "123456");
        assert_eq!(code_digits("１２３"), "", "only ASCII digits");
    }
}

#[cfg(test)]
mod recovery_code_tests {
    use super::check_recovery_code;

    #[test]
    fn a_recovery_code_is_checked_before_it_is_sent() {
        assert!(check_recovery_code("  ").is_err());
        assert!(check_recovery_code("yapp_i_abc").is_err());
        assert!(check_recovery_code("yapp_r_7kq2 m9xd 0a1b c3ef").is_ok());
    }
}

/// A small text button. Its text names it; a symbol (like "×") needs an `.aria_label`.
pub fn link(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    color: gpui::Hsla,
    t: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .map(reachable)
        .text_size(px(t.size.small))
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(|s| s.underline())
        .child(label)
}

/// One option of a small choice shown as cards side by side (such as Public / Private):
/// an icon, a title and a one-line hint; the chosen one is outlined in the accent.
pub fn choice_card(
    id: &'static str,
    glyph: Icon,
    title: &'static str,
    hint: SharedString,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let hover = t.colors.hover;
    drawn_choice(id, glyph, title, hint, chosen, t)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

/// The same for an option that can't be chosen, whose hint says why. The keys still get to it,
/// so that's read out too.
pub fn choice_card_off(
    id: &'static str,
    glyph: Icon,
    title: &'static str,
    hint: SharedString,
    t: &Theme,
) -> Stateful<Div> {
    says_disabled(drawn_choice(id, glyph, title, hint, false, t))
        .border_dashed()
        .cursor_default()
}

fn drawn_choice(
    id: &'static str,
    glyph: Icon,
    title: &'static str,
    hint: SharedString,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let tint = if chosen { c.accent } else { c.muted };
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(title)
        .aria_description(hint.clone())
        .aria_toggled(chosen.into())
        .map(reachable)
        .flex_1()
        .min_w_0()
        .flex()
        .items_start()
        .gap(Theme::space(2))
        .p(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(if chosen { c.accent } else { c.line })
        .when(chosen, |d| d.bg(c.selected))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(div().pt(px(1.0)).child(icon(glyph, 16.0, tint)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if chosen { c.text } else { c.muted })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(hint),
                ),
        )
}

/// How far an icon button's glyph sits inside its box.
pub const ICON_INSET: f32 = (crate::theme::LAYOUT.icon_button - crate::theme::LAYOUT.icon) / 2.0;

/// A dialog's top: its title with its close button (made by the caller, with its click
/// handler) on the right, and an optional line under them across the full width. The
/// button's cross, not its hover box, lines up with the content's right edge.
pub fn dialog_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    close: Stateful<Div>,
    t: &Theme,
) -> Div {
    drawn_dialog_header(title, None, close, t).children(subtitle.map(|line| note(line, t)))
}

/// The same with its line only drawn, for a dialog that says it in its own description.
pub fn drawn_dialog_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    close: Stateful<Div>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(t.size.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(close.flex_none().mr(px(-ICON_INSET))),
        )
        .when_some(subtitle, |d, line| {
            d.child(div().text_color(t.colors.muted).child(line))
        })
}

/// `sections` with a thin line between each.
pub fn with_dividers(sections: impl IntoIterator<Item = AnyElement>, t: &Theme) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for (i, section) in sections.into_iter().enumerate() {
        if i > 0 {
            out.push(div().h(px(1.0)).bg(t.colors.line).into_any_element());
        }
        out.push(section);
    }
    out
}

#[cfg(test)]
pub(crate) mod testing {
    //! Helpers for testing a view with an offline client, and a dialog's keyboard
    //! walk (#177).

    use gpui::{AnyWindowHandle, AppContext as _, FocusHandle, TestAppContext, VisualTestContext};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use yapp_client_core::ClientHandle;
    use yapp_domain::UserId;

    /// Press the button drawn as `selector` where it is, as GPUI does for a press through
    /// accessibility.
    pub(crate) fn press(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }

    /// A client with an empty cache and no network, the runtime it runs on, and the
    /// folder its cache lives in. Keep all three for the length of the test.
    ///
    /// The runtime has no threads of its own: a view's jobs wait until the test runs
    /// them ([`run_jobs_until`]), on the test's thread. On a worker thread, a job that
    /// ended after its task started waiting would wake that task from there, which
    /// GPUI's test scheduler fails the test for as non-determinism (on slow runners).
    pub(crate) fn offline_client() -> (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir) {
        offline_client_with(|_| async {})
    }

    /// [`offline_client`], with its cache first filled by `prepare` (given the cache,
    /// as last time's run would have left it).
    pub(crate) fn offline_client_with<F: std::future::Future<Output = ()>>(
        prepare: impl FnOnce(yapp_client_core::cache::Cache) -> F,
    ) -> (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("cache.db");
        let cache = yapp_client_core::cache::Cache::open(&path).expect("a cache");
        let last_time = cache.clone();
        rt.block_on(prepare(cache));
        // Closed, not only dropped: SQLite may refuse to open what is still closing.
        rt.block_on(last_time.close());
        let client = rt
            .block_on(ClientHandle::open_offline(&path, UserId::new()))
            .expect("an offline client");
        (rt, client, dir)
    }

    /// What was asked of [`serve`].
    pub(crate) struct Asked {
        pub method: String,
        pub path: String,
        pub body: String,
    }

    impl Asked {
        /// The request in `got`, once it's all there.
        fn whole(got: &[u8]) -> Option<Asked> {
            // The body may be a file's bytes.
            let end = got.windows(4).position(|w| w == b"\r\n\r\n")?;
            let (head, body) = (std::str::from_utf8(&got[..end]).ok()?, &got[end + 4..]);
            let length = (head.lines())
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, n)| n.trim().parse().expect("a length"));
            let mut words = head.split(' ').map(str::to_owned);
            let (method, path) = (words.next()?, words.next()?);
            (body.len() >= length).then(|| Asked {
                method,
                path,
                body: String::from_utf8_lossy(body).into_owned(),
            })
        }
    }

    /// A server on this computer, for a client a test gives its address: every request to
    /// `listener` gets the status and body (text, or a file's bytes) `answer` comes to. None
    /// waits for another.
    pub(crate) async fn serve<A, B>(
        listener: tokio::net::TcpListener,
        answer: impl Fn(Asked) -> A + Clone + Send + 'static,
    ) where
        A: Future<Output = (u16, B)> + Send + 'static,
        B: Into<Vec<u8>> + Send,
    {
        while let Ok((mut socket, _)) = listener.accept().await {
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let asked = loop {
                    let mut part = [0u8; 4096];
                    let n = socket.read(&mut part).await.unwrap_or(0);
                    got.extend_from_slice(&part[..n]);
                    match Asked::whole(&got) {
                        Some(asked) => break asked,
                        None if n == 0 => return,
                        None => {}
                    }
                };
                let (status, body) = answer(asked).await;
                let body: Vec<u8> = body.into();
                let head = format!(
                    "HTTP/1.1 {status} Told\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(&[head.as_bytes(), &body].concat()).await;
            });
        }
    }

    /// [`offline_client`], whose requests go to a server on this computer that answers with
    /// `answer` ([`serve`]) while the runtime runs.
    pub(crate) fn client_served<A>(
        answer: impl Fn(Asked) -> A + Clone + Send + 'static,
    ) -> (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir)
    where
        A: Future<Output = (u16, String)> + Send + 'static,
    {
        let (rt, _, dir) = offline_client();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
        let listener = listener.expect("a port");
        let origin = format!("http://{}", listener.local_addr().expect("its address"));
        rt.spawn(serve(listener, answer));
        let (cache, origin) = (dir.path().join("served.db"), origin.parse());
        let origin = origin.expect("an address");
        let client = ClientHandle::open_offline_at(&cache, UserId::new(), origin);
        (rt, client.expect("a client"), dir)
    }

    /// Closes a test's window when it's dropped, and lets go of what was in it. A test's own
    /// type has it after its views and before the runtime. GPUI keeps the context of
    /// `add_window_view` for good, and with it an open window: its client, with a cache and a
    /// runtime. All tests run in one program, which came to hold 23,000 files open
    /// that way, and macOS starts no other program with a pipe numbered 10,240 or higher ("Bad
    /// file descriptor").
    pub(crate) struct ClosesWindow {
        cx: TestAppContext,
        window: AnyWindowHandle,
    }

    impl ClosesWindow {
        pub fn of(cx: &mut VisualTestContext) -> Self {
            let window = cx.update(|window, _| window.window_handle());
            ClosesWindow {
                cx: (**cx).clone(),
                window,
            }
        }
    }

    impl Drop for ClosesWindow {
        fn drop(&mut self) {
            // A test that failed has said why: a second panic here would end them all.
            if std::thread::panicking() {
                return;
            }
            // The test may have closed it.
            let _ = (self.cx).update_window(self.window, |_, window, _| window.remove_window());
            self.cx.run_until_parked();
        }
    }

    /// Tab as the shell takes it, for a page tested without the shell around it.
    pub(crate) fn step(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
    }

    /// Press Tab `presses` times and say what had focus after each, checking that focus
    /// never leaves `dialog`.
    pub(crate) fn tab_stops(
        cx: &mut VisualTestContext,
        dialog: &FocusHandle,
        presses: usize,
    ) -> Vec<FocusHandle> {
        (0..presses)
            .map(|i| {
                cx.simulate_keystrokes("tab");
                cx.update(|window, cx| {
                    assert!(
                        dialog.contains_focused(window, cx),
                        "Tab {} left the dialog",
                        i + 1
                    );
                    window.focused(cx).expect("something has focus")
                })
            })
            .collect()
    }

    /// How many different controls `stops` reached.
    pub(crate) fn distinct(stops: &[FocusHandle]) -> usize {
        let mut seen: Vec<&FocusHandle> = Vec::new();
        for stop in stops {
            if !seen.contains(&stop) {
                seen.push(stop);
            }
        }
        seen.len()
    }

    /// Run `rt`'s jobs, then the tasks waiting on them, until `done` says so. Both run
    /// here, on the test's thread. Gives up, and says so, only after far longer than any
    /// job takes: on a busy machine one may take seconds.
    pub(crate) fn run_jobs_until(
        rt: &tokio::runtime::Runtime,
        cx: &mut VisualTestContext,
        mut done: impl FnMut(&mut VisualTestContext) -> bool,
    ) -> bool {
        let give_up = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            cx.run_until_parked();
            if done(cx) {
                return true;
            }
            if std::time::Instant::now() > give_up {
                return false;
            }
            rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
        }
    }

    /// The same for a second, for what isn't to happen. By the clock: Windows takes 16 ms for
    /// each 5, so 200 rounds were over three seconds there. On a machine so busy that a round
    /// takes long, 50 in any case.
    pub(crate) fn run_jobs(rt: &tokio::runtime::Runtime, cx: &mut VisualTestContext) {
        let began = std::time::Instant::now();
        let mut rounds = 0;
        run_jobs_until(rt, cx, |_| {
            rounds += 1;
            rounds > 50 && began.elapsed() >= std::time::Duration::from_secs(1)
        });
    }

    mod tests {
        use std::cell::Cell;
        use std::rc::Rc;

        use gpui::TestAppContext;

        use super::*;

        /// A job that ends after the task awaiting it has started waits for the test to
        /// run it, and then wakes that task on the test's own thread.
        #[gpui::test]
        fn a_job_wakes_its_task_on_the_tests_thread(cx: &mut TestAppContext) {
            let (rt, _client, _dir) = offline_client();
            let cx = cx.add_empty_window();
            let job = rt.spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            });
            let ended = Rc::new(Cell::new(false));
            let seen = ended.clone();
            cx.spawn(async move |_| {
                job.await.expect("the job ran");
                seen.set(true);
            })
            .detach();
            cx.run_until_parked();
            assert!(!ended.get(), "the task is waiting on the job");
            assert!(run_jobs_until(&rt, cx, |_| ended.get()), "the job ended");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::icon_button::icon_button;
    use gpui::{AppContext as _, Context, Render, TestAppContext, point, size};

    struct Header;

    impl Render for Header {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .w(px(360.))
                .debug_selector(|| "content".into())
                .child(dialog_header(
                    "New workspace",
                    Some(
                        "A home for your group, with its own channels and members, and more."
                            .into(),
                    ),
                    icon_button("close", Icon::Close, "Close", &t)
                        .debug_selector(|| "close".into()),
                    &t,
                ))
        }
    }

    #[gpui::test]
    fn a_dialogs_line_is_there_for_a_screen_reader_once(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Header);
        let tree = crate::a11y_tree::tree(cx);
        let line = "A home for your group, with its own channels and members, and more.";
        assert!(tree.has("Note", line));
        assert_eq!(tree.times_said(line), 1);
    }

    struct Fields {
        username: Entity<TextInput>,
    }

    impl Render for Fields {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .child(field("Username", &self.username, &t, window, cx))
                .child(crate::ui::button::primary_button("save", "Save", true, &t))
                .child(crate::ui::button::secondary_button("cancel", "Cancel", &t))
                .child(link("forgot", "Forgot it?", t.colors.accent_text, &t))
        }
    }

    fn fields(cx: &mut TestAppContext) -> crate::a11y_tree::A11yTree {
        let (_, cx) = cx.add_window_view(|_, cx| Fields {
            username: cx.new(|cx| {
                let colors = crate::shell::input_colors(&Theme::load(true));
                TextInput::new("ada", colors, cx).with_text("grace")
            }),
        });
        crate::a11y_tree::tree(cx)
    }

    #[gpui::test]
    fn a_field_is_one_text_input_named_by_its_label(cx: &mut TestAppContext) {
        let tree = fields(cx);
        let input = tree.one("TextInput");
        assert_eq!(input.label.as_deref(), Some("Username"));
        assert_eq!(input.value.as_deref(), Some("grace"));
    }

    #[gpui::test]
    fn form_buttons_are_named_by_their_text(cx: &mut TestAppContext) {
        let tree = fields(cx);
        for name in ["Save", "Cancel", "Forgot it?"] {
            assert_eq!(tree.labelled(name).role, "Button");
        }
    }

    #[gpui::test]
    fn a_long_subtitle_wraps_and_keeps_the_close_button_inside(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let view = cx.new(|_| Header);
        cx.draw(
            point(px(0.), px(0.)),
            size(px(800.), px(400.)),
            move |_, _| view.into_any_element(),
        );

        let content = cx.debug_bounds("content").expect("drawn");
        let close = cx.debug_bounds("close").expect("drawn");
        assert_eq!(
            close.right() - px(ICON_INSET),
            content.right(),
            "the cross ends at the content's edge"
        );
    }

    /// Controls behind a dialog and in it, in tab order: behind, dialog (first, last),
    /// behind.
    struct Trapped {
        scope: FocusHandle,
        first: FocusHandle,
        last: FocusHandle,
        behind: [FocusHandle; 2],
    }

    impl Render for Trapped {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let stop = |id: &'static str, h: &FocusHandle| {
                div().id(id).track_focus(h).w(px(20.)).h(px(20.))
            };
            div()
                .child(stop("behind-0", &self.behind[0]))
                .child(
                    div()
                        .id("dialog")
                        .track_focus(&self.scope)
                        .child(stop("first", &self.first))
                        .child(stop("last", &self.last)),
                )
                .child(stop("behind-1", &self.behind[1]))
        }
    }

    #[gpui::test]
    fn tab_stays_inside_a_dialog(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| Trapped {
            scope: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            last: cx.focus_handle().tab_stop(true),
            behind: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
        });
        cx.run_until_parked();
        let focused = |cx: &mut gpui::VisualTestContext, pick: fn(&Trapped) -> &FocusHandle| {
            cx.update(|window, cx| pick(view.read(cx)).is_focused(window))
        };
        cx.update(|window, cx| {
            let t = view.read(cx);
            window.focus(&t.last.clone(), cx);
        });
        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, true, window, cx);
        });
        assert!(
            focused(cx, |t| &t.first),
            "Tab from the last wraps to the first"
        );

        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, false, window, cx);
        });
        assert!(
            focused(cx, |t| &t.last),
            "Shift+Tab from the first wraps to the last"
        );

        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, false, window, cx);
        });
        assert!(focused(cx, |t| &t.first), "and inside, it just steps");
    }

    /// A dialog shaped like Settings (#118), with a control behind it: a menu entry, a
    /// one-line field, a multi-line one and a button, in that tab order.
    struct Dialog {
        scope: FocusHandle,
        menu: FocusHandle,
        name: Entity<TextInput>,
        bio: Entity<TextInput>,
    }

    impl Render for Dialog {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let stop = |id: &'static str| {
                div()
                    .id(id)
                    .focusable()
                    .tab_stop(true)
                    .w(px(20.))
                    .h(px(20.))
            };
            div().child(stop("behind")).child(
                trap_focus(div().id("dialog"), &self.scope)
                    .child(stop("menu").track_focus(&self.menu))
                    .child(self.name.clone())
                    .child(self.bio.clone())
                    .child(crate::ui::button::primary_button("save", "Save", true, &t).focusable()),
            )
        }
    }

    /// What has focus in `view`'s window, by the name the test gave it.
    fn focused_in(view: &Entity<Dialog>, cx: &mut gpui::VisualTestContext) -> &'static str {
        cx.update(|window, cx| {
            let d = view.read(cx);
            if d.scope.is_focused(window) {
                return "dialog";
            }
            if d.name.focus_handle(cx).is_focused(window) {
                return "name";
            }
            if d.bio.focus_handle(cx).is_focused(window) {
                return "bio";
            }
            if d.menu.is_focused(window) {
                return "menu";
            }
            match window.focused(cx) {
                None => "nothing",
                // The only other control in it.
                Some(_) if d.scope.contains_focused(window, cx) => "save",
                Some(_) => "behind",
            }
        })
    }

    #[gpui::test]
    fn tab_walks_every_control_in_a_dialog_and_wraps_inside_it(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let colors = crate::shell::input_colors(&Theme::load(true));
            let name = cx.new(|cx| TextInput::new("Name", colors, cx));
            let bio = cx.new(|cx| TextInput::new("Bio", colors, cx).multiline(4));
            Dialog {
                scope: cx.focus_handle(),
                menu: cx.focus_handle().tab_stop(true),
                name,
                bio,
            }
        });
        cx.run_until_parked();
        // Opening the dialog focuses the dialog itself, as Settings does.
        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            window.focus(&scope, cx);
        });
        cx.run_until_parked();

        let mut walked = Vec::new();
        for _ in 0..5 {
            cx.simulate_keystrokes("tab");
            walked.push(focused_in(&view, cx));
        }
        assert_eq!(
            walked,
            ["menu", "name", "bio", "save", "menu"],
            "Tab reaches the menu, both fields (out of the multi-line one too) and the \
             button, then wraps to the menu without reaching what's behind"
        );

        cx.simulate_keystrokes("tab tab");
        assert_eq!(focused_in(&view, cx), "bio");
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(
            focused_in(&view, cx),
            "name",
            "Shift+Tab leaves the bio too"
        );
    }

    #[test]
    fn a_new_password_is_checked_for_length_and_typos_before_sending() {
        assert_eq!(
            check_new_password("short", "short"),
            Err("Password must be at least 8 characters.".into())
        );
        assert_eq!(
            check_new_password("long enough", "long enuogh"),
            Err("The passwords don't match.".into())
        );
        assert_eq!(check_new_password("long enough", "long enough"), Ok(()));
    }

    #[test]
    fn an_empty_invite_asks_for_the_link_before_sending() {
        assert_eq!(
            check_invite("  "),
            Err("Paste the invite link you were sent.".into())
        );
        assert_eq!(check_invite("yapp_i_abc"), Ok(()));
    }
}
