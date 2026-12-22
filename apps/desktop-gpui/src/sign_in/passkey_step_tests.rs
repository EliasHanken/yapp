//! The passkey button and the wait for the browser, as the keyboard and assistive
//! technology get them. No server answers: what one would say is given to the form.

use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::task::AbortHandle;
use url::Url;
use yapp_client_core::ClientConfig;

use super::*;
use crate::a11y_tree;

const SERVER: &str = "https://chat.example.org";

struct Page<'a> {
    form: Entity<SignIn>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn page(cx: &mut TestAppContext) -> Page<'_> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    // Nothing listens there: this form asks nobody.
    let config = ClientConfig::new(Url::parse("http://127.0.0.1:9").unwrap(), dir.path().into());
    let handle = rt.handle().clone();
    let (form, cx) =
        cx.add_window_view(|window, cx| SignIn::new(handle, config, None, None, window, cx));
    let mut page = Page {
        form,
        cx,
        rt,
        _dir: dir,
    };
    page.on(|f, _, cx| {
        f._asking = None;
        f.server.update(cx, |s, cx| s.set_text(SERVER, cx));
    });
    page
}

impl Page<'_> {
    fn on<R>(&mut self, f: impl FnOnce(&mut SignIn, &mut Window, &mut Context<SignIn>) -> R) -> R {
        let form = self.form.clone();
        let done = (self.cx).update(|window, cx| form.update(cx, |s, cx| f(s, window, cx)));
        self.cx.run_until_parked();
        done
    }

    fn buttons(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let buttons = tree.with_role("Button").into_iter();
        buttons.filter_map(|b| b.label.clone()).collect()
    }

    /// The passkey page open in the browser, and what waits for it.
    fn open_browser(&mut self) -> AbortHandle {
        let waiting = (self.rt.spawn(std::future::pending::<()>())).abort_handle();
        let waits = waiting.clone();
        self.on(|f, window, cx| {
            f.set_mode(Mode::Passkey, window, cx);
            let address = format!("{SERVER}/passkeys/secret-address");
            f.in_browser = Some(InBrowser::open(address, waits, cx));
            cx.notify();
        });
        waiting
    }
}

#[gpui::test]
fn the_button_is_there_only_for_the_server_that_said_yes(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let offered = |p: &mut Page| p.buttons().contains(&TITLE.to_owned());
    assert!(!offered(&mut p), "it wasn't asked yet");
    p.on(|f, _, cx| {
        f.passkeys_at = Some(SERVER.into());
        cx.notify();
    });
    assert!(offered(&mut p));
    p.on(|f, window, cx| f.set_mode(Mode::Recover, window, cx));
    assert!(
        !offered(&mut p),
        "it's a way to sign in, not to get back in"
    );
    p.on(|f, window, cx| f.set_mode(Mode::SignIn, window, cx));
    p.on(|f, _, cx| {
        f.server
            .update(cx, |s, cx| s.set_text("https://other.example.com", cx))
    });
    assert!(!offered(&mut p), "another server");
}

#[gpui::test]
fn cancelling_stops_the_wait_and_brings_the_password_back(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let waiting = p.open_browser();
    assert_eq!(p.buttons(), ["Open the page again", "Cancel"]);
    let nodes = a11y_tree::tree(p.cx).nodes;
    let shown = |text: &Option<String>| text.as_ref().is_some_and(|t| t.contains("secret-address"));
    assert!(!nodes.iter().any(|n| shown(&n.label) || shown(&n.value)));
    assert!(!waiting.is_finished());
    p.on(|f, window, cx| f.set_mode(Mode::SignIn, window, cx));
    p.rt.block_on(tokio::task::yield_now());
    let stopped = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        waiting.is_finished()
    });
    assert!(stopped, "it stopped listening");
    assert!(a11y_tree::tree(p.cx).has("PasswordInput", "Password"));
}

#[gpui::test]
fn a_failure_is_said_beside_the_password(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let waiting = p.open_browser();
    let why = "That passkey didn't work.".to_owned();
    p.on(|f, window, cx| f.passkey_answered(Err(why.clone()), window, cx));
    assert!(p.on(|f, _, _| f.mode == Mode::SignIn && f.error.as_ref() == Some(&why)));
    assert!(a11y_tree::tree(p.cx).has("PasswordInput", "Password"));
    drop(waiting);
}
