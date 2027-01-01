//! Your reactions while there's no connection (#1249).

use std::time::{Duration, Instant};

use gpui::TestAppContext;
use yapp_client_core::ClientEvent;
use yapp_domain::{ReactionEmoji, Role};

use crate::a11y_tree;
use crate::message_list::PENDING_GRACE_MS;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// How the first reaction on the first message is read out, if there's one.
fn read_out(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.into_iter().filter_map(|n| n.label);
    labels.into_iter().find(|label| label.starts_with("👍 by"))
}

/// The same one once `done` says so: how long a change has waited goes by the computer's clock.
fn once(o: &mut Opened<'_>, done: impl Fn(&Option<String>) -> bool) -> Option<String> {
    let began = Instant::now();
    loop {
        // The client keeps it, and says so.
        let mut looks = 0;
        o.until(|_| {
            looks += 1;
            looks > 3
        });
        let grace = Duration::from_millis(PENDING_GRACE_MS as u64 + 20);
        o.cx.executor().advance_clock(grace);
        o.cx.run_until_parked();
        let now = read_out(o);
        if done(&now) || began.elapsed() > Duration::from_secs(20) {
            return now;
        }
    }
}

#[gpui::test]
fn one_that_waits_has_a_clock_and_still_has_it_after_a_restart(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let general = home.channels[0].id;
    let said = message(general, 1, &person("Mira"), "cake?");
    let (cake, yes) = (said.id, ReactionEmoji::parse("👍").unwrap());
    let mut o = open(cx, vec![home], vec![said]);
    assert_eq!(read_out(&mut o), None);

    o.shell(|s, _, cx| s.react(general, cake, yes.clone(), true, cx));
    let yours = "👍 by 1 person, including you";
    assert_eq!(read_out(&mut o).as_deref(), Some(yours), "on the click");
    assert!(o.cx.debug_bounds("reaction-waits-0").is_none());
    let waits = |r: &Option<String>| {
        r.as_ref()
            .is_some_and(|r| r.ends_with("waiting to be sent"))
    };
    let now = once(&mut o, waits);
    assert_eq!(now, Some(format!("{yours}, waiting to be sent")));
    assert!(o.cx.debug_bounds("reaction-waits-0").is_some());

    o.restart();
    assert!(o.until(|s| s.list.as_mut().is_some_and(|l| l.row(0).is_some())));
    assert!(waits(&once(&mut o, waits)), "it's on the disk");

    // Taken back, it's gone, as if there had never been one.
    o.shell(|s, _, cx| s.react(general, cake, yes.clone(), false, cx));
    assert_eq!(once(&mut o, Option::is_none), None);
}

#[gpui::test]
fn one_refused_after_it_waited_says_which_and_why(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let channel_id = home.channels[0].id;
    let mut o = open(cx, vec![home], Vec::new());
    let emoji = ReactionEmoji::parse("👍").unwrap();
    for (on, says) in [(true, "added"), (false, "taken back")] {
        let why = "you're timed out here".to_owned();
        let emoji = emoji.clone();
        let refused = ClientEvent::ReactionRefused {
            channel_id,
            emoji,
            on,
            why,
        };
        o.shell(|s, _, cx| s.on_event(Some(refused), cx));
        let notice = o.shell(|s, _, _| {
            let notice = s.composer_notice.as_ref();
            notice.and_then(|n| n.line(Instant::now()))
        });
        let expected = format!("Your 👍 wasn't {says}: you're timed out here");
        assert_eq!(notice, Some(expected));
    }
}
