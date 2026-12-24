use std::cell::RefCell;

use gpui::TestAppContext;
use yapp_client_core::IncomingCall;
use yapp_client_core::call::{CameraStop, ShareStarted, ShareTarget, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};

use super::*;
use crate::call_controls::shell_tests::{in_call, seated};
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// What a fake taskbar was asked for.
#[derive(Default)]
struct Asked {
    shows: Option<Shows>,
    ended: bool,
    window_hidden: bool,
}

struct FakeTaskbar(Rc<RefCell<Asked>>);

impl Taskbar for FakeTaskbar {
    fn show(&self, shows: Option<Shows>) {
        self.0.borrow_mut().shows = shows;
    }

    fn end(&self) {
        self.0.borrow_mut().ended = true;
    }

    fn hide_window(&self, _: &Window, _: &mut App) {
        self.0.borrow_mut().window_hidden = true;
    }

    fn show_window(&self, window: &mut Window, _: &mut App) {
        self.0.borrow_mut().window_hidden = false;
        window.activate_window();
    }
}

/// Have YAPP able to stay, for what's offered then.
pub(crate) fn pretend(cx: &mut App) {
    let (_, told) = mpsc::unbounded_channel();
    begin(Rc::new(FakeTaskbar(Rc::default())), told, cx);
}

struct ByTheClock<'a> {
    o: Opened<'a>,
    asked: Rc<RefCell<Asked>>,
    tell: mpsc::UnboundedSender<Told>,
}

/// `o`'s app stays by the clock, with its icon there.
fn staying(o: Opened<'_>) -> ByTheClock<'_> {
    let asked = Rc::<RefCell<Asked>>::default();
    let (tell, told) = mpsc::unbounded_channel();
    let (taskbar, shell) = (Rc::new(FakeTaskbar(asked.clone())), o.shell.clone());
    o.cx.update(|window, cx| {
        // As `main` does: without it no notification is shown.
        cx.set_app_identity("test", "Test");
        begin(taskbar, told, cx);
        lifecycle::manage(window, cx);
        // As off a Mac.
        lifecycle::quit_on_close(window, cx);
        follow(&shell, cx);
    });
    let mut clock = ByTheClock { o, asked, tell };
    clock.told(Told::There(true));
    clock
}

impl ByTheClock<'_> {
    fn told(&mut self, told: Told) {
        self.tell.send(told).expect("listened to");
        self.o.cx.run_until_parked();
    }

    /// Close the window; whether YAPP stays, with the window away.
    fn closes(&mut self) -> bool {
        self.asked.borrow_mut().window_hidden = false;
        let stays = self.o.cx.update(|window, cx| put_away(window, cx));
        self.o.cx.run_until_parked();
        assert_eq!(self.asked.borrow().window_hidden, stays);
        stays
    }

    fn shows(&self) -> Shows {
        self.asked.borrow().shows.clone().expect("an icon")
    }

    fn call(&self) -> InCall {
        self.shows().call.expect("in a call")
    }

    fn is_away(&self) -> bool {
        self.asked.borrow().window_hidden
    }

    /// Titles of the system's notifications so far.
    fn notified(&self) -> Vec<String> {
        let shown = self.o.cx.shown_system_notifications();
        shown.iter().map(|n| n.title.to_string()).collect()
    }
}

fn at_home(cx: &mut TestAppContext) -> ByTheClock<'_> {
    staying(open(
        cx,
        vec![workspace("Home", Role::Member, &["general"])],
        Vec::new(),
    ))
}

const QUIET_CALL: InCall = InCall {
    microphone: Microphone::Off,
    press: MicrophonePress::Unmute,
    screen: false,
    terminal: false,
};

#[test]
fn the_tip_and_the_menus_first_line_say_whats_on() {
    assert_eq!(Shows::default().tip(), "YAPP");
    let all = InCall {
        microphone: Microphone::Open,
        press: MicrophonePress::Mute,
        screen: true,
        terminal: true,
    };
    let says = "In a call · microphone on, sharing your screen, sharing your terminal";
    let shows = Shows {
        news: true,
        call: Some(all),
    };
    assert_eq!(
        shows.tip(),
        format!("YAPP\n{says}\nSomething new for you"),
        "all of it"
    );
    // What Windows has room for, with a 0 after it.
    assert!(shows.tip().encode_utf16().count() < 128);
    assert_eq!(shows.menu().first(), Some(&Item::Says(says.into())));
    assert_eq!(QUIET_CALL.says(), "In a call · microphone off");
}

fn labels(shows: &Shows) -> Vec<(&'static str, bool)> {
    let label = |item: Item| match item {
        Item::Does { label, works, .. } => Some((label, works)),
        Item::Says(_) | Item::Gap => None,
    };
    shows.menu().into_iter().filter_map(label).collect()
}

#[test]
fn the_menu_has_the_microphone_and_leaving_only_in_a_call() {
    let quiet = Shows::default();
    assert_eq!(labels(&quiet), [("&Open YAPP", true), ("&Quit YAPP", true)]);
    for (press, says, works) in [
        (MicrophonePress::Mute, "&Mute", true),
        (MicrophonePress::Unmute, "Un&mute", true),
        (MicrophonePress::UnmuteAndHear, "Un&mute", true),
        (MicrophonePress::HearMuted, "&Hear people again", true),
        (MicrophonePress::Nothing, "Un&mute", false),
    ] {
        let call = InCall {
            press,
            ..QUIET_CALL
        };
        let shows = Shows {
            news: false,
            call: Some(call),
        };
        let there = labels(&shows);
        assert_eq!(there[1], (says, works));
        assert_eq!(there[2], ("&Leave call", true));
    }
}

#[test]
fn the_first_time_it_says_what_goes_on() {
    let says = |screen, terminal| {
        still_here(Some(InCall {
            screen,
            terminal,
            ..QUIET_CALL
        }))
        .title
    };
    assert_eq!(still_here(None).title, "YAPP keeps running");
    assert_eq!(says(false, false), "YAPP keeps running");
    for (screen, terminal) in [(true, false), (false, true), (true, true)] {
        assert!(says(screen, terminal).contains("still sharing"));
    }
}

#[gpui::test]
fn closing_the_window_leaves_the_icon_and_open_brings_it_back(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    assert!(clock.closes());
    assert_eq!(clock.notified(), ["YAPP keeps running"]);
    clock.told(Told::Pressed(Press::Open));
    assert!(!clock.is_away());
    clock.o.run_jobs();
    assert!(clock.closes(), "again");
    assert_eq!(clock.notified().len(), 1, "said once");
    // A notification that's clicked: the system says so, not the window.
    TestAppContext::update(&*clock.o.cx, lifecycle::bring_back);
    clock.o.cx.run_until_parked();
    assert!(!clock.is_away());
    // A second start of the app.
    assert!(clock.closes());
    clock.o.cx.update(lifecycle::come_forward);
    clock.o.cx.run_until_parked();
    assert!(!clock.is_away());
}

#[gpui::test]
fn without_a_way_back_closing_the_window_quits(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    clock.told(Told::There(false));
    assert!(!clock.closes(), "no icon");
    clock.told(Told::There(true));
    assert!(clock.closes());
    clock.o.cx.update(|_, cx| chosen(false, cx));
    assert_eq!(clock.asked.borrow().shows, None, "turned off: no icon");
    assert!(!clock.closes(), "turned off");
    clock.o.cx.update(|_, cx| chosen(true, cx));
    assert!(clock.closes());
}

#[gpui::test]
fn without_a_taskbar_closing_the_window_quits(cx: &mut TestAppContext) {
    let o = open(cx, Vec::new(), Vec::new());
    let shell = o.shell.clone();
    o.cx.update(|window, cx| {
        start(cx);
        follow(&shell, cx);
        assert!(!offered(cx) && !put_away(window, cx));
        come_forward(window, cx);
    });
}

#[gpui::test]
fn the_icon_goes_when_the_app_ends(cx: &mut TestAppContext) {
    let clock = at_home(cx);
    assert!(!clock.asked.borrow().ended);
    // Not through the window, which goes too.
    TestAppContext::update(&*clock.o.cx, |cx| cx.shutdown());
    assert!(clock.asked.borrow().ended);
}

#[gpui::test]
fn mentions_messages_to_you_and_calls_are_news(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["general"]);
    home.channels[0].medium = ChannelMedium::Text;
    let general = home.channels[0].id;
    let mira = person("Mira");
    let plain = message(general, 1, &mira, "hello all");
    let mut clock = staying(open(cx, vec![home], vec![plain]));
    assert!(!clock.shows().news, "a message to all isn't");
    let ringing = |rings: Vec<IncomingCall>, clock: &mut ByTheClock<'_>| {
        clock.o.shell(move |s, _, cx| {
            s.client.pretend_rings(rings);
            cx.notify();
        });
        clock.shows().news
    };
    let ring = IncomingCall {
        channel: ChannelId::new(),
        from: UserId::new(),
        since: time::OffsetDateTime::now_utc(),
    };
    assert!(ringing(vec![ring], &mut clock));
    assert!(!ringing(Vec::new(), &mut clock));
    clock.o.shell(|s, _, cx| {
        s.workspaces[0].channels[0].mentions = 1;
        cx.notify();
    });
    assert!(clock.shows().news);
}

#[gpui::test]
fn your_call_and_share_go_on_and_your_camera_turns_off(cx: &mut TestAppContext) {
    let mut clock = staying(in_call(cx, YourCamera::On));
    let client = clock.o.shell.read_with(clock.o.cx, |s, _| s.client.clone());
    client.pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
    assert!(clock.closes());
    clock.o.shell(|_, _, cx| cx.notify());
    let goes_on = InCall {
        microphone: Microphone::Open,
        press: MicrophonePress::Mute,
        screen: true,
        terminal: false,
    };
    assert_eq!(clock.call(), goes_on);
    assert!(client.screen_share().target().is_some());
    assert!(clock.notified()[0].contains("still sharing"));

    // The camera is closed now, and stays so.
    let lounge = client.voice_here().expect("in the call");
    let off = YourCamera::Stopped(CameraStop::You);
    client.pretend_in_call(lounge, client.voice_in(lounge), off.clone());
    clock.o.shell(|s, _, _| s.your_camera_changed());
    clock.told(Told::Pressed(Press::Open));
    clock.o.run_jobs();
    assert_eq!(client.camera(), off);
    let note = clock.o.shell(|s, _, _| s.ended_unseen.note());
    let said = "Your camera turned off when you closed the window.";
    assert_eq!(note.as_deref(), Some(said));
}

#[gpui::test]
fn a_press_meant_to_mute_never_opens_the_microphone(cx: &mut TestAppContext) {
    let mut clock = staying(in_call(cx, YourCamera::Off));
    let mute = Press::Microphone(clock.call().press);
    assert_eq!(mute, Press::Microphone(MicrophonePress::Mute));
    // Muted elsewhere while the menu was open.
    clock.o.rt.block_on({
        let client = clock.o.shell.read_with(clock.o.cx, |s, _| s.client.clone());
        async move {
            let _ = client.set_self_mute(true).await;
        }
    });
    seated(&mut clock.o, true, false);
    assert_eq!(clock.call().press, MicrophonePress::Unmute);
    assert!(!clock.shows().microphone_is_open());
    clock.told(Told::Pressed(mute));
    clock.o.run_jobs();
    let choice = clock.o.shell(|s, _, _| s.client.voice_choice());
    assert!(choice.self_mute, "still muted");
}

#[gpui::test]
fn settings_offer_it_only_where_yapp_can_stay(cx: &mut TestAppContext) {
    use crate::settings::SettingsTab::Notifications;
    use crate::settings::find::{STAYS, offered};
    let mut o = open(cx, Vec::new(), Vec::new());
    let client = o.shell(|s, _, _| s.client.clone());
    let is_offered = |o: &mut Opened<'_>| {
        o.cx.update(|_, cx| offered(&client, Notifications, STAYS, cx))
    };
    assert!(!is_offered(&mut o));
    let mut clock = staying(o);
    assert!(is_offered(&mut clock.o));
}
