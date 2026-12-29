//! The notice in the shell, over an updater that says what it's told: nothing is checked,
//! downloaded or restarted.

use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::YourCamera;
use yapp_client_core::updater::{Failure, UpdateStatus};
use yapp_domain::{ChannelId, ChannelMedium, Role};
use yapp_protocol::http::VoiceStateDto;

use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::settings::find::marked;
use crate::shell_fixture::{Opened, open, workspace};
use crate::updates::testing::{self, manual, ready, version};
use crate::updates::{DOWNLOAD_PAGE, updates};

pub(crate) const RESTART: &str = "Restart to update";
pub(crate) const WHY: &str = "YAPP doesn't know where it's installed. Quit and open it again.";
pub(crate) const PUT_AWAY: &str = "Put away";
const GEAR_WITH_DOT: &str = "Settings, an update is waiting";

/// The shell in #general, with a voice room beside it, and an updater.
pub(crate) fn home(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId) {
    cx.update(testing::start);
    let mut home = workspace("Home", Role::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let lounge = home.channels[1].id;
    (open(cx, vec![home], Vec::new()), lounge)
}

impl Opened<'_> {
    pub(crate) fn updater_says(&mut self, status: UpdateStatus) {
        self.cx.update(|_, cx| testing::say(status, cx));
        self.cx.run_until_parked();
    }

    pub(crate) fn has(&mut self, role: &str, label: &str) -> bool {
        a11y_tree::tree(self.cx).has(role, label)
    }

    fn drawn(&mut self, what: &'static str) -> Option<Bounds<Pixels>> {
        self.cx.debug_bounds(what)
    }

    pub(crate) fn shows_notice(&mut self) -> bool {
        self.drawn("update-notice").is_some()
    }

    pub(crate) fn join(&mut self, room: ChannelId) {
        self.shell(|s, _, cx| {
            let me = VoiceStateDto {
                user_id: s.client.user_id(),
                channel_id: room,
                self_mute: false,
                self_deaf: false,
                sharing: None,
                camera: false,
                muted_by_staff: false,
                terminal: None,
                aside: None,
                second_share: None,
            };
            s.client.pretend_in_call(room, vec![me], YourCamera::Off);
            s.on_event(Some(ClientEvent::CallChanged), cx);
        });
    }

    pub(crate) fn leave(&mut self) {
        self.shell(|s, _, cx| {
            s.client.pretend_left_call();
            s.on_event(Some(ClientEvent::CallChanged), cx);
        });
    }

    /// Press Restart, which a test's app can't do: it isn't installed anywhere. So this is
    /// as far as a restart gets.
    fn restart_in_vain(&mut self) {
        self.tab_to(RESTART);
        self.press("enter");
        let failed = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| updates(cx).is_some_and(|u| u.read(cx).restart_error().is_some()))
        };
        assert!(run_jobs_until(&self.rt, self.cx, failed));
        assert!(self.has("Alert", WHY));
    }

    /// What has the keys.
    pub(crate) fn focused(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref())?;
        on.label.clone()
    }
}

#[gpui::test]
fn only_a_version_that_waits_for_you_is_told_of(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    for quiet in [
        UpdateStatus::NotChecked,
        UpdateStatus::Checking,
        UpdateStatus::UpToDate,
        UpdateStatus::Downloading(version("1.4.0")),
        UpdateStatus::Failed(Failure::Unreachable),
        UpdateStatus::CantRun("no TLS roots".into()),
    ] {
        o.updater_says(quiet.clone());
        assert!(!o.shows_notice(), "{quiet:?}");
    }
    o.updater_says(ready("1.4.0"));
    assert!(o.has("Status", "Version 1.4.0 is ready"));
    assert!(o.has("Button", RESTART));
    o.updater_says(manual("1.5.0"));
    assert!(o.has("Status", "Version 1.5.0 is out"));
    assert!(o.has("Button", "Download") && !o.has("Button", RESTART));
}

#[gpui::test]
fn enter_restarts_and_says_why_when_it_cant(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.updater_says(ready("1.4.0"));
    o.restart_in_vain();
}

/// Why it couldn't belongs to that press: it doesn't stand under what the row says next.
#[gpui::test]
fn why_it_couldnt_goes_when_a_call_starts_or_ends(cx: &mut TestAppContext) {
    let (mut o, lounge) = home(cx);
    o.updater_says(ready("1.4.0"));
    o.restart_in_vain();
    o.join(lounge);
    assert!(o.has("Button", "Restart when the call ends"));
    assert!(!o.has("Alert", WHY));
    o.leave();
    assert!(o.has("Button", RESTART) && !o.has("Alert", WHY));
    o.restart_in_vain();
    o.updater_says(ready("1.5.0"));
    assert!(!o.has("Alert", WHY), "nor under another version");
}

#[gpui::test]
fn download_opens_the_page_in_a_call_too(cx: &mut TestAppContext) {
    let (mut o, lounge) = home(cx);
    o.updater_says(manual("1.4.0"));
    o.join(lounge);
    o.tab_to("Download");
    o.press("enter");
    assert_eq!(o.cx.opened_url().as_deref(), Some(DOWNLOAD_PAGE));
}

#[gpui::test]
fn in_a_call_it_offers_a_restart_for_later(cx: &mut TestAppContext) {
    let (mut o, lounge) = home(cx);
    o.updater_says(ready("1.4.0"));
    o.join(lounge);
    assert!(o.has("Status", "Version 1.4.0 is ready"));
    assert!(!o.has("Button", RESTART), "nothing cuts the call");
    assert!(o.has("Button", "Restart when the call ends"));
    o.leave();
    assert!(o.has("Button", RESTART));
}

#[gpui::test]
fn put_away_by_keyboard_it_stays_away_and_the_keys_keep_their_place(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.updater_says(ready("1.4.0"));
    o.tab_to(PUT_AWAY);
    o.cx.simulate_keystrokes("tab");
    let next = o.focused().expect("a control after it");
    o.cx.simulate_keystrokes("shift-tab");
    o.press("enter");
    assert!(!o.shows_notice());
    assert!(o.has("Button", GEAR_WITH_DOT));
    o.press("enter");
    assert!(
        !o.shell(|s, _, _| s.has_modal()),
        "Enter again does nothing"
    );
    o.cx.simulate_keystrokes("tab");
    assert_eq!(o.focused().as_ref(), Some(&next));
    o.updater_says(ready("1.4.0"));
    assert!(!o.shows_notice(), "said again, it's still put away");
    assert!(!o.has("Group", "New version"));
}

#[gpui::test]
fn it_fits_with_a_call_in_the_smallest_window(cx: &mut TestAppContext) {
    let (mut o, lounge) = home(cx);
    o.updater_says(ready("1.4.0"));
    o.join(lounge);
    let window = size(px(crate::NARROWEST_WINDOW), px(400.0));
    o.cx.simulate_resize(window);
    // In the sidebar, over the page.
    o.lay_sidebar_over();
    o.cx.run_until_parked();
    // The call's buttons are in your bar.
    let [notice, call, you] = ["update-notice", "live-call", "user-bar"].map(|what| {
        let at = o.drawn(what);
        at.unwrap_or_else(|| panic!("no {what}"))
    });
    assert!(notice.bottom() <= call.top() && call.bottom() <= you.top());
    assert!(you.bottom() <= window.height);
    let list = o.drawn("channels").expect("the channels");
    assert!(list.bottom() <= notice.top());
    // Two rows of it, and it scrolls.
    assert!(list.size.height >= px(56.0), "{list:?}");
}

#[gpui::test]
fn the_actions_list_checks_and_restarts(cx: &mut TestAppContext) {
    let (mut o, lounge) = home(cx);
    let restart = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.here(&[], cx).restart);
    assert!(!restart(&mut o));
    o.updater_says(manual("1.4.0"));
    assert!(!restart(&mut o), "that one is downloaded");
    o.updater_says(ready("1.4.0"));
    assert!(restart(&mut o));
    o.join(lounge);
    assert!(!restart(&mut o), "not in a call");
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("check for updates");
    o.cx.simulate_keystrokes("enter");
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.settings_panel().is_some()));
    let (asked, found) = o.cx.update(|_, cx| {
        let asked = updates(cx).expect("started").read(cx).asked;
        (asked, marked("Updates", cx))
    });
    assert_eq!(
        (asked, found),
        (1, true),
        "asked, and shown where it's said"
    );
}
