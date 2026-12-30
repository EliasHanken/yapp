//! What you do shows on the click (#840), and goes back if the server says no. Nothing is
//! answered here until the test runs the jobs, so what shows before is there at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::TestAppContext;
use yapp_domain::{ChannelId, Role};

use crate::a11y_tree::tree;
use crate::channel_menu::MuteFor;
use crate::form::testing::Asked;
use crate::shell_fixture::{Opened, message, open_served, person, workspace};

/// #general with a message Mira and somebody reacted to, on a server that refuses every
/// change, and how often it was asked for one.
fn refused_everything(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId, Arc<AtomicU32>) {
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    let answer = move |request: Asked| {
        let changes = ["/reactions/", "/mute"].iter();
        if { changes }.any(|part| request.path.contains(part)) {
            count.fetch_add(1, Ordering::SeqCst);
        }
        let no = r#"{"error": {"code": "forbidden", "message": "no"}}"#;
        async move { (403, no.into()) }
    };
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let mut o = open_served(cx, vec![home], answer);
    let mut said = message(general, 1, &person("Mira"), "cake?");
    said.reactions = Some(
        serde_json::from_value(serde_json::json!([{"emoji": "👍", "count": 1, "me": false}]))
            .expect("a reaction"),
    );
    o.rt.block_on(o.cache.apply_messages(vec![said]))
        .expect("kept");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.refresh_list();
        cx.notify();
    });
    o.cx.run_until_parked();
    (o, general, asked)
}

fn reads(o: &mut Opened<'_>, reaction: &str) -> bool {
    tree(o.cx).has("Button", reaction)
}

#[gpui::test]
fn a_reaction_shows_on_the_click_and_goes_back_with_why(cx: &mut TestAppContext) {
    let (mut o, _, asked) = refused_everything(cx);
    let (theirs, both) = ("👍 by 1 person", "👍 by 2 people, including you");
    assert!(reads(&mut o, theirs));
    let chip = o.cx.debug_bounds("reaction-0").expect("drawn").center();
    o.cx.simulate_click(chip, gpui::Modifiers::none());
    o.cx.run_until_parked();
    assert!(reads(&mut o, both), "before anything was answered");
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    assert!(o.until(|s| s.composer_notice.is_some()), "it says why");
    o.cx.run_until_parked();
    assert!(reads(&mut o, theirs) && !reads(&mut o, both));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

/// As with the mouse: what's shown says whether a click adds yours or takes it back.
#[gpui::test]
fn a_second_click_takes_it_back_before_the_first_is_answered(cx: &mut TestAppContext) {
    let (mut o, _, _) = refused_everything(cx);
    let chip = o.cx.debug_bounds("reaction-0").expect("drawn").center();
    for shown in ["👍 by 2 people, including you", "👍 by 1 person"] {
        o.cx.simulate_click(chip, gpui::Modifiers::none());
        o.cx.run_until_parked();
        assert!(reads(&mut o, shown), "{shown}");
    }
    o.run_jobs();
    assert!(reads(&mut o, "👍 by 1 person"));
}

#[gpui::test]
fn a_mute_shows_on_the_click_and_its_toast_goes_if_its_refused(cx: &mut TestAppContext) {
    let (mut o, general, asked) = refused_everything(cx);
    let toast = |o: &mut Opened<'_>| {
        let showing = o.shell(|s, _, _| s.toasts.showing());
        showing.map(|(text, _)| text.to_string())
    };
    o.shell(|s, _, cx| s.mute_channel(general, MuteFor::Unmuted, cx));
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.is_muted(general)), "at once");
    assert_eq!(toast(&mut o).as_deref(), Some("Muted #general"));
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    assert!(o.until(|s| s.composer_notice.is_some()), "it says why");
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.is_muted(general)), "it went back");
    assert_eq!(toast(&mut o), None, "it isn't muted");
}
