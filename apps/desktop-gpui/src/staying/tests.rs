use std::cell::RefCell;

use gpui::TestAppContext;
use yapp_client_core::IncomingCall;
use yapp_client_core::call::{CameraStop, ShareStarted, ShareTarget, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::MessageDto;

use super::*;
use crate::call_controls::shell_tests::{in_call, seated};
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// What a fake taskbar was asked for.
#[derive(Default)]
struct Asked {
    shows: Option<Shows>,
    ended: bool,
    window_hidden: bool,
    /// The window came back in front, not only back.
    in_front: bool,
    /// The taskbar lost the icon, or doesn't answer.
    lost: bool,
    hangs: bool,
    /// Who waits for an answer that doesn't come.
    waiting: Vec<oneshot::Sender<bool>>,
}

struct FakeTaskbar(Rc<RefCell<Asked>>);

impl Taskbar for FakeTaskbar {
    fn show(&self, shows: Option<Shows>) {
        self.0.borrow_mut().shows = shows;
    }

    fn is_there(&self) -> oneshot::Receiver<bool> {
        let (answer, answered) = oneshot::channel();
        let mut asked = self.0.borrow_mut();
        match asked.hangs {
            true => asked.waiting.push(answer),
            false => answer.send(!asked.lost).expect("waited for"),
        }
        answered
    }

    fn end(&self) -> oneshot::Receiver<bool> {
        self.0.borrow_mut().ended = true;
        self.is_there()
    }

    fn hide_window(&self, _: &Window, _: &mut App) {
        self.0.borrow_mut().window_hidden = true;
    }

    fn show_window(&self, window: &mut Window, in_front: bool, _: &mut App) {
        let mut asked = self.0.borrow_mut();
        (asked.window_hidden, asked.in_front) = (false, in_front);
        if in_front {
            window.activate_window();
        }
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
        assert!(!self.is_away());
        let may_stay = self.o.cx.update(|window, cx| put_away(window, cx));
        self.o.cx.run_until_parked();
        assert!(may_stay || !self.is_away());
        self.is_away()
    }

    fn after(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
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

fn quiet_call() -> InCall {
    InCall {
        channel: ChannelId::new(),
        microphone: Microphone::Off,
        press: MicrophonePress::Unmute,
        screen: false,
        terminal: false,
        sound: false,
    }
}

#[test]
fn the_tip_and_the_menus_first_line_say_whats_on() {
    assert_eq!(Shows::default().tip(), "YAPP");
    let all = InCall {
        channel: ChannelId::new(),
        microphone: Microphone::Open,
        press: MicrophonePress::Mute,
        screen: true,
        terminal: true,
        sound: true,
    };
    let says = "In a call · microphone on, sharing your screen, sharing your terminal, sharing \
                a sound";
    let shows = Shows {
        signed_out: false,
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
    assert_eq!(quiet_call().says(), "In a call · microphone off");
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
            ..quiet_call()
        };
        let shows = Shows {
            signed_out: false,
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
            ..quiet_call()
        }))
        .title
    };
    assert_eq!(still_here(None).title, "YAPP keeps running");
    assert_eq!(says(false, false), "YAPP keeps running");
    for (screen, terminal) in [(true, false), (false, true), (true, true)] {
        assert!(says(screen, terminal).contains("still sharing"));
    }
    let only_sound = InCall {
        sound: true,
        ..quiet_call()
    };
    let said = still_here(Some(only_sound)).title;
    assert_eq!(said, "YAPP keeps running", "it ends with the window");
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
    clock.told(Told::Pressed(Press::Open));
    clock.o.cx.update(|_, cx| chosen(false, cx));
    assert_eq!(clock.asked.borrow().shows, None, "turned off: no icon");
    assert!(!clock.closes(), "turned off");
    clock.o.cx.update(|_, cx| chosen(true, cx));
    assert!(clock.closes());
}

#[gpui::test]
fn an_icon_that_turns_out_to_be_gone_doesnt_let_the_window_go(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    clock.asked.borrow_mut().lost = true;
    assert!(!clock.closes(), "closing quits");
    clock.asked.borrow_mut().hangs = true;
    assert!(!clock.closes());
    clock.after(PATIENCE);
    assert!(!clock.is_away(), "nor one that doesn't say");
    assert!(clock.notified().is_empty());
}

#[gpui::test]
fn the_window_comes_back_by_itself_once_the_icon_is_gone_for_good(cx: &mut TestAppContext) {
    for hangs in [false, true] {
        let mut clock = at_home(cx);
        assert!(clock.closes());
        // The taskbar starts again.
        clock.asked.borrow_mut().lost = true;
        clock.after(LOOK_EVERY);
        clock.after(LOOK_EVERY);
        clock.asked.borrow_mut().lost = false;
        for _ in 0..2 * MISSING {
            clock.after(LOOK_EVERY);
        }
        assert!(clock.is_away());
        // It doesn't.
        clock.asked.borrow_mut().lost = true;
        clock.asked.borrow_mut().hangs = hangs;
        for _ in 0..MISSING {
            assert!(clock.is_away());
            clock.after(LOOK_EVERY);
            clock.after(PATIENCE);
        }
        assert!(!clock.is_away(), "hangs: {hangs}");
        assert!(
            !clock.asked.borrow().in_front,
            "the keys stay where they are"
        );
    }
}

#[gpui::test]
fn the_window_comes_back_at_once_when_nobody_looks_after_the_icon(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    assert!(clock.closes());
    clock.tell = mpsc::unbounded_channel().0;
    clock.o.cx.run_until_parked();
    assert!(!clock.is_away() && !clock.asked.borrow().in_front);
    assert!(!clock.closes(), "closing quits");
}

#[gpui::test]
fn signed_out_while_the_window_is_away_the_icon_says_so(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    assert!(clock.closes());
    clock.o.cx.update(|_, cx| signed_out(cx));
    let shows = clock.shows();
    assert_eq!(shows.tip(), "YAPP\nSigned out");
    assert_eq!(shows.menu().first(), Some(&Item::Says("Signed out".into())));
    assert_eq!(labels(&shows), [("&Open YAPP", true), ("&Quit YAPP", true)]);
    assert_eq!(clock.notified().len(), 1, "no news of it");
    clock.told(Told::Pressed(Press::Open));
    assert!(!clock.closes(), "closing quits");
}

/// Windows starts YAPP, before anyone's chat is there.
#[gpui::test]
fn started_by_windows_the_window_stays_away_only_with_an_icon_to_open_it(cx: &mut TestAppContext) {
    let begins = |clock: &mut ByTheClock<'_>| {
        clock.asked.borrow_mut().window_hidden = true;
        assert!(clock.o.cx.update(|_, cx| begin_away(cx)));
    };
    let mut clock = at_home(cx);
    begins(&mut clock);
    for _ in 0..2 * MISSING {
        clock.after(LOOK_EVERY);
    }
    assert!(clock.is_away());
    assert!(clock.notified().is_empty(), "nobody closed anything");
    clock.told(Told::Pressed(Press::Open));
    assert!(!clock.is_away());

    begins(&mut clock);
    clock.o.cx.update(|_, cx| chosen(false, cx));
    clock.o.cx.run_until_parked();
    assert!(!clock.is_away(), "it was chosen that YAPP doesn't stay");
    assert!(clock.asked.borrow().in_front, "as any app that starts");

    clock.o.cx.update(|_, cx| chosen(true, cx));
    clock.asked.borrow_mut().lost = true;
    begins(&mut clock);
    for _ in 0..MISSING {
        assert!(clock.is_away());
        clock.after(LOOK_EVERY);
    }
    assert!(!clock.is_away(), "no icon came");
}

/// You opened the menu in one call, and are in another by the time you choose.
#[gpui::test]
fn the_menu_is_about_the_call_it_was_opened_in(cx: &mut TestAppContext) {
    let mut clock = staying(in_call(cx, YourCamera::Off));
    let another = ChannelId::new();
    let press = clock.call().press;
    clock.told(Told::Pressed(Press::Microphone(another, press)));
    clock.told(Told::Pressed(Press::LeaveCall(another)));
    clock.o.run_jobs();
    let client = clock.o.shell.read_with(clock.o.cx, |s, _| s.client.clone());
    assert!(!client.voice_choice().self_mute, "nothing was pressed here");
    assert!(client.voice_here().is_some());
    let here = clock.call().channel;
    clock.told(Told::Pressed(Press::Microphone(here, press)));
    assert!(clock.o.until(|s| s.client.voice_choice().self_mute));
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

/// By the same rule as the red numbers.
#[gpui::test]
fn only_what_was_to_reach_you_in_a_conversation_is_news(cx: &mut TestAppContext) {
    let mut clock = at_home(cx);
    let mira = person("Mira");
    let (cache, channel) = (clock.o.cache.clone(), ChannelId::new());
    let me = clock.o.shell(|s, _, _| s.client.user());
    let home = workspace("Home", Role::Member, &["general"]);
    let direct = serde_json::from_value(serde_json::json!({
        "id": channel, "members": [me, mira], "latest_seq": 0,
    }));
    let direct = direct.expect("a conversation");
    (clock.o.rt)
        .block_on(cache.upsert_directory(vec![home], vec![direct]))
        .expect("kept");
    let quiet = MessageDto {
        silent: true,
        ..message(channel, 1, &mira, "no hurry")
    };
    let news = |clock: &mut ByTheClock<'_>, said: Vec<MessageDto>| {
        let kept = clock.o.rt.block_on(cache.apply_messages(said));
        kept.expect("kept");
        clock.o.shell(|s, _, cx| {
            s.reload_workspaces();
            cx.notify();
        });
        let unread = clock.o.shell(|s, _, _| s.directs[0].unread);
        (unread, clock.shows().news)
    };
    assert_eq!(news(&mut clock, vec![quiet]), (1, false));
    let loud = message(channel, 2, &mira, "hurry");
    assert_eq!(news(&mut clock, vec![loud]), (2, true));
    clock.o.shell(|s, _, _| s.client.pretend_blocked(mira.id));
    assert_eq!(news(&mut clock, Vec::new()), (2, false));
}

#[gpui::test]
fn your_call_and_share_go_on_and_your_camera_turns_off(cx: &mut TestAppContext) {
    let mut clock = staying(in_call(cx, YourCamera::On));
    let client = clock.o.shell.read_with(clock.o.cx, |s, _| s.client.clone());
    client.pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
    assert!(clock.closes());
    clock.o.shell(|_, _, cx| cx.notify());
    let goes_on = InCall {
        channel: client.voice_here().expect("in the call"),
        microphone: Microphone::Open,
        press: MicrophonePress::Mute,
        screen: true,
        terminal: false,
        sound: false,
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
    let call = clock.call();
    assert_eq!(call.press, MicrophonePress::Mute);
    let mute = Press::Microphone(call.channel, call.press);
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

/// The key is kept when you go back to an open microphone, and there may be none yet.
#[gpui::test]
fn push_to_talk_is_said_only_while_you_chose_it(cx: &mut TestAppContext) {
    use yapp_client_core::VoiceInput;
    let mut clock = staying(in_call(cx, YourCamera::Off));
    let client = clock.o.shell.read_with(clock.o.cx, |s, _| s.client.clone());
    for (input, key, says) in [
        (VoiceInput::PushToTalk, None, Microphone::PushToTalk),
        (VoiceInput::PushToTalk, Some("v"), Microphone::PushToTalk),
        (VoiceInput::Open, Some("v"), Microphone::Open),
    ] {
        clock.o.rt.block_on(async {
            client.set_voice_input(input).await.expect("kept");
            client.set_push_to_talk_key(key).await.expect("kept");
        });
        clock.o.shell(|_, _, cx| cx.notify());
        assert_eq!(clock.call().microphone, says, "{input:?} with {key:?}");
        let open = says == Microphone::Open;
        assert_eq!(clock.shows().microphone_is_open(), open);
    }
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
