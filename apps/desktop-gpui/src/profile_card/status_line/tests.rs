//! Your status on your card in the window: written, read back, set, cleared and put away,
//! by mouse and by keyboard.

use gpui::{Modifiers, TestAppContext};
use time::Duration;
use yapp_domain::{Presence, Role as WorkspaceRole};

use super::*;
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::{Opened, open, workspace};

/// Your card open, on a server with statuses in words, `text` your status going at
/// `clear_at`.
fn card<'a>(
    cx: &'a mut TestAppContext,
    text: Option<&str>,
    clear_at: Option<OffsetDateTime>,
) -> (Opened<'a>, Entity<StatusLine>) {
    let home = workspace("Home", WorkspaceRole::Member, &["general"]);
    let mut o = open(cx, vec![home], Vec::new());
    let status = o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_profile_extras(true);
        let sentence = text.map(|text| StatusTextDto {
            text: text.into(),
            clear_at,
        });
        s.client.pretend_my_status(Presence::Online, sentence);
        let me = s.client.user();
        let at = gpui::point(px(40.0), px(700.0));
        s.open_profile_card(me, crate::profile_card::Opener::ProfileBar, at, window, cx);
        s.status_on_card().expect("your card")
    });
    (o, status)
}

fn click(o: &mut Opened<'_>, selector: &'static str) {
    let at = (o.cx.debug_bounds(selector)).unwrap_or_else(|| panic!("{selector} drawn"));
    o.cx.simulate_click(at.center(), Modifiers::none());
    o.cx.run_until_parked();
}

fn says(o: &mut Opened<'_>, label: &str) -> bool {
    let tree = a11y_tree::tree(o.cx);
    tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
}

/// Whether something that didn't take is told as an alert starting with `why`. The shell's
/// own alerts, offline, are there too.
fn warned(o: &mut Opened<'_>, why: &str) -> bool {
    let tree = a11y_tree::tree(o.cx);
    let mut alerts = tree.nodes.iter().filter(|n| n.role == "Alert");
    alerts.any(|n| n.label.as_deref().is_some_and(|l| l.starts_with(why)))
}

/// What has the keys, by name.
fn at_keys(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let focused = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    focused.and_then(|n| n.label.clone())
}

fn planned(o: &mut Opened<'_>, status: &Entity<StatusLine>) -> Plan {
    let now = OffsetDateTime::now_utc();
    o.cx.update(|_, cx| {
        let line = status.read(cx);
        line.plan(line.draft.as_ref().expect("writing"), cx, now)
    })
}

fn words(o: &mut Opened<'_>, status: &Entity<StatusLine>) -> String {
    o.cx.update(|_, cx| status.read(cx).input.read(cx).text().to_owned())
}

fn is_open(o: &mut Opened<'_>, status: &Entity<StatusLine>) -> (bool, bool) {
    let writing = o.cx.update(|_, cx| status.read(cx).draft.is_some());
    (o.shell(|s, _, _| s.profile_card.is_open()), writing)
}

#[gpui::test]
fn an_end_in_the_words_is_said_before_its_set(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    o.tab_to("What are you up to?");
    o.press("enter");
    assert_eq!(at_keys(&mut o).as_deref(), Some("What you're up to"));
    assert!(says(&mut o, "Write “until 17:00” and it goes by itself."));
    o.cx.simulate_input("Painting until midnight");
    o.cx.run_until_parked();
    assert!(says(&mut o, "Goes at midnight, read from your words."));
    let plan = planned(&mut o, &status);
    assert_eq!(plan.text, "Painting");
    assert_eq!(
        plan.clear_at,
        StatusEnd::EndOfToday.at(OffsetDateTime::now_utc())
    );
}

#[gpui::test]
fn words_that_only_look_like_an_end_can_stay(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Waiting until 5 people are here");
    let plan = planned(&mut o, &status);
    assert_eq!(plan.text, "Waiting until 5 people are here");
    assert_eq!(plan.clear_at, None);

    o.cx.update(|_, cx| {
        let input = status.read(cx).input.clone();
        input.update(cx, |i, cx| i.set_text("Counting till 10", cx));
    });
    o.cx.run_until_parked();
    assert!(planned(&mut o, &status).read);
    click(&mut o, "status-end-0");
    let plan = planned(&mut o, &status);
    assert_eq!(
        (plan.text.as_str(), plan.clear_at),
        ("Counting till 10", None)
    );
    // Another end takes the words' place.
    click(&mut o, "status-end-1");
    assert_eq!(words(&mut o, &status), "Counting");
    let left = planned(&mut o, &status).clear_at.expect("an end") - OffsetDateTime::now_utc();
    assert!(left > Duration::minutes(29) && left <= Duration::minutes(30));
}

#[gpui::test]
fn an_icon_is_chosen_by_keyboard_and_stands_before_the_words(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    o.tab_to("Choose an icon");
    o.press("enter");
    o.tab_to("steaming bowl");
    o.press("enter");
    assert_eq!(at_keys(&mut o).as_deref(), Some("What you're up to"));
    assert_eq!(planned(&mut o, &status).text, "🍜 Lunch");
    assert!(says(&mut o, "Choose an icon, now steaming bowl"));
    click(&mut o, "status-icon");
    click(&mut o, "status-icon-13");
    assert_eq!(planned(&mut o, &status).text, "Lunch");
}

#[gpui::test]
fn the_icon_counts_towards_the_80_characters(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("🎨 Painting"), None);
    click(&mut o, "status-line");
    assert_eq!(
        words(&mut o, &status),
        "Painting",
        "the icon has its own place"
    );
    let write = |o: &mut Opened<'_>, n: usize| {
        o.cx.update(|_, cx| {
            let input = status.read(cx).input.clone();
            input.update(cx, |i, cx| i.set_text("a".repeat(n), cx));
        });
        o.cx.run_until_parked();
    };
    write(&mut o, 78);
    assert!(says(&mut o, "80/80"));
    write(&mut o, 79);
    assert!(says(&mut o, "81/80, too long"));
    click(&mut o, "status-set");
    assert!(
        !o.cx.update(|_, cx| status.read(cx).busy),
        "nothing is sent"
    );
    assert_eq!(is_open(&mut o, &status), (true, true));
}

#[gpui::test]
fn escape_puts_away_one_thing_at_a_time(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("Back Monday"), None);
    click(&mut o, "status-line");
    click(&mut o, "status-icon");
    assert!(o.cx.debug_bounds("status-icon-0").is_some());
    o.cx.simulate_keystrokes("escape");
    assert!(o.cx.debug_bounds("status-icon-0").is_none());
    assert_eq!(is_open(&mut o, &status), (true, true));
    o.cx.simulate_keystrokes("escape");
    assert_eq!(is_open(&mut o, &status), (true, false));
    let line = "Back Monday. Change your status";
    assert_eq!(at_keys(&mut o).as_deref(), Some(line));
    o.cx.simulate_keystrokes("escape");
    assert!(!is_open(&mut o, &status).0);
}

#[gpui::test]
fn escape_from_a_button_leaves_the_field_first_too(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.tab_to("1 hour");
    o.cx.simulate_keystrokes("escape");
    assert_eq!(is_open(&mut o, &status), (true, false));
}

#[gpui::test]
fn enter_sets_and_says_why_if_it_didnt_take(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch for 30 min");
    o.cx.simulate_keystrokes("enter");
    let answered = run_jobs_until(&o.rt, o.cx, |cx| cx.update(|_, cx| !status.read(cx).busy));
    assert!(answered, "the answer never came back");
    assert!(warned(&mut o, "Couldn't set your status: "));
    assert_eq!(is_open(&mut o, &status), (true, true));
    assert_eq!(
        words(&mut o, &status),
        "Lunch for 30 min",
        "nothing is lost"
    );
}

#[gpui::test]
fn once_its_set_the_line_is_back_with_the_keys(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    let handle = o.rt.handle().clone();
    o.cx.update(|window, cx| {
        let done = handle.spawn(async { Ok(()) });
        status.update(cx, |s, cx| s.run(done, "Couldn't", window, cx))
    });
    run_jobs_until(&o.rt, o.cx, |cx| cx.update(|_, cx| !status.read(cx).busy));
    assert_eq!(is_open(&mut o, &status), (true, false));
    assert_eq!(at_keys(&mut o).as_deref(), Some("What are you up to?"));
}

#[gpui::test]
fn nothing_changed_sends_nothing(cx: &mut TestAppContext) {
    let ends = OffsetDateTime::now_utc() + Duration::hours(1);
    let (mut o, status) = card(cx, Some("🎨 Back until 3"), Some(ends));
    click(&mut o, "status-line");
    let plan = planned(&mut o, &status);
    assert_eq!(plan.text, "🎨 Back until 3", "an older status is as it was");
    assert_eq!(plan.clear_at, Some(ends));
    o.cx.simulate_keystrokes("enter");
    assert!(!o.cx.update(|_, cx| status.read(cx).busy));
    assert_eq!(is_open(&mut o, &status), (true, false));
}

#[gpui::test]
fn emptied_or_crossed_out_it_asks_to_clear(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("Back Monday"), None);
    let cleared = |o: &mut Opened<'_>| {
        run_jobs_until(&o.rt, o.cx, |cx| cx.update(|_, cx| !status.read(cx).busy));
        warned(o, "Couldn't clear your status: ")
    };
    o.tab_to("Clear your status");
    o.press("enter");
    assert!(
        cleared(&mut o),
        "offline: it asked the client, which couldn't"
    );
    click(&mut o, "status-line");
    assert!(!warned(&mut o, "Couldn't"), "starting again puts it away");
    o.cx.update(|_, cx| {
        let input = status.read(cx).input.clone();
        input.update(cx, |i, cx| i.set_text("", cx));
    });
    o.cx.simulate_keystrokes("enter");
    assert!(cleared(&mut o));
}

#[gpui::test]
fn choosing_how_youre_shown_says_on_the_card_if_it_didnt_take(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Online;
        cx.notify();
    });
    o.tab_to("Idle");
    o.press("enter");
    let failed = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| status.read(cx).problem.is_some())
    });
    assert!(failed);
    assert!(warned(&mut o, "Couldn't change how you're shown: "));
    assert!(is_open(&mut o, &status).0);
}

#[gpui::test]
fn the_palette_opens_your_card_with_the_field_ready(cx: &mut TestAppContext) {
    let (mut o, _) = card(cx, Some("Back Monday"), None);
    o.shell(|s, window, cx| s.close_profile_card(window, cx));
    o.shell(|s, window, cx| s.run_command(crate::palette::Command::StatusSentence, window, cx));
    assert!(o.shell(|s, _, _| s.profile_card.is_open()));
    assert_eq!(at_keys(&mut o).as_deref(), Some("What you're up to"));
}

#[gpui::test]
fn without_statuses_in_words_your_card_has_no_line_for_one(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_profile_extras(false);
        cx.notify();
    });
    assert!(o.cx.debug_bounds("status-line").is_none());
    o.shell(|s, window, cx| s.write_status(window, cx));
    assert_eq!(is_open(&mut o, &status), (true, false));
}
