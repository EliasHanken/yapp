//! Settings › Account › Passkeys as assistive technology and the keyboard get it: each
//! step, what every answer shows, and the ticked list of a password change. No server:
//! the answers are given to the section, and its jobs aren't run.

use gpui::{Entity, TestAppContext, VisualTestContext};
use time::macros::datetime;
use yapp_domain::PasskeyId;

use super::super::tests::{Runs, everything_on, panel};
use super::super::{SettingsPanel, SettingsTab, two_factor};
use super::*;
use crate::a11y_tree;

fn passkey(name: &str) -> PasskeyDto {
    PasskeyDto {
        id: PasskeyId::new(),
        name: name.into(),
        created_at: datetime!(2026-12-22 09:00:00 UTC),
        last_used_at: None,
        works: true,
    }
}

struct Page<'a> {
    panel: Entity<SettingsPanel>,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    _rt: Runs,
}

fn page(cx: &mut TestAppContext, list: Vec<PasskeyDto>) -> Page<'_> {
    let (panel, cx, rt, client) = panel(cx, SettingsTab::Account);
    everything_on(&panel, cx, &rt, &client);
    let mut page = Page {
        panel,
        cx,
        client,
        _rt: rt,
    };
    page.hold(list);
    page
}

impl Page<'_> {
    fn hold(&mut self, list: Vec<PasskeyDto>) {
        self.client.pretend_passkeys(true, Some(list));
        self.on(|p, _, cx| p.follow_list(cx));
    }

    fn on<R>(
        &mut self,
        f: impl FnOnce(&mut PasskeysSection, &mut Window, &mut Context<PasskeysSection>) -> R,
    ) -> R {
        let section = (self.cx).update(|_, cx| self.panel.read(cx).passkeys.clone());
        let done = (self.cx).update(|window, cx| section.update(cx, |p, cx| f(p, window, cx)));
        self.cx.run_until_parked();
        done
    }

    fn buttons(&mut self) -> Vec<String> {
        a11y_tree::tree(self.cx).buttons_in("Passkeys")
    }

    fn notice(&mut self) -> Option<Result<String, String>> {
        self.on(|p, _, _| p.notice.clone())
    }

    /// The page open in the browser, and what waits for it.
    fn open_browser(&mut self) -> AbortHandle {
        self.on(|p, window, cx| {
            let waiting = p.rt.spawn(std::future::pending::<()>()).abort_handle();
            let address = "https://chat.example.org/passkeys/secret-address".to_owned();
            let page = InBrowser::open(address, waiting.clone(), cx);
            p.go(Step::Browser(page), window, cx);
            waiting
        })
    }
}

#[gpui::test]
fn each_passkey_can_be_named_and_removed(cx: &mut TestAppContext) {
    let mut p = page(cx, vec![passkey("Desk"), passkey("Blue key")]);
    assert_eq!(
        p.buttons(),
        [
            "Rename Desk",
            "Remove Desk",
            "Rename Blue key",
            "Remove Blue key",
            "Add a passkey"
        ]
    );
    let blue = p.on(|p, _, _| p.list.loaded().unwrap()[1].id);
    p.on(|p, window, cx| p.open_rename(blue, window, cx));
    assert_eq!(
        p.on(|p, _, cx| p.name.read(cx).text().to_owned()),
        "Blue key"
    );
    p.on(|p, window, cx| p.open(Step::Remove(blue), window, cx));
    p.on(|p, window, cx| p.submit(window, cx));
    assert_eq!(p.notice(), Some(Err("Enter your password.".into())));

    // Removed on another device meanwhile: there's nothing left to remove.
    p.hold(vec![passkey("Desk")]);
    assert!(p.on(|p, _, _| matches!(p.step, Step::List)));
}

#[gpui::test]
fn a_server_without_them_shows_nothing_of_them(cx: &mut TestAppContext) {
    let mut p = page(cx, vec![passkey("Desk")]);
    let shown = |p: &mut Page, what| a11y_tree::tree(p.cx).has("Group", what);
    assert!(shown(&mut p, "Passkeys") && shown(&mut p, "Passkeys to keep"));
    p.client.pretend_passkeys(false, None);
    p.on(|_, _, cx| cx.notify());
    assert!(!shown(&mut p, "Passkeys") && !shown(&mut p, "Passkeys to keep"));
}

/// The server moved: one made for its old address says so, and is added again or removed.
#[gpui::test]
fn one_for_the_servers_old_address_is_added_again(cx: &mut TestAppContext) {
    let old = |name: &str| PasskeyDto {
        works: false,
        ..passkey(name)
    };
    let mut p = page(cx, vec![old("Desk"), passkey("Blue key")]);
    assert_eq!(
        p.buttons(),
        [
            "Add Desk again",
            "Remove Desk",
            "Rename Blue key",
            "Remove Blue key",
            "Add a passkey"
        ]
    );
    // Old ones take no room, and aren't a way in without the two-step code.
    p.hold((0..10).map(|n| old(&n.to_string())).collect());
    assert!(p.buttons().contains(&"Add a passkey".to_owned()));
    assert_eq!(two_factor::passkeys_note(&[old("Desk")]), None);
}

#[gpui::test]
fn adding_says_the_password_stays(cx: &mut TestAppContext) {
    let mut p = page(cx, Vec::new());
    p.on(|p, window, cx| p.open(Step::Password, window, cx));
    assert!(a11y_tree::tree(p.cx).has("Note", view::PASSWORD_STAYS));
}

#[gpui::test]
fn the_most_there_can_be_offers_no_more(cx: &mut TestAppContext) {
    let mut p = page(cx, (0..10).map(|n| passkey(&n.to_string())).collect());
    assert!(!p.buttons().contains(&"Add a passkey".to_owned()));
}

#[gpui::test]
fn adding_asks_for_the_password_and_for_the_code_when_its_on(cx: &mut TestAppContext) {
    let mut p = page(cx, Vec::new());
    p.on(|p, window, cx| p.open(Step::Password, window, cx));
    assert_eq!(p.buttons(), ["Continue", "Cancel"]);
    let code_asked = |p: &mut Page| a11y_tree::tree(p.cx).has("TextInput", "Two-step code");
    assert!(!code_asked(&mut p));
    p.on(|p, window, cx| {
        p.password.update(cx, |i, cx| i.set_text("right", cx));
        p.needs_code = true;
        p.failed(&ClientError::TwoFactorRequired, window, cx);
    });
    assert!(code_asked(&mut p));
    let typed = |p: &mut Page| p.on(|p, _, cx| p.password.read(cx).text().to_owned());
    assert_eq!(typed(&mut p), "right", "only the code is missing");
    p.on(|p, window, cx| p.failed(&ClientError::WrongPassword, window, cx));
    assert_eq!(typed(&mut p), "");
    assert_eq!(p.notice(), Some(Err("That password is wrong.".into())));
}

#[gpui::test]
fn back_from_the_browser_the_new_one_gets_a_name(cx: &mut TestAppContext) {
    let mut p = page(cx, Vec::new());
    p.open_browser();
    assert_eq!(p.buttons(), ["Open the page again", "Cancel"]);
    let nodes = a11y_tree::tree(p.cx).nodes;
    let shown = |text: &Option<String>| text.as_ref().is_some_and(|t| t.contains("secret-address"));
    assert!(!nodes.iter().any(|n| shown(&n.label) || shown(&n.value)));

    let made = passkey("Passkey");
    let id = made.id;
    p.client.pretend_passkeys(true, Some(vec![made]));
    p.on(|p, window, cx| p.browser_answered(Ok((id, true)), window, cx));
    assert!(p.on(|p, _, _| matches!(p.step, Step::Name { new: true, .. })));
    let said = p.notice().unwrap().unwrap();
    assert!(said.contains("make new ones below"), "{said}");
    assert!(!added_note(false).contains("recovery"));
    for codes_needed in [true, false] {
        let next_time = "Next time you can sign in with it, without your password or a code.";
        assert!(added_note(codes_needed).contains(next_time));
    }
    assert!(
        p.buttons()
            .ends_with(&["Save".into(), "Not now".into(), "Remove it".into()])
    );
}

#[gpui::test]
fn giving_up_stops_the_wait_and_says_nothing_later(cx: &mut TestAppContext) {
    let mut p = page(cx, Vec::new());
    p.open_browser();
    let late = || ClientError::Refused("Nothing came back.".into());
    p.on(|p, window, cx| p.browser_answered(Err(late()), window, cx));
    assert_eq!(p.notice(), Some(Err("Nothing came back.".into())));
    let waiting = p.open_browser();
    assert!(!waiting.is_finished());
    p.on(|p, window, cx| p.open(Step::List, window, cx));
    p._rt.block_on(tokio::task::yield_now());
    assert!(waiting.is_finished(), "it stopped listening");
    p.on(|p, window, cx| p.browser_answered(Err(late()), window, cx));
    assert_eq!(p.notice(), None);
}

#[gpui::test]
fn a_password_change_keeps_the_ticked_ones(cx: &mut TestAppContext) {
    let (desk, blue) = (passkey("Desk"), passkey("Blue key"));
    let (desk_id, blue_id) = (desk.id, blue.id);
    let mut p = page(cx, vec![desk, blue]);
    let boxes = |p: &mut Page| {
        let tree = a11y_tree::tree(p.cx);
        let inside = tree.children_of(tree.labelled("Passkeys to keep"));
        (inside.into_iter().filter(|n| n.role == "CheckBox"))
            .map(|n| (n.label.clone().unwrap(), n.toggled.clone().unwrap()))
            .collect::<Vec<_>>()
    };
    // With when it was added and used: two can have the same name.
    let ticked = |name: &str, on: &str| {
        let label = format!("{name}. Added 22 Dec 2026 · never used");
        (label, on.to_owned())
    };
    assert_eq!(
        boxes(&mut p),
        [ticked("Desk", "True"), ticked("Blue key", "True")]
    );
    assert_eq!(p.on(|p, _, _| p.kept()), Ok(vec![desk_id, blue_id]));
    p.on(|p, _, cx| p.keep(blue_id, false, cx));
    assert_eq!(
        boxes(&mut p),
        [ticked("Desk", "True"), ticked("Blue key", "False")]
    );
    assert_eq!(p.on(|p, _, _| p.kept()), Ok(vec![desk_id]));
}

/// A password change removes every passkey it doesn't name, so one that can't name them
/// waits, or says so.
#[gpui::test]
fn a_password_change_never_removes_them_unseen(cx: &mut TestAppContext) {
    let mut p = page(cx, vec![passkey("Desk")]);
    p.on(|p, _, _| p.list = Remote::Loading);
    assert_eq!(p.on(|p, _, _| p.kept()), Err(STILL_LOADING));
    p.cx.update(|window, cx| {
        p.panel.update(cx, |panel, cx| {
            for input in panel.fields() {
                input.update(cx, |i, cx| i.set_text("a long password", cx));
            }
            panel.change_password(window, cx);
            assert!(!panel.changing);
            let said = panel.password_result.clone().unwrap().unwrap_err();
            assert!(said.contains("still loading"), "{said}");
        })
    });
    p.on(|p, _, _| p.list = Remote::Failed("Can't reach the server.".into()));
    assert_eq!(p.on(|p, _, _| p.kept()), Ok(Vec::new()));
    let (section, cx) = (p.panel.clone(), &mut *p.cx);
    let warned = cx.update(|_, cx| {
        section.update(cx, |panel, cx| {
            panel.passkeys.read(cx).keep_list(cx).is_some()
        })
    });
    assert!(warned, "it says they all go: {}", view::ALL_GO);
}

#[test]
fn a_row_says_when_it_was_added_and_used() {
    let now = datetime!(2027-01-03 12:00:00 UTC);
    let line = |used| {
        let p = PasskeyDto {
            last_used_at: used,
            ..passkey("Desk")
        };
        view::when_line(&p, now, &TimeZone::UTC)
    };
    assert_eq!(line(None), "Added 22 Dec 2026 · never used");
    assert_eq!(line(Some(now)), "Added 22 Dec 2026 · used today");
    let before = datetime!(2027-01-02 23:00:00 UTC);
    assert_eq!(line(Some(before)), "Added 22 Dec 2026 · used 2 Jan 2027");
}

/// What Tab reaches from where the keys are, one press after another.
fn tabbed(p: &mut Page, presses: usize) -> Vec<String> {
    let next = |_| {
        p.cx.simulate_keystrokes("tab");
        let tree = a11y_tree::tree(p.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone()).unwrap_or_default()
    };
    (0..presses).map(next).collect()
}

/// Each step opens with the keys in its field, and Tab goes on in the order it's drawn.
#[gpui::test]
fn tab_goes_through_each_step_in_order(cx: &mut TestAppContext) {
    let mut p = page(cx, vec![passkey("Desk")]);
    let desk = p.on(|p, _, _| p.list.loaded().unwrap()[0].id);
    p.on(|p, window, cx| p.open(Step::Password, window, cx));
    assert_eq!(tabbed(&mut p, 2), ["Continue", "Cancel"]);
    p.cx.simulate_keystrokes("shift-tab shift-tab");
    p.cx.simulate_input("secret");
    let typed = p.on(|p, _, cx| p.password.read(cx).text().to_owned());
    assert_eq!(typed, "secret", "and back to the field");

    p.on(|p, window, cx| {
        p.needs_code = true;
        p.open(Step::Password, window, cx)
    });
    assert_eq!(tabbed(&mut p, 3), ["Two-step code", "Continue", "Cancel"]);
    p.on(|p, window, cx| {
        p.open(
            Step::Name {
                id: desk,
                new: true,
            },
            window,
            cx,
        )
    });
    assert_eq!(tabbed(&mut p, 3), ["Save", "Not now", "Remove it"]);
    p.on(|p, window, cx| p.open(Step::Remove(desk), window, cx));
    assert_eq!(tabbed(&mut p, 2), ["Remove", "Cancel"]);
}

/// Before the app has connected since it was opened, it doesn't know whether there are any.
#[gpui::test]
fn a_password_change_waits_until_its_known_whether_there_are_any(cx: &mut TestAppContext) {
    let (panel, cx, _rt, client) = panel(cx, SettingsTab::Account);
    let change = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                for input in panel.fields() {
                    input.update(cx, |i, cx| i.set_text("a long password", cx));
                }
                panel.change_password(window, cx);
                (panel.changing, panel.password_result.clone())
            })
        })
    };
    assert_eq!(change(cx), (false, Some(Err(NOT_CONNECTED.into()))));
    client.pretend_passkeys(false, None);
    let kept = cx.update(|_, cx| panel.read(cx).passkeys.read(cx).kept());
    assert_eq!(kept, Ok(Vec::new()), "a server that has none");
}

/// A form that opens under the page's edge scrolls up, down to its button.
#[gpui::test]
fn a_step_opens_with_all_of_it_in_view(cx: &mut TestAppContext) {
    let mut p = page(cx, vec![passkey("Desk"), passkey("Blue key")]);
    p.cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(600.0)));
    let scroll = (p.cx).update(|_, cx| p.panel.read(cx).frame.scroll.clone());
    let blue = p.on(|p, _, _| p.list.loaded().unwrap()[1].id);
    for step in [Step::Password, Step::Remove(blue)] {
        p.on(|_, _, _| scroll.set_offset(Default::default()));
        p.on(|p, window, cx| p.open(step, window, cx));
        let button = p.cx.debug_bounds("passkey-go").expect("its button");
        let shown = scroll.bounds();
        assert!(shown.contains(&button.origin) && shown.contains(&button.bottom_right()));
        assert!(scroll.offset().y < gpui::px(0.0), "it was under the edge");
    }
    // Scrolled away from by hand, it stays away.
    p.on(|_, _, cx| {
        scroll.set_offset(Default::default());
        cx.notify();
    });
    assert_eq!(scroll.offset().y, gpui::px(0.0));
}

#[test]
fn removing_one_says_that_its_devices_stay_signed_in() {
    assert!(REMOVED.contains("stay signed in") && REMOVED.contains("Settings › Devices"));
}

#[gpui::test]
fn each_passkey_says_when_it_was_made_and_used(cx: &mut TestAppContext) {
    let old = PasskeyDto {
        works: false,
        ..passkey("Old phone")
    };
    let laptop = passkey("Laptop");
    let mut p = page(cx, vec![laptop.clone(), passkey("Phone"), old]);
    let line =
        p.on(|p, _, _| super::view::when_line(&laptop, time::OffsetDateTime::now_utc(), &p.tz));
    let tree = a11y_tree::tree(p.cx);
    tree.explains(&["Made for this server's old address. Add it again to use it here."]);
    // Two were made the same day.
    let notes = tree.with_role("Note").into_iter();
    let made = notes.filter(|n| n.label.as_deref() == Some(line.as_str()));
    assert_eq!(made.count(), 2, "{line}");
}
