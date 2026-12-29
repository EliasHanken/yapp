//! The passkey button and the wait for the browser, as the keyboard and assistive
//! technology get them. No server answers: what one would say is given to the form.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::task::AbortHandle;
use url::Url;

use super::super::{SignedIn, TooOld};
use super::*;
use crate::a11y_tree;
use crate::form::testing::offline_client;
use crate::servers::Servers;

const SERVER: &str = "https://chat.example.org";

fn server() -> Url {
    SERVER.parse().unwrap()
}

struct Page<'a> {
    form: Entity<SignIn>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn page(cx: &mut TestAppContext) -> Page<'_> {
    cx.update(crate::keys::bind_keys);
    // Its jobs run here, on the test's thread, and only when a test runs them (`until`): one
    // that ends on a thread of its own would wake the form in the middle of a test.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    // Nothing listens there: this form asks nobody.
    let nowhere = Url::parse("http://127.0.0.1:9").unwrap();
    let servers = Servers::new(Some(nowhere), dir.path().into());
    let handle = crate::job::Jobs::on(rt.handle());
    let (form, cx) =
        cx.add_window_view(|window, cx| SignIn::new(handle, servers, None, None, window, cx));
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

    /// The buttons Tab reaches from here, in order, until one comes round again.
    fn tabbed(&mut self) -> Vec<String> {
        let mut reached = Vec::new();
        for _ in 0..20 {
            self.cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(self.cx);
            let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
            let Some(label) = on.and_then(|n| n.label.clone()) else {
                continue;
            };
            if reached.first() == Some(&label) {
                break;
            }
            reached.push(label);
        }
        reached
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
    let offered = |p: &mut Page| p.buttons().contains(&USE.to_owned());
    assert!(!offered(&mut p), "it wasn't asked yet");
    p.on(|f, _, cx| {
        f.passkeys_at = Some(server());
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
fn tab_reaches_every_button(cx: &mut TestAppContext) {
    let mut p = page(cx);
    p.on(|f, _, cx| {
        f.passkeys_at = Some(server());
        cx.notify();
    });
    let form = p.tabbed();
    let at = |label: &str| form.iter().position(|l| l == label);
    assert!(
        at(USE).is_some() && at(USE) == at("Sign in").map(|at| at + 1),
        "right after the password's button: {form:?}"
    );
    let _waiting = p.open_browser();
    assert_eq!(p.tabbed(), ["Open the page again", "Cancel"]);
    p.cx.simulate_keystrokes("shift-tab enter");
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    p.cx.simulate_event(gpui::KeyUpEvent { keystroke });
    assert!(
        p.on(|f, _, _| f.mode == Mode::SignIn),
        "Cancel, by keyboard"
    );
}

/// Side by side and as wide, also in the smallest window, with all the form can say.
#[gpui::test]
fn the_button_stands_beside_sign_in_and_all_fits(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let window = gpui::size(px(crate::NARROWEST_WINDOW), px(400.0));
    p.cx.simulate_resize(window);
    p.on(|f, _, cx| {
        f.passkeys_at = Some(server());
        f.notice = Some("You were signed out from another device.".into());
        f.fail("Wrong username or password.".into(), cx);
    });
    let at = |p: &mut Page, what: &'static str| p.cx.debug_bounds(what).expect(what);
    let (sign_in, passkey) = (at(&mut p, "sign-in-button"), at(&mut p, "sign-in-passkey"));
    assert_eq!(sign_in.top(), passkey.top());
    assert!(sign_in.right() < passkey.left());
    let difference = sign_in.size.width - passkey.size.width;
    assert!(difference.abs() < px(1.0), "{sign_in:?} {passkey:?}");
    let form = at(&mut p, "sign-in");
    assert!(
        form.top() >= px(0.0) && form.bottom() <= window.height,
        "{form:?}"
    );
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

#[gpui::test]
fn a_passkey_that_worked_in_an_older_yapp_isnt_blamed(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let older = Rc::new(Cell::new(false));
    let seen = older.clone();
    let form = p.form.clone();
    let _sub = (p.cx).update(|_, cx| cx.subscribe(&form, move |_, _: &TooOld, _| seen.set(true)));
    let waiting = p.open_browser();
    p.on(|f, window, cx| {
        let newer = async { Err(ClientError::IncompatibleCache { version: 99 }) };
        let finishing = f.rt.spawn(newer);
        f.wait_for_passkey(finishing, server(), window, cx);
    });
    let said = older.clone();
    assert!(crate::form::testing::run_jobs_until(&p.rt, p.cx, |_| said.get()));
    assert!(p.on(|f, _, _| f.error.is_none() && f.in_browser.is_none()));
    drop(waiting);
}

/// The server's old name: the address its passkeys work at is one press away, and that
/// press signs nobody in.
#[gpui::test]
fn passkeys_at_another_address_are_offered_there(cx: &mut TestAppContext) {
    let mut p = page(cx);
    // Nothing listens there either.
    let elsewhere = || ClientError::PasskeysElsewhere("http://localhost:9".parse().unwrap());
    let offered = |p: &mut Page| p.buttons().contains(&USE_ADDRESS.to_owned());
    p.on(|f, window, cx| f.passkey_not_started(elsewhere(), server(), window, cx));
    let said = "Passkeys here work at localhost:9. Sign in there to use them.";
    assert!(a11y_tree::tree(p.cx).has("Alert", said));
    assert!(offered(&mut p));

    // Another server typed meanwhile: it isn't about that one.
    let type_server = |p: &mut Page, text: &'static str| {
        p.on(|f, _, cx| f.server.update(cx, |s, cx| s.set_text(text, cx)))
    };
    type_server(&mut p, "https://other.example.com");
    assert!(!offered(&mut p));
    type_server(&mut p, SERVER);
    assert!(offered(&mut p));

    p.on(|f, window, cx| {
        f.use_passkeys_address(window, cx);
        // Its answer isn't waited for here.
        f._asking = None;
    });
    p.on(|f, _, cx| {
        assert_eq!(f.server.read(cx).text(), "http://localhost:9");
        assert!(f.mode == Mode::SignIn && !f.busy && f.in_browser.is_none());
        assert_eq!(f.error, None);
    });
    assert!(!offered(&mut p));

    // Any other failure offers nothing.
    p.on(|f, window, cx| f.passkey_not_started(ClientError::NotFound, server(), window, cx));
    assert!(!offered(&mut p));
}

/// Cancel, just as the browser is done: nobody is signed in, and the client is closed.
#[gpui::test]
fn cancelling_as_the_passkey_finishes_signs_nobody_in(cx: &mut TestAppContext) {
    let mut p = page(cx);
    let (_rt, client, _dir) = offline_client();
    let signed_in = Rc::new(Cell::new(false));
    let (form, heard) = (p.form.clone(), signed_in.clone());
    p.cx.update(|_, cx| {
        cx.subscribe(&form, move |_, _: &SignedIn, _| heard.set(true))
            .detach()
    });
    let its = client.clone();
    let finishing: Finishing = crate::job::Jobs::on(p.rt.handle())
        .spawn(async move { Ok(Unclaimed::new(Done::SignedIn(its))) });
    let finished = finishing.abort_handle();
    until(&p.rt, || finished.is_finished());
    p.on(|f, window, cx| {
        f.set_mode(Mode::Passkey, window, cx);
        f.wait_for_passkey(finishing, server(), window, cx);
        // What Cancel does.
        f.set_mode(Mode::SignIn, window, cx);
    });
    assert!(!signed_in.get());
    assert!(p.on(|f, _, _| f.mode == Mode::SignIn && !f.busy));
    until(&p.rt, || {
        let asked = p.rt.block_on(client.mark_recovery_codes_asked());
        asked.is_err()
    });
}

/// Wait until `done`, for a job outside the form.
fn until(rt: &tokio::runtime::Runtime, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
    }
    panic!("it never was");
}
