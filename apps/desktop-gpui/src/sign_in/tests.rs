//! Joining with an invite, on the whole sign-in screen and against a server on this
//! computer that answers as told.

use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use yapp_client_core::ClientConfig;

use super::SignIn;
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{Asked, run_jobs, run_jobs_until, serve};

const NAME: &str = "What should we call you?";
const PASSWORD: &str = "Choose a password";
const LINK: &str = "Invite link";

/// What was asked: the path, and what was sent.
type AllAsked = Arc<Mutex<Vec<(String, String)>>>;

struct Screen<'a> {
    form: Entity<SignIn>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    asked: AllAsked,
    /// The server's address, `127.0.0.1:…`.
    host: String,
    _dir: tempfile::TempDir,
}

/// The screen on "create an account", the caret where it starts, over a server that
/// answers as `answer` says.
fn open(cx: &mut TestAppContext, answer: fn(&str) -> (u16, String)) -> Screen<'_> {
    cx.update(|cx| {
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let listener = (rt.block_on(TcpListener::bind("127.0.0.1:0"))).expect("a port");
    let host = listener.local_addr().expect("an address").to_string();
    let asked = AllAsked::default();
    let keep = asked.clone();
    rt.spawn(serve(listener, move |asked: Asked| {
        let said = answer(&asked.path);
        (keep.lock().expect("a lock")).push((asked.path, asked.body));
        std::future::ready(said)
    }));
    let dir = tempfile::tempdir().expect("a folder");
    let usual = "http://127.0.0.1:1".parse().expect("an address");
    let config = ClientConfig::new(usual, dir.path().to_owned());
    let handle = rt.handle().clone();
    let (form, cx) =
        cx.add_window_view(|window, cx| SignIn::new(handle, config, None, None, window, cx));
    // Only a window in front hears of a field being left.
    cx.update(|window, _| window.activate_window());
    let mut screen = Screen {
        form,
        cx,
        rt,
        asked,
        host,
        _dir: dir,
    };
    screen.press("Have an invite? Create an account");
    screen
}

impl Screen<'_> {
    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    /// Press the button called `label`, by the keyboard.
    fn press(&mut self, label: &str) {
        for _ in 0..20 {
            let tree = self.tree();
            let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
            if on.is_some_and(|n| n.label.as_deref() == Some(label)) {
                self.cx.simulate_keystrokes("enter");
                let keystroke = gpui::Keystroke::parse("enter").expect("a key");
                self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
                return;
            }
            self.cx.simulate_keystrokes("tab");
        }
        panic!("Tab never reached {label}: {:#?}", self.tree().nodes);
    }

    /// The labels of the fields shown, in order.
    fn fields(&mut self) -> Vec<String> {
        let tree = self.tree();
        let inputs = (tree.nodes.iter()).filter(|n| n.role.contains("Input"));
        inputs.filter_map(|n| n.label.clone()).collect()
    }

    fn says(&mut self, words: &str) -> bool {
        self.tree().nodes.iter().any(|n| {
            [&n.label, &n.value]
                .into_iter()
                .flatten()
                .any(|t| t.contains(words))
        })
    }

    /// Run the jobs until the screen says `words`; whether it did.
    fn until_it_says(&mut self, words: &str) -> bool {
        run_jobs_until(&self.rt, self.cx, |cx| {
            a11y_tree::tree(cx).nodes.iter().any(|n| {
                [&n.label, &n.value]
                    .into_iter()
                    .flatten()
                    .any(|t| t.contains(words))
            })
        })
    }

    fn paths(&self) -> Vec<String> {
        let asked = self.asked.lock().expect("a lock");
        asked.iter().map(|(path, _)| path.clone()).collect()
    }

    /// Paste the server's invite link and go on.
    fn paste_the_link(&mut self) {
        let link = format!("http://{}/i/yapp_i_abcdefghijkl", self.host);
        self.cx.simulate_input(&link);
        self.cx.simulate_keystrokes("enter");
    }
}

/// An invite to the workspace Board game club, that makes accounts; no name is free.
fn board_games(path: &str) -> (u16, String) {
    match path {
        "/v1/invites/preview" => (
            200,
            r#"{"workspace_name":"Board game club","creates_accounts":true}"#.into(),
        ),
        _ => (
            409,
            r#"{"error":{"code":"username_taken","message":"taken"}}"#.into(),
        ),
    }
}

/// A server people can sign in to with a passkey.
fn with_passkeys(path: &str) -> (u16, String) {
    match path {
        "/v1/sign-in" => (200, r#"{"passkeys":true}"#.into()),
        _ => board_games(path),
    }
}

#[gpui::test]
fn the_link_answers_with_the_place_and_two_questions(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    assert_eq!(s.fields(), [LINK], "the link comes first, alone");
    s.paste_the_link();
    assert!(s.until_it_says("Join Board game club"));
    assert_eq!(s.fields(), [NAME, PASSWORD]);
    let host = s.host.clone();
    assert!(s.says(&host), "the address stays in view");
}

#[gpui::test]
fn nothing_is_asked_of_a_server_until_you_go_on(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    let link = format!("http://{}/i/yapp_i_abcdefghijkl", s.host);
    s.cx.simulate_input(&link);
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.paths(), Vec::<String>::new());
    let host = s.host.clone();
    assert!(s.says(&host), "you see which one it is first");
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Join Board game club"));
    assert_eq!(s.paths(), ["/v1/invites/preview"], "and nothing is used");
}

#[gpui::test]
fn the_username_comes_from_your_name_until_you_change_it(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_input("Ida Berg");
    assert!(s.says("Your username will be @idaberg"));
    s.press("Change your username");
    assert_eq!(s.fields(), [NAME, "Username", PASSWORD]);
    s.cx.simulate_keystrokes("cmd-a");
    s.cx.simulate_input("ida");
    assert!(!s.says("Your username will be"), "it's yours to say now");
}

/// Tab still goes from your name to the password, as every form you know does.
#[gpui::test]
fn tab_goes_from_your_name_to_the_password(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_input("Ida");
    s.cx.simulate_keystrokes("tab");
    let tree = s.tree();
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(on.and_then(|n| n.label.as_deref()), Some(PASSWORD));
}

/// So does Enter, without calling an empty password wrong.
#[gpui::test]
fn enter_after_your_name_goes_on_to_the_password(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_input("Ida");
    s.cx.simulate_keystrokes("enter");
    let tree = s.tree();
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(on.and_then(|n| n.label.as_deref()), Some(PASSWORD));
    assert!(tree.with_role("Alert").is_empty());
}

#[gpui::test]
fn a_taken_username_asks_for_another_and_keeps_the_rest(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_input("Ida Berg");
    s.cx.simulate_keystrokes("tab");
    s.cx.simulate_input("correct horse");
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("That username is taken"));
    assert_eq!(s.fields(), [NAME, "Username", PASSWORD]);
    let tree = s.tree();
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Username"));
    let sent = s.asked.lock().expect("a lock").last().cloned();
    let (path, body) = sent.expect("asked");
    assert_eq!(path, "/v1/accounts");
    assert!(body.contains(r#""username":"idaberg""#), "the one shown");
}

#[gpui::test]
fn the_eye_shows_the_password_and_hides_it_again(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_keystrokes("tab");
    s.cx.simulate_input("correct horse");
    assert!(!s.says("correct horse"));
    s.press("Show password");
    assert!(s.says("correct horse"));
    s.press("Hide password");
    assert!(!s.says("correct horse"));
}

#[gpui::test]
fn a_link_that_no_longer_works_says_so_and_stays(cx: &mut TestAppContext) {
    let mut s = open(cx, |_| {
        (
            400,
            r#"{"error":{"code":"invalid_invite","message":"no"}}"#.into(),
        )
    });
    s.paste_the_link();
    assert!(s.until_it_says("doesn’t work"));
    assert_eq!(s.fields(), [LINK]);
}

/// Why the last link didn't work isn't said of the next one.
#[gpui::test]
fn another_link_takes_the_red_words_away(cx: &mut TestAppContext) {
    let mut s = open(cx, |_| {
        (
            400,
            r#"{"error":{"code":"invalid_invite","message":"no"}}"#.into(),
        )
    });
    s.paste_the_link();
    assert!(s.until_it_says("doesn’t work"));
    s.cx.simulate_input("m");
    assert!(!s.says("doesn’t work"));
}

/// A server from before it could say what an invite is for.
#[gpui::test]
fn an_old_server_still_lets_you_join(cx: &mut TestAppContext) {
    let mut s = open(cx, |_| {
        (
            404,
            r#"{"error":{"code":"unknown_endpoint","message":"no"}}"#.into(),
        )
    });
    s.paste_the_link();
    assert!(s.until_it_says("Create account"));
    assert_eq!(s.fields(), [NAME, PASSWORD]);
}

/// A name the server chose never stands beside another server's address: a changed
/// address is asked again.
#[gpui::test]
fn another_server_is_asked_anew(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.paste_the_link();
    assert!(s.until_it_says("Join Board game club"));
    s.press("Change the server");
    assert_eq!(s.fields(), [LINK, "Server"]);
    assert!(!s.says("Board game club"));
}

#[gpui::test]
fn signing_in_asks_what_it_asked(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    s.press("Already have an account? Sign in");
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
}

/// An invite's server shown in its field is asked no more than on its line.
#[gpui::test]
fn a_changed_server_is_asked_nothing_while_joining(cx: &mut TestAppContext) {
    let mut s = open(cx, with_passkeys);
    let link = format!("http://{}/i/yapp_i_abcdefghijkl", s.host);
    s.cx.simulate_input(&link);
    s.press("Change the server");
    assert_eq!(s.fields(), [LINK, "Server"]);
    s.cx.simulate_keystrokes("tab");
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.paths(), Vec::<String>::new());
}

#[gpui::test]
fn a_passkey_is_offered_once_the_server_field_is_left(cx: &mut TestAppContext) {
    const OFFER: &str = "Sign in with a passkey";
    let mut s = open(cx, with_passkeys);
    s.press("Already have an account? Sign in");
    let server = format!("http://{}", s.host);
    s.cx.simulate_keystrokes("cmd-a");
    s.cx.simulate_input(&server);
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.paths(), Vec::<String>::new(), "not of half an address");
    s.cx.simulate_keystrokes("tab");
    assert!(s.until_it_says(OFFER));
    assert_eq!(s.paths(), ["/v1/sign-in"]);
    s.press("Have an invite? Create an account");
    assert!(!s.says(OFFER), "joining has its own way in");
}

/// The sign-in form with `server` typed over what its field had, and an account.
fn signing_in_at(s: &mut Screen<'_>, server: &str) {
    s.press("Already have an account? Sign in");
    s.cx.simulate_keystrokes("cmd-a");
    s.cx.simulate_input(server);
    s.cx.simulate_keystrokes("tab");
    s.cx.simulate_input("ida");
    s.cx.simulate_keystrokes("tab");
    s.cx.simulate_input("correct horse");
}

/// The server's name is all people know: `https://` needn't be typed.
#[gpui::test]
fn a_servers_name_alone_signs_in_over_https(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    signing_in_at(&mut s, "chat.example.org");
    // The jobs don't run here, so nobody is asked.
    s.cx.simulate_keystrokes("enter");
    let (busy, server) = (s.form).read_with(s.cx, |form, cx| (form.busy, form.server_typed(cx)));
    assert!(busy, "signing in");
    let server = server.expect("an address");
    assert_eq!(server.as_str(), "https://chat.example.org/");
    assert!(s.tree().with_role("Alert").is_empty());
}

/// A server on this computer has no certificate: http is meant.
#[gpui::test]
fn this_computers_address_alone_signs_in_over_http(cx: &mut TestAppContext) {
    let mut s = open(cx, |_| {
        let no = r#"{"error":{"code":"invalid_credentials","message":"no"}}"#;
        (401, no.into())
    });
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Wrong username or password."));
}

#[gpui::test]
fn what_is_no_address_says_so_and_asks_nobody(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    signing_in_at(&mut s, "ftp://chat.example.org");
    s.cx.simulate_keystrokes("enter");
    assert!(s.says("“ftp://chat.example.org” is not a server address."));
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.paths(), Vec::<String>::new());
}

/// Joining: the same field, on its own screen.
#[gpui::test]
fn joining_takes_a_servers_name_alone_too(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    let host = s.host.clone();
    s.cx.simulate_input("yapp_i_abcdefghijkl");
    s.press("Change the server");
    s.cx.simulate_keystrokes("cmd-a");
    s.cx.simulate_input(&host);
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Join Board game club"));
}
