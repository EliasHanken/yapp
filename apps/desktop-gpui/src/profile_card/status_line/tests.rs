//! Your status on your card in the window: written, read back, set, cleared and put away,
//! by mouse and by keyboard.

use std::time::Instant;

use gpui::{Modifiers, TestAppContext};
use time::Duration;
use tokio::sync::oneshot;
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
        s.open_profile_card(me, crate::profile_card::Opener::YourPicture, at, window, cx);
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
    o.cx.update(|_, cx| {
        let line = status.read(cx);
        line.plan(line.draft.as_ref().expect("writing"), cx)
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
    assert_eq!(planned(&mut o, &status).text, "Counting");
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
    let lit = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let lit = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.active.as_ref());
        lit.and_then(|n| n.label.clone())
    };
    assert_eq!(lit(&mut o).as_deref(), Some("No icon"), "what's chosen now");
    // Up a row, to the first of it, and along to the third.
    o.cx.simulate_keystrokes("home right right");
    assert_eq!(lit(&mut o).as_deref(), Some("steaming bowl"));
    // Held, it picks once, and doesn't go on to set the status.
    o.hold("enter", 2);
    o.comes_up("enter");
    assert_eq!(is_open(&mut o, &status), (true, true));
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
    assert!(!a11y_tree::tree(o.cx).labelled("Set").disabled);
    click(&mut o, "status-set");
    let why = StatusText::parse(&planned(&mut o, &status).text).expect_err("too long");
    let why = errors::sentence(&why.to_string());
    assert!(a11y_tree::tree(o.cx).has("Alert", &why), "{why}");
    assert!(
        !o.cx.update(|_, cx| status.read(cx).busy),
        "nothing is sent"
    );
    assert_eq!(is_open(&mut o, &status), (true, true));
}

#[gpui::test]
fn escape_puts_away_one_thing_at_a_time(cx: &mut TestAppContext) {
    one_thing_at_a_time("escape", cx);
}

#[gpui::test]
fn the_back_key_puts_away_one_thing_at_a_time_too(cx: &mut TestAppContext) {
    one_thing_at_a_time("cmd-[", cx);
}

/// The icons, then what you write, then the card.
fn one_thing_at_a_time(key: &str, cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("Back Monday"), None);
    click(&mut o, "status-line");
    click(&mut o, "status-icon");
    assert!(o.cx.debug_bounds("status-icon-0").is_some());
    o.cx.simulate_keystrokes(key);
    assert!(o.cx.debug_bounds("status-icon-0").is_none());
    assert_eq!(is_open(&mut o, &status), (true, true));
    o.cx.simulate_keystrokes(key);
    assert_eq!(is_open(&mut o, &status), (true, false));
    let line = "Back Monday. Change your status";
    assert_eq!(at_keys(&mut o).as_deref(), Some(line));
    o.cx.simulate_keystrokes(key);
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

/// A save of what's written that's on its way until told to finish.
fn slow_save(o: &mut Opened<'_>, status: &Entity<StatusLine>) -> oneshot::Sender<()> {
    let (finish, finished) = oneshot::channel();
    let job = crate::job::Jobs::on(o.rt.handle()).spawn(async move {
        let _ = finished.await;
        Ok(())
    });
    o.cx.update(|window, cx| status.update(cx, |s, cx| s.run(job, "Couldn't", window, cx)));
    o.cx.run_until_parked();
    finish
}

fn finish(o: &mut Opened<'_>, status: &Entity<StatusLine>, save: oneshot::Sender<()>) {
    save.send(()).expect("still waiting");
    let done = run_jobs_until(&o.rt, o.cx, |cx| cx.update(|_, cx| !status.read(cx).busy));
    assert!(done, "the answer never came back");
}

fn open_again(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        let (me, at) = (s.client.user(), gpui::point(px(40.0), px(700.0)));
        s.open_profile_card(me, crate::profile_card::Opener::YourPicture, at, window, cx);
    });
}

/// What's said under the composer, once something is.
fn said_below(o: &mut Opened<'_>) -> String {
    assert!(o.until(|s| s.composer_notice.is_some()), "nothing was said");
    let line = |s: &mut crate::shell::Shell| s.composer_notice.as_ref()?.line(Instant::now());
    o.shell(|s, _, _| line(s)).expect("a line")
}

#[gpui::test]
fn once_its_set_the_line_is_back_with_the_keys(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    let save = slow_save(&mut o, &status);
    finish(&mut o, &status, save);
    assert_eq!(is_open(&mut o, &status), (true, false));
    assert_eq!(at_keys(&mut o).as_deref(), Some("What are you up to?"));
}

#[gpui::test]
fn what_you_write_while_its_being_set_stays(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    let save = slow_save(&mut o, &status);
    o.cx.simulate_input(" with Bo");
    finish(&mut o, &status, save);
    assert_eq!(is_open(&mut o, &status), (true, true));
    assert_eq!(words(&mut o, &status), "Lunch with Bo");
    assert_eq!(at_keys(&mut o).as_deref(), Some("What you're up to"));
}

#[gpui::test]
fn a_slow_save_leaves_the_keys_where_youve_gone(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    let save = slow_save(&mut o, &status);
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    let keys = |o: &mut Opened<'_>| o.cx.update(|window, cx| window.focused(cx));
    let there = keys(&mut o);
    finish(&mut o, &status, save);
    assert!(!is_open(&mut o, &status).1, "it's set");
    assert!(there.is_some() && keys(&mut o) == there);
}

#[gpui::test]
fn an_end_that_passes_before_its_set_isnt_set_as_tomorrows(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Painting until midnight");
    o.cx.update(|_, cx| {
        status.update(cx, |s, cx| {
            let passed = OffsetDateTime::now_utc() - Duration::minutes(1);
            let draft = s.draft.as_mut().expect("writing");
            draft.ending.pretend_at(passed);
            cx.notify();
        })
    });
    o.cx.run_until_parked();
    assert!(planned(&mut o, &status).has_ended(OffsetDateTime::now_utc()));
    o.cx.simulate_keystrokes("enter");
    assert!(
        !o.cx.update(|_, cx| status.read(cx).busy),
        "nothing is sent"
    );
    assert!(warned(&mut o, "Not set: its end has passed."));
    assert_eq!(is_open(&mut o, &status), (true, true));
    let tree = a11y_tree::tree(o.cx);
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|n| n.label.as_deref())
        .collect();
    assert!(labels.iter().any(|l| l.starts_with("Its end passed ")));
    assert!(!labels.iter().any(|l| l.starts_with("Goes ")), "{labels:?}");
}

#[gpui::test]
fn a_status_that_ends_while_you_write_isnt_set_again_without_an_end(cx: &mut TestAppContext) {
    let ends = OffsetDateTime::now_utc() + Duration::hours(1);
    let (mut o, status) = card(cx, Some("Lunch"), Some(ends));
    click(&mut o, "status-line");
    o.cx.update(|_, cx| {
        status.update(cx, |s, _| {
            let saved = s.draft.as_mut().and_then(|draft| draft.saved.as_mut());
            let passed = OffsetDateTime::now_utc() - Duration::minutes(1);
            saved.expect("the one you had").clear_at = Some(passed);
        })
    });
    o.cx.simulate_input(" out");
    o.cx.simulate_keystrokes("enter");
    assert!(
        !o.cx.update(|_, cx| status.read(cx).busy),
        "nothing is sent"
    );
    assert!(warned(&mut o, "Not set: its end has passed."));
    // Said to have no end, it can be.
    click(&mut o, "status-end-0");
    assert!(!warned(&mut o, "Not set"));
    o.cx.simulate_keystrokes("enter");
    assert!(o.cx.update(|_, cx| status.read(cx).busy));
}

#[gpui::test]
fn enter_held_from_setting_it_doesnt_open_the_line_again(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("Back Monday"), None);
    click(&mut o, "status-line");
    o.cx.simulate_keystrokes("enter");
    assert_eq!(is_open(&mut o, &status), (true, false));
    o.goes_on("enter", 2);
    o.comes_up("enter");
    assert_eq!(is_open(&mut o, &status), (true, false));
    o.press("enter");
    assert_eq!(is_open(&mut o, &status), (true, true), "pressed again");
}

#[gpui::test]
fn a_press_outside_gives_the_composer_the_keys_and_keeps_your_words(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch for 30 min");
    let ends = planned(&mut o, &status).clear_at;
    let outside = gpui::point(px(900.0), px(300.0));
    o.cx.simulate_click(outside, Modifiers::none());
    o.cx.run_until_parked();
    assert!(!is_open(&mut o, &status).0);
    assert_eq!(at_keys(&mut o).as_deref(), Some("Message #general"));
    open_again(&mut o);
    assert_eq!(is_open(&mut o, &status), (true, true));
    assert_eq!(words(&mut o, &status), "Lunch for 30 min");
    assert_eq!(planned(&mut o, &status).clear_at, ends, "as it said");
}

#[gpui::test]
fn a_field_you_wrote_nothing_in_isnt_kept(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, Some("🎨 Back Monday"), None);
    click(&mut o, "status-line");
    o.shell(|s, window, cx| s.close_profile_card(window, cx));
    open_again(&mut o);
    assert_eq!(is_open(&mut o, &status), (true, false));
}

#[gpui::test]
fn what_fails_once_the_card_is_closed_is_said_under_the_composer(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    click(&mut o, "status-line");
    o.cx.simulate_input("Lunch");
    o.cx.simulate_keystrokes("enter");
    o.shell(|s, window, cx| {
        s.composer_notice = None;
        s.close_profile_card(window, cx)
    });
    let said = said_below(&mut o);
    assert!(said.starts_with("Couldn't set your status: "), "{said}");
    open_again(&mut o);
    assert_eq!(words(&mut o, &status), "Lunch", "to try again");
    assert_eq!(is_open(&mut o, &status), (true, true));
}

#[gpui::test]
fn do_not_disturb_that_didnt_take_is_said_with_the_card_closed_too(cx: &mut TestAppContext) {
    let (mut o, _) = card(cx, None, None);
    o.shell(|s, window, cx| {
        s.set_presence(Presence::DoNotDisturb, cx);
        s.composer_notice = None;
        s.close_profile_card(window, cx)
    });
    let said = said_below(&mut o);
    assert!(
        said.starts_with("Couldn't change how you're shown: "),
        "{said}"
    );
}

#[gpui::test]
fn your_status_follows_the_theme(cx: &mut TestAppContext) {
    let (mut o, status) = card(cx, None, None);
    let dark = Theme::load(true);
    o.shell(|s, _, cx| s.profile_card.set_theme(dark, cx));
    let shown = o.cx.update(|_, cx| status.read(cx).theme.colors.bg);
    assert_eq!(shown, dark.colors.bg);
    assert_ne!(shown, Theme::load(false).colors.bg);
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
    assert!(
        !warned(&mut o, "Couldn't clear"),
        "starting again puts it away"
    );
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
    let chosen = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let mut ways = tree.children_of(tree.labelled("Show me as")).into_iter();
        let chosen = ways.find(|way| way.toggled.as_deref() == Some("True"));
        chosen.and_then(|way| way.label.clone())
    };
    assert_eq!(chosen(&mut o).as_deref(), Some("Online"));
    o.tab_to("Idle");
    o.press("enter");
    assert_eq!(chosen(&mut o).as_deref(), Some("Idle"), "at once");
    let failed = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| status.read(cx).problem.is_some())
    });
    assert!(failed);
    assert!(warned(&mut o, "Couldn't change how you're shown: "));
    assert_eq!(chosen(&mut o).as_deref(), Some("Online"), "back again");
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

#[gpui::test]
fn how_youre_shown_cant_be_chosen_while_youre_offline(cx: &mut TestAppContext) {
    let (mut o, _) = card(cx, None, None);
    for online in [true, false] {
        o.shell(|s, _, cx| {
            s.connection = match online {
                true => yapp_client_core::ConnectionState::Online,
                false => yapp_client_core::ConnectionState::Offline {
                    retry_in_ms: 60_000,
                },
            };
            cx.notify();
        });
        let tree = a11y_tree::tree(o.cx);
        let ways = tree.children_of(tree.labelled("Show me as"));
        assert!(!ways.is_empty());
        for way in ways {
            assert_eq!(way.disabled, !online, "{:?}", way.label);
        }
    }
}
