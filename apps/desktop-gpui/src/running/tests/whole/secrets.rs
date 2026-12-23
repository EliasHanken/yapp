//! A bot's token on the Apps page is shown once: leaving it uncopied asks first.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

const COPY: &str = "Copy token";

/// The Apps page, with a new token of Poll's to copy.
fn show_a_token(run: &mut RunPanel, cx: &mut Context<RunPanel>) {
    run.select_tab(RunPage::Apps, cx);
    let apps = run.setup.apps.clone().expect("theirs");
    apps.update(cx, |page, cx| page.pretend_new_token(cx));
}

#[gpui::test]
fn going_to_another_page_asks_once(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Apps);
    let asked: Rc<RefCell<Vec<Confirmation>>> = Rc::default();
    let (log, view) = (asked.clone(), p.view.clone());
    p.cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &RunEvent, _| {
            if let RunEvent::Confirm(question) = event {
                log.borrow_mut().push(question.clone());
            }
        })
        .detach();
    });
    p.view.update(p.cx, show_a_token);
    p.view.update(p.cx, |p, cx| p.go_to(RunPage::People, cx));
    p.cx.run_until_parked();
    assert_eq!(p.on(), RunPage::Apps);
    assert!(a11y_tree::tree(p.cx).has("Button", COPY));
    let question = asked.borrow_mut().pop().expect("a question");
    assert_eq!(question.ask.title, "You haven't copied this");
    p.cx.update(|window, cx| (question.on_yes)(window, cx));
    p.cx.run_until_parked();
    assert_eq!(p.on(), RunPage::People);
    p.view.update(p.cx, |p, cx| p.go_to(RunPage::Apps, cx));
    assert!(!a11y_tree::tree(p.cx).has("Button", COPY), "it's gone");

    // Copied: nothing to ask, and it isn't kept behind the other page either.
    p.view.update(p.cx, |run, cx| {
        show_a_token(run, cx);
        let apps = run.setup.apps.clone().expect("theirs");
        apps.update(cx, |page, cx| page.pretend_copied(cx));
        run.go_to(RunPage::People, cx);
        assert_eq!(run.frame.tab, RunPage::People);
        run.go_to(RunPage::Apps, cx);
    });
    p.cx.run_until_parked();
    assert!(asked.borrow().is_empty());
    assert!(!a11y_tree::tree(p.cx).has("Button", COPY));
}

#[gpui::test]
fn closing_the_window_asks_too(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let mut o = open(cx, vec![home], vec![]);
    // Escape, and what would open something else in its place.
    for close in ["escape", "cmd-,", "cmd-k"] {
        o.shell(|s, window, cx| {
            let run = s.open_run(0, RunPage::Apps, window, cx).expect("yours");
            run.update(cx, show_a_token);
        });
        o.cx.simulate_keystrokes(close);
        let tree = a11y_tree::tree(o.cx);
        let buttons = tree.buttons_in("You haven't copied this");
        assert_eq!(buttons, ["Stay", "Leave"], "{close}");
        o.cx.simulate_keystrokes("enter");
        assert!(o.shell(|s, _, _| s.run_panel().is_some()), "{close}");
        o.cx.simulate_keystrokes(close);
        o.tab_to("Leave");
        o.press("enter");
        assert!(!o.shell(|s, _, _| s.has_modal()), "{close}");
    }
}
