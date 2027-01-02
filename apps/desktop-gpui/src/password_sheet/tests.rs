//! The sheet in the shell: what it asks for, what each answer shows, and every way out of it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, size};

use super::*;
use crate::a11y_tree;
use crate::confirm::Confirmation;
use crate::form::testing::{ClosesWindow, client_served, offline_client, press, run_jobs_until};
use crate::shell::Shell;

fn ask() -> Ask {
    Ask {
        title: "Make a new token for Poll?".into(),
        detail: "The current token stops working at once.".into(),
        action: "Make new token",
    }
}

type Tokio = tokio::runtime::Runtime;

struct Opened<'a> {
    shell: Entity<Shell>,
    _closes: ClosesWindow,
    rt: Tokio,
    cx: &'a mut VisualTestContext,
    /// What the server was sent.
    sent: Rc<RefCell<Vec<Option<Proof>>>>,
    /// Whether the page was told each time.
    told: Rc<RefCell<Vec<bool>>>,
    /// What it's to answer, before it does what was asked.
    answers: Rc<RefCell<VecDeque<ClientError>>>,
    before: FocusHandle,
    _dir: tempfile::TempDir,
}

fn open(cx: &mut TestAppContext, answers: Vec<ClientError>) -> Opened<'_> {
    open_with(cx, offline_client(), true, answers)
}

fn open_with(
    cx: &mut TestAppContext,
    (rt, client, dir): (Tokio, ClientHandle, tempfile::TempDir),
    keys: bool,
    answers: Vec<ClientError>,
) -> Opened<'_> {
    cx.update(crate::keys::bind_keys);
    client.pretend_server_has_keys(keys);
    let handle = Jobs::on(rt.handle());
    let shown = client.clone();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, shown, false, None, Rc::default(), window, cx)
    });
    // Over Settings, where most of what asks is.
    cx.update(|window, cx| shell.update(cx, |s, cx| s.toggle_settings(window, cx)));
    cx.run_until_parked();
    let before = cx.update(|window, cx| window.focused(cx).expect("something has the keys"));
    let mut o = Opened {
        _closes: ClosesWindow::of(cx),
        rt,
        shell,
        cx,
        sent: Rc::default(),
        told: Rc::default(),
        answers: Rc::new(RefCell::new(answers.into())),
        before,
        _dir: dir,
    };
    o.ask(&client);
    o
}

impl Opened<'_> {
    fn ask(&mut self, client: &ClientHandle) {
        let (sent, told) = (self.sent.clone(), self.told.clone());
        let answers = self.answers.clone();
        self.cx.update(|window, cx| {
            self.shell.update(cx, |shell, cx| {
                let run = move |_: &mut Shell, mut given: Given, cx: &mut Context<Shell>| {
                    sent.borrow_mut().push(given.proof());
                    let why = answers.borrow_mut().pop_front();
                    let again = given.asks_again_for(why.as_ref(), cx);
                    told.borrow_mut().push(!again);
                };
                shell.ask(Confirmation::for_a_key(ask(), client, cx, run), window, cx)
            })
        });
        self.cx.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
    }

    fn types(&mut self, text: &str) {
        self.cx.simulate_input(text);
    }

    fn tree(&mut self) -> a11y_tree::A11yTree {
        a11y_tree::tree(self.cx)
    }

    fn is_open(&mut self) -> bool {
        self.cx.run_until_parked();
        (self.shell).read_with(self.cx, |shell, _| shell.confirming.is_some())
    }

    fn says(&mut self, why: &str) -> bool {
        self.tree().has("Alert", why)
    }

    fn proofs(&self) -> Vec<(String, Option<String>)> {
        let sent = self.sent.borrow();
        let proofs = sent.iter().map(|p| p.clone().expect("a proof"));
        proofs.map(|p| (p.password, p.code)).collect()
    }

    /// The keys are back where they were.
    fn is_as_before(&mut self) -> bool {
        let before = self.before.clone();
        !self.is_open() && self.cx.update(|window, _| before.is_focused(window))
    }
}

fn sent(password: &str, code: Option<&str>) -> (String, Option<String>) {
    (password.into(), code.map(Into::into))
}

#[gpui::test]
fn the_right_password_does_it_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![]);
    let tree = o.tree();
    let sheet = tree.labelled("Make a new token for Poll?");
    assert_eq!(sheet.role, "Dialog");
    assert_eq!(sheet.description.as_deref(), Some(&*ask().detail));
    assert!(!tree.has("TextInput", "Two-step code"));
    // It has the keys at once.
    o.types("hunter two");
    let field = o.tree().labelled("Your password").clone();
    let shown = format!("{field:?}");
    assert!(!shown.contains("hunter"), "{shown}");
    o.keys("enter");
    assert_eq!(o.proofs(), [sent("hunter two", None)]);
    assert_eq!(*o.told.borrow(), [true]);
    assert!(o.is_as_before());
}

#[gpui::test]
fn a_wrong_one_is_asked_again_and_the_page_hears_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![ClientError::WrongPassword]);
    o.types("wrong");
    o.keys("enter");
    assert!(o.is_open() && o.says("That password is wrong."));
    assert_eq!(*o.told.borrow(), [false]);
    // The field is empty and has the keys.
    o.types("right");
    press(o.cx, "password-go");
    assert_eq!(o.proofs(), [sent("wrong", None), sent("right", None)]);
    assert_eq!(*o.told.borrow(), [false, true]);
    assert!(o.is_as_before());
}

#[gpui::test]
fn too_many_tries_says_when_and_keeps_what_was_typed(cx: &mut TestAppContext) {
    let limited = ClientError::RateLimited {
        retry_after_s: 30,
        limit: None,
    };
    let mut o = open(cx, vec![limited]);
    o.types("right");
    o.keys("enter");
    assert!(o.is_open() && o.says("Too many attempts. Try again in 0:30."));
    o.keys("enter");
    assert_eq!(o.proofs(), [sent("right", None), sent("right", None)]);
    assert!(!o.is_open());
}

#[gpui::test]
fn a_two_step_code_is_asked_for_when_the_server_does(cx: &mut TestAppContext) {
    let wrong = ClientError::Refused(WRONG_CODE.into());
    let mut o = open(cx, vec![ClientError::TwoFactorRequired, wrong]);
    o.types("right");
    o.keys("enter");
    assert!(o.is_open() && o.says(NOT_A_CODE));
    // The password stays, and the code has the keys. Only digits go in.
    o.keys("enter");
    assert_eq!(o.proofs().len(), 1, "no code yet: nothing is sent");
    o.types("12x34 56");
    o.keys("enter");
    assert!(o.says(WRONG_CODE));
    o.types("654321");
    o.keys("enter");
    let all = [
        sent("right", None),
        sent("right", Some("123456")),
        sent("right", Some("654321")),
    ];
    assert_eq!(o.proofs(), all);
    assert!(!o.is_open());
}

#[gpui::test]
fn the_code_is_there_from_the_start_with_two_step_sign_in_on(cx: &mut TestAppContext) {
    let served = client_served(|asked| async move {
        match asked.path.contains("two-factor") {
            true => (200, r#"{"enabled_at":"2026-12-01T09:00:00Z"}"#.to_owned()),
            false => (404, "{}".to_owned()),
        }
    });
    served.1.pretend_server_has_two_factor(true);
    let o = open_with(cx, served, true, vec![]);
    let there = |cx: &mut VisualTestContext| a11y_tree::tree(cx).has("TextInput", "Two-step code");
    assert!(run_jobs_until(&o.rt, o.cx, there));
}

#[gpui::test]
fn every_way_out_sends_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![]);
    let client = o.shell.read_with(o.cx, |shell, _| shell.client.clone());
    let ways: [fn(&mut Opened<'_>); 5] = [
        |o| o.keys("escape"),
        |o| press(o.cx, "password-cancel"),
        // Beside it.
        |o| {
            let corner = point(px(3.0), px(3.0));
            o.cx.simulate_click(corner, Modifiers::none());
        },
        // Cancel by the keys: Enter on it means that.
        |o| o.keys("tab enter"),
        // From a button.
        |o| o.keys("tab escape"),
    ];
    for (n, way) in ways.into_iter().enumerate() {
        o.types("right");
        way(&mut o);
        assert!(o.is_as_before(), "{n}");
        assert!(o.sent.borrow().is_empty(), "{n}");
        o.ask(&client);
        assert!(o.is_open(), "{n}");
    }
}

#[gpui::test]
fn without_a_password_nothing_is_sent(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![]);
    o.keys("enter");
    assert!(o.is_open() && o.says("Enter your password."));
    assert!(o.sent.borrow().is_empty());
}

/// Another password wouldn't help: the page says why, with what was filled in still there.
#[gpui::test]
fn what_isnt_about_the_password_is_the_pages_to_say(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![ClientError::Refused("That app is gone.".into())]);
    o.types("right");
    o.keys("enter");
    assert_eq!(*o.told.borrow(), [true]);
    assert!(o.is_as_before());
}

/// The page that asked went away with the request: the password doesn't stay on screen.
#[gpui::test]
fn it_closes_when_nobody_will_answer(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![]);
    let held: Rc<RefCell<Option<Given>>> = Rc::default();
    let holds = held.clone();
    o.shell.update(o.cx, |shell, cx| {
        let sheet = shell.sheet_for_tests().clone();
        sheet.update(cx, |sheet, _| {
            sheet.on_password = Rc::new(move |given, _, _| *holds.borrow_mut() = Some(given));
        });
    });
    o.types("right");
    o.keys("enter");
    assert!(o.is_open() && held.borrow().is_some(), "it waits");
    held.borrow_mut().take();
    assert!(o.is_as_before());
}

#[gpui::test]
fn tab_stays_in_it(cx: &mut TestAppContext) {
    let o = open(cx, vec![]);
    let scope = o.cx.update(|_, cx| {
        let shell = o.shell.read(cx);
        shell.sheet_for_tests().read(cx).focus.clone()
    });
    let stops = crate::form::testing::tab_stops(o.cx, &scope, 6);
    assert_eq!(crate::form::testing::distinct(&stops), 3);
}

/// In a window too low for it, the keys still go where you can see.
#[gpui::test]
fn it_scrolls_in_a_low_window(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![ClientError::TwoFactorRequired]);
    // Lower than it is, so that it has to scroll.
    let small = size(px(crate::NARROWEST_WINDOW), px(300.0));
    o.cx.simulate_resize(small);
    o.types("right");
    o.keys("enter");
    o.keys("tab tab");
    for _ in 0..3 {
        o.shell.update(o.cx, |_, cx| cx.notify());
        o.cx.run_until_parked();
    }
    for button in ["password-cancel", "password-go"] {
        let at = o.cx.debug_bounds(button).expect(button);
        assert!(
            at.bottom() <= small.height && at.right() <= small.width,
            "{button}: {at:?}"
        );
        assert!(
            at.left() >= px(0.0) && at.top() >= px(0.0),
            "{button}: {at:?}"
        );
    }
}

#[gpui::test]
fn a_server_that_doesnt_ask_gets_the_question_alone(cx: &mut TestAppContext) {
    let mut o = open_with(cx, offline_client(), false, vec![]);
    let tree = o.tree();
    assert_eq!(
        tree.one("AlertDialog").label.as_deref(),
        Some(&*ask().title)
    );
    assert!(!tree.has("TextInput", "Your password"));
    o.keys("enter");
    assert_eq!(*o.sent.borrow(), [None]);
}

#[gpui::test]
fn it_goes_along_with_the_apps_look(cx: &mut TestAppContext) {
    let o = open(cx, vec![]);
    let colors = |cx: &mut VisualTestContext| {
        o.shell.read_with(cx, |shell, cx| {
            let sheet = shell.sheet_for_tests().read(cx);
            (sheet.theme.colors.bg, shell.theme.colors.bg)
        })
    };
    let before = colors(o.cx);
    let dark = before.0 != Theme::load(false).colors.bg;
    o.shell.update(o.cx, |shell, cx| {
        shell.theme = Theme::load(!dark);
        shell.retheme_question(cx);
    });
    let after = colors(o.cx);
    assert!(after.0 != before.0 && after.0 == after.1);
}
