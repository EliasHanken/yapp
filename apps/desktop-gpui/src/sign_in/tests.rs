//! Joining with an invite, on the whole sign-in screen and against a server on this
//! computer that answers as told.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use yapp_client_core::known_servers::KnownServers;

use super::{Mode, SignIn};
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{Asked, run_jobs, run_jobs_until, serve};
use crate::servers::Servers;
use crate::shell_fixture::SIGNED_IN;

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
    dir: tempfile::TempDir,
}

/// The screen on "create an account", the caret where it starts, over a server that
/// answers as `answer` says.
fn open(cx: &mut TestAppContext, answer: fn(&str) -> (u16, String)) -> Screen<'_> {
    let mut screen = open_after(cx, answer, Some("http://127.0.0.1:1"), |_, _| {});
    screen.press("Have an invite? Create an account");
    screen
}

/// The screen as it opens, with `YAPP_SERVER` as `told`, on a computer where `before`
/// happened; it gets the server's address.
fn open_after<'a>(
    cx: &'a mut TestAppContext,
    answer: fn(&str) -> (u16, String),
    told: Option<&str>,
    before: impl FnOnce(&KnownServers, &str),
) -> Screen<'a> {
    cx.update(crate::keys::bind_keys);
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
    before(&KnownServers::in_dir(dir.path()), &host);
    let servers = Servers::new(
        told.map(|t| t.parse().expect("an address")),
        dir.path().into(),
    );
    let handle = crate::job::Jobs::on(rt.handle());
    let (form, cx) =
        cx.add_window_view(|window, cx| SignIn::new(handle, servers, None, None, window, cx));
    // Only a window in front hears of a field being left.
    cx.update(|window, _| window.activate_window());
    Screen {
        form,
        cx,
        rt,
        asked,
        host,
        dir,
    }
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

/// A friend without an account pasted the link that only lets people with one in.
#[gpui::test]
fn a_link_for_people_with_an_account_says_which_one_to_ask_for(cx: &mut TestAppContext) {
    let mut s = open(cx, |_| {
        (
            200,
            r#"{"workspace_name":"Board game club","creates_accounts":false}"#.into(),
        )
    });
    s.paste_the_link();
    assert!(s.until_it_says("This link needs an account"));
    assert!(s.says("No account yet? Ask whoever sent it for a link for someone new to YAPP."));
    assert_eq!(s.fields(), [LINK], "never signing in there");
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
    const OFFER: &str = "Use a passkey";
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

/// Resting is enough: the button comes without leaving the field.
#[gpui::test]
fn a_server_is_asked_about_passkeys_once_its_address_is_typed(cx: &mut TestAppContext) {
    const OFFER: &str = "Use a passkey";
    let mut s = open(cx, with_passkeys);
    s.press("Already have an account? Sign in");
    let rest = |s: &mut Screen<'_>| {
        s.cx.executor().advance_clock(Duration::from_secs(1));
        run_jobs(&s.rt, s.cx);
    };
    let host = s.host.clone();
    s.cx.simulate_keystrokes("cmd-a");
    // Up to `127.0.0`, which would be read as another address.
    let half = host.find(".1:").expect("this computer's");
    s.cx.simulate_input(&host[..half]);
    rest(&mut s);
    assert_eq!(s.paths(), Vec::<String>::new(), "half an address");
    s.cx.simulate_input(&host[half..]);
    s.cx.executor().advance_clock(Duration::from_secs(1));
    assert!(s.until_it_says(OFFER));
    assert_eq!(s.paths(), ["/v1/sign-in"], "once");
    // Another address, and back: the old answer is gone.
    s.cx.simulate_input("9");
    assert!(!s.says(OFFER));
    s.cx.simulate_keystrokes("backspace");
    assert!(!s.says(OFFER), "asked anew");
    s.cx.executor().advance_clock(Duration::from_secs(1));
    assert!(s.until_it_says(OFFER));
}

/// The code step offers it too, and nothing of the password is kept for it.
#[gpui::test]
fn a_passkey_takes_the_place_of_the_two_step_code(cx: &mut TestAppContext) {
    const INSTEAD: &str = "Use a passkey instead";
    let mut s = open(cx, |path| match path {
        "/v1/sessions" => {
            let code = r#"{"error":{"code":"two_factor_required","message":"code"}}"#;
            (401, code.into())
        }
        _ => with_passkeys(path),
    });
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Two-step sign-in"));
    assert!(s.until_it_says(INSTEAD));
    s.press(INSTEAD);
    let held = (s.form).read_with(s.cx, |form, cx| form.password.read(cx).text().to_owned());
    assert_eq!(held, "");
    // This server makes no page, so it's back at the password, saying why.
    assert!(run_jobs_until(&s.rt, s.cx, |cx| {
        !a11y_tree::tree(cx).with_role("Alert").is_empty()
    }));
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert!(
        s.paths().iter().any(|p| p.contains("passkey")),
        "{:?}",
        s.paths()
    );
}

/// Escape and Back leave the code step as they did, and a server without passkeys offers
/// none there.
#[gpui::test]
fn without_passkeys_the_code_step_is_as_it_was(cx: &mut TestAppContext) {
    let mut s = open(cx, |path| match path {
        "/v1/sessions" => {
            let code = r#"{"error":{"code":"two_factor_required","message":"code"}}"#;
            (401, code.into())
        }
        _ => board_games(path),
    });
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Two-step sign-in"));
    run_jobs(&s.rt, s.cx);
    assert!(!s.says("passkey"));
    (s.tree()).explains(&["Enter the 6-digit code from your authenticator app."]);
    s.cx.simulate_keystrokes("escape");
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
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

/// What the server's field holds.
fn server_typed(s: &mut Screen<'_>) -> String {
    (s.form).read_with(s.cx, |form, cx| form.server.read(cx).text().to_owned())
}

/// The label of what has the keys.
fn on(s: &mut Screen<'_>) -> Option<String> {
    let tree = s.tree();
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

fn used(known: &KnownServers, server: &str) {
    known
        .used(&server.parse().expect("an address"))
        .expect("kept");
}

/// Nobody's address is filled in, and where one comes from is said.
#[gpui::test]
fn at_the_very_first_start_the_server_is_empty(cx: &mut TestAppContext) {
    let mut s = open_after(cx, board_games, None, |_, _| {});
    assert_eq!(server_typed(&mut s), "");
    assert_eq!(
        on(&mut s).as_deref(),
        Some("Server"),
        "the first thing to say"
    );
    assert!(s.says("An invite link brings its server with it."));
    assert!(!s.says("Your servers"), "there are none");
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.paths(), Vec::<String>::new());

    // Joining: only the link is asked for, and it brings the server.
    s.press("Have an invite? Create an account");
    assert_eq!(s.fields(), [LINK]);
    let link = format!("http://{}/i/yapp_i_abcdefghijkl", s.host);
    s.cx.simulate_input(&link);
    assert_eq!(server_typed(&mut s), format!("http://{}", s.host));
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Join Board game club"));
}

/// Only a code, with no server yet: then it has to be said.
#[gpui::test]
fn a_code_alone_at_the_first_start_asks_for_the_server(cx: &mut TestAppContext) {
    let mut s = open_after(cx, board_games, None, |_, _| {});
    s.press("Have an invite? Create an account");
    s.cx.simulate_input("yapp_i_abcdefghijkl");
    assert_eq!(s.fields(), [LINK, "Server"]);
}

#[gpui::test]
fn the_servers_used_before_are_offered_by_keyboard(cx: &mut TestAppContext) {
    let mut s = open_after(cx, with_passkeys, None, |known, _| {
        used(known, "https://old.example.org");
        used(known, "https://chat.example.org");
    });
    assert_eq!(
        server_typed(&mut s),
        "https://chat.example.org",
        "the last used"
    );
    assert_eq!(
        on(&mut s).as_deref(),
        Some("Username"),
        "it's known already"
    );
    assert!(!s.says("An invite link brings"));
    s.press("Your servers");
    let offered = |s: &mut Screen<'_>| {
        let tree = s.tree();
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        rows.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        offered(&mut s),
        [
            "chat.example.org",
            "old.example.org",
            "Forget chat.example.org"
        ]
    );
    s.cx.simulate_keystrokes("down down enter");
    assert_eq!(server_typed(&mut s), "https://old.example.org");
    assert_eq!(
        on(&mut s).as_deref(),
        Some("Your servers"),
        "the keys are back"
    );
    assert_eq!(offered(&mut s), Vec::<String>::new());

    // Escape leaves everything.
    s.press("Your servers");
    s.cx.simulate_keystrokes("escape");
    assert_eq!(server_typed(&mut s), "https://old.example.org");
}

#[gpui::test]
fn a_server_can_be_forgotten(cx: &mut TestAppContext) {
    let mut s = open_after(cx, board_games, None, |known, _| {
        used(known, "https://old.example.org");
        used(known, "https://chat.example.org");
    });
    let kept = |s: &Screen<'_>| {
        let list = KnownServers::in_dir(s.dir.path()).list();
        list.into_iter()
            .map(|k| k.address.to_string())
            .collect::<Vec<_>>()
    };
    s.press("Your servers");
    s.cx.simulate_keystrokes("end enter");
    assert_eq!(kept(&s), ["https://old.example.org/"]);
    assert_eq!(
        server_typed(&mut s),
        "https://old.example.org",
        "the next one"
    );
    assert_eq!(on(&mut s).as_deref(), Some("Server"));
    s.press("Your servers");
    s.cx.simulate_keystrokes("end enter");
    assert_eq!(kept(&s), Vec::<String>::new());
    assert_eq!(server_typed(&mut s), "");
    assert!(!s.says("Your servers"));
    assert!(
        s.says("An invite link brings its server with it."),
        "as at first"
    );
}

/// A server that isn't in the list has nothing to forget.
#[gpui::test]
fn only_a_server_in_the_list_can_be_forgotten(cx: &mut TestAppContext) {
    let mut s = open_after(
        cx,
        board_games,
        Some("https://told.example.org"),
        |known, _| {
            used(known, "https://chat.example.org");
        },
    );
    assert_eq!(
        server_typed(&mut s),
        "https://told.example.org",
        "YAPP_SERVER decides"
    );
    s.press("Your servers");
    assert!(s.says("chat.example.org"));
    assert!(!s.says("Forget"));
}

/// Where a passkey was used on this computer it comes first, and nothing is typed.
#[gpui::test]
fn a_passkey_used_here_comes_first(cx: &mut TestAppContext) {
    let mut s = open_after(cx, with_passkeys, None, |known, host| {
        let server = format!("http://{host}").parse().expect("an address");
        known.set_passkey(&server, true).expect("kept");
    });
    assert_eq!(on(&mut s).as_deref(), Some("Sign in with a passkey"));
    assert_eq!(s.fields(), ["Server"]);
    s.press("Use your password");
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert_eq!(on(&mut s).as_deref(), Some("Username"));
    assert!(
        s.until_it_says("Use a passkey"),
        "beside Sign in, as elsewhere"
    );
    assert!(!s.says("Sign in with a passkey"));

    // Another server has none, and the way back leads to the password too.
    let host = s.host.clone();
    s.press("Have an invite? Create an account");
    s.press("Already have an account? Sign in");
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    s.cx.simulate_keystrokes("cmd-a");
    s.cx.simulate_input("https://chat.example.org");
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert_ne!(server_typed(&mut s), host);
}

/// Whatever goes wrong with it, the password form is there, with why.
#[gpui::test]
fn a_passkey_that_doesnt_work_leads_to_the_password(cx: &mut TestAppContext) {
    let mut s = open_after(cx, with_passkeys, None, |known, host| {
        let server = format!("http://{host}").parse().expect("an address");
        known.set_passkey(&server, true).expect("kept");
    });
    // Enter in the server's field goes on with the main button too.
    s.press("Sign in with a passkey");
    assert!(run_jobs_until(&s.rt, s.cx, |cx| {
        !a11y_tree::tree(cx).with_role("Alert").is_empty()
    }));
    assert!(
        s.paths().iter().any(|p| p == "/v1/passkeys/pages"),
        "{:?}",
        s.paths()
    );
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert_eq!(on(&mut s).as_deref(), Some("Username"));
}

/// All of it can be read and pressed in the smallest window, whatever it has to say.
#[gpui::test]
fn every_way_in_fits_the_smallest_window(cx: &mut TestAppContext) {
    let mut s = open_after(cx, with_passkeys, None, |_, _| {});
    let window = gpui::size(gpui::px(crate::NARROWEST_WINDOW), gpui::px(400.0));
    s.cx.simulate_resize(window);
    let fits = |s: &mut Screen<'_>, what: &str| {
        s.cx.run_until_parked();
        let form = s.cx.debug_bounds("sign-in").expect("the form");
        assert!(
            form.top() >= gpui::px(0.0) && form.bottom() <= window.height,
            "{what}: {form:?}"
        );
    };
    fits(&mut s, "the first start");
    (s.form).update(s.cx, |form, cx| {
        form.fail("Wrong username or password.".into(), cx)
    });
    fits(&mut s, "with what went wrong");
}

/// Someone who has no code finds out whom to ask (#847).
#[gpui::test]
fn setting_a_new_password_says_what_to_do_without_a_code(cx: &mut TestAppContext) {
    let s = open_after(cx, with_passkeys, None, |_, _| {});
    (s.cx).update(|window, cx| {
        s.form
            .update(cx, |form, cx| form.set_mode(Mode::Recover, window, cx))
    });
    s.cx.run_until_parked();
    assert!(a11y_tree::tree(s.cx).has("Note", super::NO_CODE));
    // One line beside the label: the lowest window has none to spare.
    let form = s.cx.debug_bounds("sign-in").expect("the form");
    let hint = s.cx.debug_bounds("no-recovery-code").expect("the hint");
    assert!(hint.left() >= form.left() + gpui::px(100.0), "{hint:?}");
    assert!(hint.size.height < gpui::px(25.0), "{hint:?}");
}

/// An account with two-step sign-in, on a server with passkeys.
fn with_two_step(path: &str) -> (u16, String) {
    match path {
        "/v1/sessions" => {
            let code = r#"{"error":{"code":"two_factor_required","message":"code"}}"#;
            (401, code.into())
        }
        _ => with_passkeys(path),
    }
}

/// Another server on this computer, and what it was asked.
fn another_server(s: &Screen<'_>) -> (String, AllAsked) {
    let listener = (s.rt.block_on(TcpListener::bind("127.0.0.1:0"))).expect("a port");
    let server = format!("http://{}", listener.local_addr().expect("an address"));
    let asked = AllAsked::default();
    let keep = asked.clone();
    s.rt.spawn(serve(listener, move |asked: Asked| {
        let said = with_two_step(&asked.path);
        (keep.lock().expect("a lock")).push((asked.path, asked.body));
        std::future::ready(said)
    }));
    (server, asked)
}

/// How many times each was asked to sign someone in.
fn sign_ins(asked: &AllAsked) -> usize {
    let asked = asked.lock().expect("a lock");
    asked
        .iter()
        .filter(|(path, _)| path == "/v1/sessions")
        .count()
}

/// What the form holds of the password, its repeat, the recovery code and the code.
fn secrets(s: &mut Screen<'_>) -> Vec<String> {
    (s.form).read_with(s.cx, |form, cx| {
        [
            &form.password,
            &form.confirm,
            &form.recovery_code,
            &form.code,
        ]
        .map(|input| input.read(cx).text().to_owned())
        .into()
    })
}

type Change = Box<dyn FnOnce(&mut SignIn, &mut gpui::Window, &mut gpui::Context<SignIn>)>;

/// The form changed as something other than the person's typing does it.
fn on_form(
    s: &mut Screen<'_>,
    change: impl FnOnce(&mut SignIn, &mut gpui::Window, &mut gpui::Context<SignIn>),
) {
    let form = s.form.clone();
    (s.cx).update(|window, cx| form.update(cx, |form, cx| change(form, window, cx)));
    s.cx.run_until_parked();
}

#[gpui::test]
fn the_code_goes_to_the_server_that_took_the_password(cx: &mut TestAppContext) {
    let mut s = open(cx, with_two_step);
    let (other, others) = another_server(&s);
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    assert!(s.until_it_says("Two-step sign-in"));
    assert!(s.says(&format!("on {host}")), "which one it is");
    // Whatever the field, which isn't shown here, says by now.
    on_form(&mut s, |form, _, cx| {
        form.server
            .update(cx, |input, cx| input.set_text(other, cx))
    });
    assert!(s.says(&format!("on {host}")));
    s.cx.simulate_input("123456");
    let asked = s.asked.clone();
    assert!(run_jobs_until(&s.rt, s.cx, |_| sign_ins(&asked) == 2));
    s.cx.executor().advance_clock(Duration::from_secs(1));
    run_jobs(&s.rt, s.cx);
    assert_eq!(*others.lock().expect("a lock"), []);
}

/// Typing another server while the first is still asked: that one's answer is nobody's.
#[gpui::test]
fn a_server_typed_while_signing_in_drops_the_first(cx: &mut TestAppContext) {
    let mut s = open(cx, with_two_step);
    let (other, others) = another_server(&s);
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter shift-tab shift-tab cmd-a");
    assert!(s.form.read_with(s.cx, |form, _| form.busy));
    s.cx.simulate_input(&other);
    assert!(!s.form.read_with(s.cx, |form, _| form.busy));
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert!(s.tree().with_role("Alert").is_empty());
    assert_eq!(sign_ins(&others), 0, "nor goes the password on by itself");
    // Both in view, and typed by the same hands: a mistyped address costs no password.
    assert_eq!(secrets(&mut s)[0], "correct horse");
}

/// The same address said another way is no other server.
#[gpui::test]
fn the_same_server_typed_again_goes_on(cx: &mut TestAppContext) {
    let mut s = open(cx, with_two_step);
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter shift-tab shift-tab end");
    s.cx.simulate_input("/");
    assert!(s.until_it_says("Two-step sign-in"));
}

/// Going on to another form gives it up too.
#[gpui::test]
fn joining_instead_drops_a_sign_in_on_its_way(cx: &mut TestAppContext) {
    let mut s = open(cx, with_two_step);
    let host = s.host.clone();
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    s.press("Have an invite? Create an account");
    run_jobs(&s.rt, s.cx);
    assert_eq!(s.fields(), [LINK]);
    assert!(!s.form.read_with(s.cx, |form, _| form.busy));
}

/// Picked from the list, forgotten, from an invite, or the address passkeys work at.
#[gpui::test]
fn another_server_put_in_the_field_starts_with_nothing_typed(cx: &mut TestAppContext) {
    let mut s = open_after(cx, with_two_step, None, |known, host| {
        used(known, "https://old.example.org");
        used(known, &format!("http://{host}"));
    });
    let here: url::Url = format!("http://{}", s.host).parse().expect("an address");
    let old: url::Url = "https://old.example.org".parse().expect("an address");
    let link = "https://old.example.org/i/yapp_i_abcdefghijkl";
    let invite = yapp_protocol::invite::AppInvite {
        origin: "https://old.example.org".into(),
        host: "old.example.org".into(),
        code: "yapp_i_abcdefghijkl".into(),
    };
    let fill = crate::invite_offer::form_fill(&invite, true, false, None).expect("a form");
    let ways: [(&str, Change); 4] = [
        (
            "an invite",
            Box::new(move |form, window, cx| form.use_invite(&fill, window, cx)),
        ),
        (
            "a pasted link",
            Box::new(move |form, _, cx| {
                form.invite.update(cx, |input, cx| input.set_text(link, cx))
            }),
        ),
        (
            "the list",
            Box::new(move |form, window, cx| form.use_server(&old, window, cx)),
        ),
        (
            "Forget",
            Box::new(move |form, window, cx| form.forget_server(&here, window, cx)),
        ),
    ];
    let start = format!("http://{}", s.host);
    for (way, go) in ways {
        on_form(&mut s, |form, window, cx| {
            form.set_mode(super::Mode::SignIn, window, cx);
            form.invite.update(cx, |input, cx| input.clear(window, cx));
            form.server
                .update(cx, |input, cx| input.set_text(start.clone(), cx));
        });
        on_form(&mut s, |form, window, cx| {
            form.username
                .update(cx, |input, cx| input.set_text("ida", cx));
            for input in [&form.password, &form.confirm, &form.recovery_code] {
                input.update(cx, |input, cx| input.set_text("correct horse", cx));
            }
            form.submit(window, cx);
        });
        assert!(s.form.read_with(s.cx, |form, _| form.busy), "{way}");
        on_form(&mut s, go);
        assert_eq!(server_typed(&mut s), "https://old.example.org", "{way}");
        assert_eq!(secrets(&mut s), ["", "", "", ""], "{way}");
        assert!(!s.form.read_with(s.cx, |form, _| form.busy), "{way}");
    }
}

/// Picking the server that's already there costs nothing.
#[gpui::test]
fn the_same_server_picked_keeps_what_was_typed(cx: &mut TestAppContext) {
    let mut s = open_after(cx, board_games, None, |known, _| {
        used(known, "https://chat.example.org");
    });
    let server = "https://chat.example.org".parse().expect("an address");
    on_form(&mut s, |form, window, cx| {
        (form.password).update(cx, |input, cx| input.set_text("correct horse", cx));
        form.use_server(&server, window, cx)
    });
    assert_eq!(secrets(&mut s)[0], "correct horse");
}

/// Whoever quits at the recovery codes has an account there all the same.
#[gpui::test]
fn a_new_accounts_server_is_kept_before_its_codes_are_read(cx: &mut TestAppContext) {
    let mut s = open(cx, |path| match path {
        "/v1/accounts" => (
            201,
            r#"{"token":"made-up","expires_at":"2099-01-01T00:00:00Z",
                "user":{"id":"01890a5d-ac96-774b-bcce-b302099a8057","username":"ida",
                        "display_name":"Ida"},
                "recovery_codes":{"batch":"01890a5d-ac96-774b-bcce-b302099a8058",
                                  "recovery_codes":["yapp_r_made_up"]}}"#
                .into(),
        ),
        _ => board_games(path),
    });
    s.paste_the_link();
    assert!(s.until_it_says(NAME));
    s.cx.simulate_input("Ida");
    s.cx.simulate_keystrokes("tab");
    s.cx.simulate_input("correct horse");
    s.cx.simulate_keystrokes("enter");
    let form = s.form.clone();
    assert!(run_jobs_until(&s.rt, s.cx, |cx| {
        form.read_with(cx, |form, _| form.codes.is_some())
    }));
    let kept = KnownServers::in_dir(s.dir.path()).list();
    let kept: Vec<_> = kept.iter().map(|k| k.address.to_string()).collect();
    assert_eq!(kept, [format!("http://{}/", s.host)]);
}

/// Where the session for the screen's own server is saved.
fn session_file(s: &Screen<'_>) -> std::path::PathBuf {
    let server = format!("http://{}", s.host).parse().expect("an address");
    yapp_client_core::paths::instance_dir(s.dir.path(), &server).join("session.token")
}

/// It succeeded, but by then another server was typed: nothing of it stays.
#[gpui::test]
fn a_sign_in_dropped_as_it_succeeds_is_taken_back(cx: &mut TestAppContext) {
    let mut s = open(cx, |path| match path {
        "/v1/sessions" => (201, SIGNED_IN.into()),
        _ => board_games(path),
    });
    let host = s.host.clone();
    let saved = session_file(&s);
    signing_in_at(&mut s, &host);
    s.cx.simulate_keystrokes("enter");
    // The answer comes, and the screen hasn't seen it yet.
    for _ in 0..1000 {
        if saved.exists() {
            break;
        }
        s.rt.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
    }
    assert!(saved.exists());
    on_form(&mut s, |form, _, cx| {
        (form.server).update(cx, |input, cx| {
            input.set_text("https://chat.example.org", cx)
        })
    });
    assert!(run_jobs_until(&s.rt, s.cx, |_| !saved.exists()));
    assert_eq!(s.fields(), ["Server", "Username", "Password"]);
    assert!(s.paths().iter().any(|p| p == "/v1/sessions/current"));
    assert_eq!(KnownServers::in_dir(s.dir.path()).list(), []);
}

/// "Change" beside the server ends what's on its way to that one, and what was chosen for
/// it goes: it isn't in view while another is typed.
#[gpui::test]
fn change_beside_the_server_starts_over(cx: &mut TestAppContext) {
    const CHANGE: &str = "Change the server";
    let mut s = open(cx, board_games);
    s.paste_the_link();
    s.press(CHANGE);
    run_jobs(&s.rt, s.cx);
    assert_eq!(
        s.fields(),
        [LINK, "Server"],
        "the lookup's answer is nobody's"
    );
    assert!(!s.says("Board game club"));

    for sent in [false, true] {
        s.cx.simulate_keystrokes("enter");
        assert!(s.until_it_says("Join Board game club"));
        on_form(&mut s, |form, _, cx| {
            for (input, text) in [
                (&form.display_name, "Ida"),
                (&form.password, "correct horse"),
            ] {
                input.update(cx, |input, cx| input.set_text(text, cx));
            }
        });
        if sent {
            on_form(&mut s, |form, window, cx| form.submit(window, cx));
            assert!(s.form.read_with(s.cx, |form, _| form.busy));
        }
        s.press(CHANGE);
        assert_eq!(secrets(&mut s), ["", "", "", ""]);
        assert!(!s.form.read_with(s.cx, |form, _| form.busy));
        run_jobs(&s.rt, s.cx);
        assert_eq!(s.fields(), [LINK, "Server"]);
        assert!(s.tree().with_role("Alert").is_empty());
    }
}

/// Whose an address is stands at its end.
#[gpui::test]
fn a_long_address_is_shown_whole(cx: &mut TestAppContext) {
    let mut s = open(cx, board_games);
    let mut height_of = |server: String| {
        let server = server.parse().expect("an address");
        on_form(&mut s, |form, window, cx| form.ask_code(server, window, cx));
        let line = s.cx.debug_bounds("code-server").expect("its line");
        let form = s.cx.debug_bounds("sign-in").expect("the form");
        assert!(line.right() <= form.right(), "{line:?}");
        line.size.height
    };
    let one = height_of("https://chat.example.org".into());
    let part = "chat-example-org".repeat(3);
    let long = height_of(format!("https://{part}.{part}.{part}.example.net"));
    assert!(long >= one * 3.0, "{long:?}, one line is {one:?}");
}

/// What a server left here is deleted only after asking, and not under an open client.
#[gpui::test]
fn forgetting_a_server_that_left_something_asks_first(cx: &mut TestAppContext) {
    let mut s = open_after(cx, board_games, None, |known, host| {
        used(known, &format!("http://{host}"));
    });
    let saved = session_file(&s);
    std::fs::create_dir_all(saved.parent().expect("a folder")).expect("made");
    std::fs::write(&saved, SIGNED_IN).expect("written");
    let server = format!("http://{}", s.host).parse().expect("an address");
    let config = yapp_client_core::ClientConfig::new(server, s.dir.path().into());
    let client = (s
        .rt
        .block_on(yapp_client_core::ClientHandle::restore(config)))
    .expect("opened")
    .expect("signed in");
    let kept = |s: &Screen<'_>| KnownServers::in_dir(s.dir.path()).list().len();
    let ask = |s: &mut Screen<'_>| {
        s.press("Your servers");
        s.cx.simulate_keystrokes("end enter");
        let title = s.tree().one("AlertDialog").label.clone();
        assert_eq!(title, Some(format!("Forget {}?", s.host)));
        assert_eq!(on(s).as_deref(), Some("Cancel"));
    };

    ask(&mut s);
    s.cx.simulate_keystrokes("enter");
    assert!(s.tree().with_role("AlertDialog").is_empty());
    assert_eq!(kept(&s), 1);
    assert_eq!(on(&mut s).as_deref(), Some("Your servers"));

    ask(&mut s);
    s.cx.simulate_keystrokes("tab enter");
    assert!(s.says("YAPP is open there. Close it first."));
    assert_eq!((kept(&s), saved.exists()), (1, true));

    s.rt.block_on(client.shutdown());
    ask(&mut s);
    s.cx.simulate_keystrokes("tab enter");
    assert_eq!((kept(&s), saved.exists()), (0, false));
    assert_eq!(server_typed(&mut s), "");
}
