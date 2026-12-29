//! A bot's token on the Apps page, and a webhook's address on Webhooks, are shown once:
//! leaving one uncopied asks first.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// The pages with something that's shown once, and the button that copies it.
const ONCE: [(RunPage, &str); 2] = [
    (RunPage::Apps, "Copy token"),
    (RunPage::Webhooks, "Copy URL"),
];

/// What the button that leads out of Run is called.
const BACK: &str = "Back to #general";

/// `page`, with something new on it to copy.
fn show_new(run: &mut RunPanel, page: RunPage, cx: &mut Context<RunPanel>) {
    run.select_tab(page, cx);
    if page == RunPage::Apps {
        let apps = run.setup.apps.clone().expect("theirs");
        apps.update(cx, |page, cx| page.pretend_new_token(cx));
    } else {
        let webhooks = run.setup.webhooks.clone().expect("theirs");
        webhooks.update(cx, |page, cx| page.pretend_new_url(cx));
    }
}

/// It was copied.
fn copy(run: &mut RunPanel, page: RunPage, cx: &mut Context<RunPanel>) {
    if page == RunPage::Apps {
        let apps = run.setup.apps.clone().expect("theirs");
        apps.update(cx, |page, cx| page.pretend_copied(cx));
    } else {
        let webhooks = run.setup.webhooks.clone().expect("theirs");
        webhooks.update(cx, |page, cx| page.pretend_copied(cx));
    }
}

/// Going from `once` to another page asks, until what's there is copied.
fn another_page_asks(cx: &mut TestAppContext, (once, button): (RunPage, &str)) {
    let mut p = page(cx, Standing::built_in(Role::Owner), once);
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
    p.view.update(p.cx, |p, cx| show_new(p, once, cx));
    p.view.update(p.cx, |p, cx| p.go_to(RunPage::People, cx));
    p.cx.run_until_parked();
    assert_eq!(p.on(), once);
    assert!(a11y_tree::tree(p.cx).has("Button", button));
    let question = asked.borrow_mut().pop().expect("a question");
    assert_eq!(question.ask.title, "You haven't copied this");
    p.cx.update(|window, cx| (question.on_yes)(window, cx));
    p.cx.run_until_parked();
    assert_eq!(p.on(), RunPage::People);
    p.view.update(p.cx, |p, cx| p.go_to(once, cx));
    assert!(!a11y_tree::tree(p.cx).has("Button", button), "it's gone");

    // Copied: nothing to ask, and it isn't kept behind the other page either.
    p.view.update(p.cx, |run, cx| {
        show_new(run, once, cx);
        copy(run, once, cx);
        run.go_to(RunPage::People, cx);
        assert_eq!(run.frame.tab, RunPage::People);
        run.go_to(once, cx);
    });
    p.cx.run_until_parked();
    assert!(asked.borrow().is_empty());
    assert!(!a11y_tree::tree(p.cx).has("Button", button));
}

#[gpui::test]
fn going_to_another_page_asks_once(cx: &mut TestAppContext) {
    another_page_asks(cx, ONCE[0]);
}

#[gpui::test]
fn going_from_webhooks_asks_once_too(cx: &mut TestAppContext) {
    another_page_asks(cx, ONCE[1]);
}

/// Leave Run in `way`: with its button, or keys.
fn close(o: &mut Opened<'_>, way: &str) {
    if way == BACK {
        o.tab_to(way);
        o.press("enter");
    } else {
        o.cx.simulate_keystrokes(way);
    }
}

/// Leaving Run on `once` in `way` asks, and stays or goes as you say.
fn closing_asks(cx: &mut TestAppContext, once: RunPage, way: &str) {
    let mut o = shell(cx, Role::Owner);
    o.shell(|s, window, cx| {
        let run = s.open_run(0, once, window, cx).expect("yours");
        run.update(cx, |run, cx| show_new(run, once, cx));
    });
    close(&mut o, way);
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.buttons_in("You haven't copied this");
    assert_eq!(buttons, ["Stay", "Leave"], "{way}");
    o.cx.simulate_keystrokes("enter");
    assert!(o.shell(|s, _, _| s.run_panel().is_some()), "{way}");
    close(&mut o, way);
    o.tab_to("Leave");
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.run_panel().is_some()), "{way}");
    let settings = o.shell(|s, _, _| s.settings_page().is_some());
    assert_eq!(settings, way == "cmd-,", "{way}: where it was to lead");
}

#[gpui::test]
fn leaving_the_page_asks_too(cx: &mut TestAppContext) {
    for way in [BACK, "escape", "cmd-[", "cmd-,", "cmd-1"] {
        closing_asks(cx, RunPage::Apps, way);
    }
}

#[gpui::test]
fn the_way_back_asks_about_a_webhook(cx: &mut TestAppContext) {
    closing_asks(cx, RunPage::Webhooks, BACK);
}

#[gpui::test]
fn escape_asks_about_a_webhook(cx: &mut TestAppContext) {
    closing_asks(cx, RunPage::Webhooks, "escape");
}

#[gpui::test]
fn opening_settings_asks_about_a_webhook(cx: &mut TestAppContext) {
    closing_asks(cx, RunPage::Webhooks, "cmd-,");
}

#[gpui::test]
fn the_switcher_goes_over_a_webhook_and_leaves_it(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    o.shell(|s, window, cx| {
        let run = s.open_run(0, RunPage::Webhooks, window, cx).expect("yours");
        run.update(cx, |run, cx| show_new(run, RunPage::Webhooks, cx));
    });
    o.press("cmd-k");
    o.press("escape");
    assert!(a11y_tree::tree(o.cx).has("Button", "Copy URL"));
}

/// The keys go back to the name once a webhook is made.
#[gpui::test]
fn escape_in_a_field_beside_it_asks_too(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    o.shell(|s, window, cx| {
        let run = s.open_run(0, RunPage::Webhooks, window, cx).expect("yours");
        run.update(cx, |run, cx| show_new(run, RunPage::Webhooks, cx));
    });
    o.tab_to("Name");
    o.cx.simulate_keystrokes("escape");
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.buttons_in("You haven't copied this");
    assert_eq!(buttons, ["Stay", "Leave"]);
}
