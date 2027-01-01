//! An older YAPP after a newer one was used here: at its start, and once somebody signs in.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use url::Url;
use yapp_client_core::cache::Cache;
use yapp_client_core::paths::{cache_path, instance_dir};

use crate::a11y_tree;
use crate::bridge::Source;
use crate::form::testing::{Asked, run_jobs_until, serve};
use crate::root::Root;
use crate::servers::Servers;
use crate::shell_fixture::SIGNED_IN;
use crate::updates::{self, DOWNLOAD_PAGE};

const TITLE: &str = "This is an older YAPP";
const DOWNLOAD: &str = "Download YAPP";
const QUIT: &str = "Quit YAPP";
const RESTART: &str = "Restart to update";
/// Who [`SIGNED_IN`] is.
const IDA: &str = "01890a5d-ac96-774b-bcce-b302099a8057";

struct App<'a> {
    _root: Entity<Root>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    server: Url,
    dir: tempfile::TempDir,
}

/// The app as it starts on a computer where `before` happened (it gets the data folder and
/// the server's address), at a server that signs Ida in.
fn start(cx: &mut TestAppContext, before: impl FnOnce(&Path, &Url)) -> App<'_> {
    cx.update(crate::keys::bind_keys);
    cx.update(updates::testing::start);
    let rt = tokio::runtime::Builder::new_current_thread();
    let rt = { rt }.enable_all().build().expect("a runtime");
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.expect("a port");
    let server = format!("http://{}", listener.local_addr().expect("its address"));
    let server: Url = server.parse().expect("an address");
    rt.spawn(serve(listener, |asked: Asked| {
        std::future::ready(match asked.path.as_str() {
            "/v1/sessions" => (201, SIGNED_IN.to_owned()),
            _ => (404, "{}".to_owned()),
        })
    }));
    let dir = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(instance_dir(dir.path(), &server)).expect("made");
    before(dir.path(), &server);
    let source = Source::Live {
        servers: Box::new(Servers::new(Some(server.clone()), dir.path().into())),
    };
    let jobs = crate::job::Jobs::on(rt.handle());
    let (root, cx) = cx.add_window_view(|window, cx| {
        let (_, links) = tokio::sync::mpsc::unbounded_channel();
        Root::new(jobs, source, None, links, window, cx)
    });
    App {
        _root: root,
        cx,
        rt,
        server,
        dir,
    }
}

fn idas_cache(data: &Path, server: &Url) -> PathBuf {
    cache_path(data, server, IDA.parse().expect("an id"))
}

/// Ida's messages, as a newer YAPP keeps them.
fn a_newer_cache(data: &Path, server: &Url) {
    let file = idas_cache(data, server);
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    rt.block_on(Cache::open(&file).expect("a cache").close());
    // SQLite keeps `user_version` in these four bytes of the file.
    let mut saved = std::fs::read(&file).expect("there");
    saved[60..64].copy_from_slice(&99_u32.to_be_bytes());
    std::fs::write(&file, saved).expect("written");
}

fn signed_in(data: &Path, server: &Url) {
    let session = instance_dir(data, server).join("session.token");
    std::fs::write(session, SIGNED_IN).expect("written");
}

impl App<'_> {
    fn has(&mut self, role: &str, label: &str) -> bool {
        a11y_tree::tree(self.cx).has(role, label)
    }

    fn until_it_has(&mut self, role: &str, label: &str) -> bool {
        run_jobs_until(&self.rt, self.cx, |cx| a11y_tree::tree(cx).has(role, label))
    }

    fn buttons(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let buttons = tree.with_role("Button").into_iter();
        buttons.filter_map(|b| b.label.clone()).collect()
    }

    fn focused(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    fn press_enter(&mut self) {
        self.cx.simulate_keystrokes("enter");
        let keystroke = gpui::Keystroke::parse("enter").expect("a key");
        self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        self.cx.run_until_parked();
    }

    /// Go with Tab to what's called `label`.
    fn tab_to(&mut self, label: &str) {
        for _ in 0..20 {
            if self.focused().as_deref() == Some(label) {
                return;
            }
            self.cx.simulate_keystrokes("tab");
        }
        panic!("Tab never reached {label}");
    }

    fn press(&mut self, label: &str) {
        self.tab_to(label);
        self.press_enter();
    }

    fn cache(&self) -> Vec<u8> {
        std::fs::read(idas_cache(self.dir.path(), &self.server)).expect("still there")
    }
}

#[gpui::test]
fn it_says_that_its_older_and_that_your_messages_are_safe(cx: &mut TestAppContext) {
    let mut app = start(cx, |data, server| {
        a_newer_cache(data, server);
        signed_in(data, server);
    });
    let before = app.cache();
    assert!(app.until_it_has("Heading", TITLE), "{:?}", app.buttons());
    let tree = a11y_tree::tree(app.cx);
    let said = tree.one("Alert").label.clone().expect("said at once");
    for words in [TITLE, "Your messages are safe", "open the newer one"] {
        assert!(said.contains(words), "{words:?} isn't in {said:?}");
    }
    assert_eq!(app.buttons(), [DOWNLOAD, QUIT]);
    assert_eq!(app.cache(), before, "and it left them alone");
}

#[gpui::test]
fn its_buttons_work_by_the_keyboard(cx: &mut TestAppContext) {
    let quits = Rc::new(Cell::new(0));
    let seen = quits.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &crate::shell::Quit, _| seen.set(seen.get() + 1));
    });
    let mut app = start(cx, |data, server| {
        a_newer_cache(data, server);
        signed_in(data, server);
    });
    assert!(app.until_it_has("Button", DOWNLOAD));
    app.cx.simulate_keystrokes("tab");
    assert_eq!(app.focused().as_deref(), Some(DOWNLOAD), "the first");
    app.press_enter();
    assert_eq!(app.cx.opened_url().as_deref(), Some(DOWNLOAD_PAGE));
    assert_eq!(quits.get(), 0);
    app.press(QUIT);
    assert_eq!(quits.get(), 1);
}

/// Signed out here, then in again: what's found then is no wrong password.
#[gpui::test]
fn signing_in_says_it_too(cx: &mut TestAppContext) {
    let mut app = start(cx, a_newer_cache);
    let before = app.cache();
    assert!(app.until_it_has("PasswordInput", "Password"));
    app.tab_to("Username");
    app.cx.simulate_input("ida");
    app.tab_to("Password");
    app.cx.simulate_input("correct horse battery");
    app.press_enter();
    assert!(app.until_it_has("Heading", TITLE), "{:?}", app.buttons());
    assert_eq!(app.buttons(), [DOWNLOAD, QUIT]);
    app.cx.simulate_keystrokes("tab");
    assert_eq!(app.focused().as_deref(), Some(DOWNLOAD));
    assert_eq!(app.cache(), before);
}

/// It updates itself where it can, as ever.
#[gpui::test]
fn an_update_thats_ready_is_a_press_away(cx: &mut TestAppContext) {
    let mut app = start(cx, |data, server| {
        a_newer_cache(data, server);
        signed_in(data, server);
    });
    assert!(app.until_it_has("Button", DOWNLOAD));
    let asked = app
        .cx
        .update(|_, cx| updates::updates(cx).expect("started").read(cx).asked);
    assert_eq!(asked, 1, "looks for one at once");
    app.cx
        .update(|_, cx| updates::testing::say(updates::testing::ready("1.4.0"), cx));
    app.cx.run_until_parked();
    assert_eq!(app.buttons(), [RESTART, DOWNLOAD, QUIT]);
    assert!(app.has("Status", "Version 1.4.0 is ready. Restart YAPP to use it."));
    app.press(RESTART);
    // A test isn't installed anywhere.
    let why = "YAPP doesn't know where it's installed. Quit and open it again.";
    assert!(app.has("Alert", why));
    assert_eq!(app.buttons(), [RESTART, DOWNLOAD, QUIT]);
}

#[gpui::test]
fn it_all_fits_in_the_smallest_window(cx: &mut TestAppContext) {
    let mut app = start(cx, |data, server| {
        a_newer_cache(data, server);
        signed_in(data, server);
    });
    assert!(app.until_it_has("Button", DOWNLOAD));
    app.cx
        .update(|_, cx| updates::testing::say(updates::testing::ready("1.4.0"), cx));
    let window = gpui::size(gpui::px(crate::NARROWEST_WINDOW), gpui::px(400.0));
    app.cx.simulate_resize(window);
    app.cx.run_until_parked();
    let all = app.cx.debug_bounds("older-yapp").expect("drawn");
    assert!(all.left() >= gpui::px(0.0) && all.right() <= window.width);
    assert!(all.top() >= gpui::px(0.0) && all.bottom() <= window.height);
}

/// What can't be read for another reason isn't blamed on this YAPP.
#[gpui::test]
fn a_damaged_cache_or_session_doesnt_say_it(cx: &mut TestAppContext) {
    let damaged = |data: &Path, server: &Url| {
        signed_in(data, server);
        std::fs::write(idas_cache(data, server), "no database, but some words").expect("written");
    };
    let unreadable = |data: &Path, server: &Url| {
        a_newer_cache(data, server);
        let session = instance_dir(data, server).join("session.token");
        std::fs::write(session, "{").expect("written");
    };
    for before in [&damaged as &dyn Fn(&Path, &Url), &unreadable] {
        let mut app = start(cx, before);
        crate::form::testing::run_jobs(&app.rt, app.cx);
        assert!(!app.has("Heading", TITLE));
        assert_eq!(app.buttons(), Vec::<String>::new());
    }
}
