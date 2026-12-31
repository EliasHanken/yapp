//! Hosting voice inside the shell, on an offline client told what a connection would have
//! said: dragging someone in the voice list, their menu, and being moved yourself.

mod open_menu;
mod volume;

use std::rc::Rc;

use gpui::{Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, px};
use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
use yapp_client_core::call::YourCamera;
use yapp_client_core::{ClientHandle, HeldBack};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelUse, Level, Role, Seq, Standing, UserId,
    WorkspaceId,
};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::voice_host::HeldBackBy;

use super::CantTake;
use super::dragging::Landing;
use crate::a11y_tree;
use crate::form::testing::{offline_client_with, run_jobs, run_jobs_until};
use crate::shell::Shell;
use crate::shell_fixture::not_for_you;
use crate::sounds::{Sound, Sounds};

struct Rooms<'a> {
    shell: Entity<Shell>,
    client: ClientHandle,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    kim: UserId,
    workspace: WorkspaceId,
    lounge: ChannelId,
    studio: ChannelId,
    /// Private, and Kim isn't one of its people.
    office: ChannelId,
    _dir: tempfile::TempDir,
}

fn seat(user_id: UserId, channel_id: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id,
        channel_id,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

/// Three voice rooms with Kim, a member, in the lounge, seen by someone who is `me` there.
fn open(cx: &mut TestAppContext, me: Role) -> Rooms<'_> {
    cx.update(crate::keys::bind_keys);
    let me = Standing::before_roles(me);
    let kim = UserId::new();
    let person = UserDto {
        id: kim,
        username: "kim".into(),
        display_name: "Kim".into(),
        avatar: None,
        bot: false,
    };
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache.store_user(person).await.expect("kept");
    });
    let workspace = WorkspaceId::new();
    let room = |name: &str, kind| ChannelSummary {
        id: ChannelId::new(),
        workspace_id: workspace,
        name: name.into(),
        kind,
        medium: ChannelMedium::Voice,
        latest_seq: Seq::ZERO,
        contiguous_seq: Seq::ZERO,
        unread: 0,
        mentions: 0,
        topic: String::new(),
        muted: false,
        muted_until: None,
    };
    let channels = vec![
        room("Lounge", ChannelKind::Public),
        room("Studio", ChannelKind::Public),
        room("Office", ChannelKind::Private),
    ];
    let [lounge, studio, office] = [channels[0].id, channels[1].id, channels[2].id];
    client.pretend_hosting(workspace, me, false);
    client.pretend_my_seat(seat(kim, lounge));
    let (handle, for_shell) = (crate::job::Jobs::on(rt.handle()), client.clone());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, for_shell, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.workspaces = vec![WorkspaceView {
                id: workspace,
                name: "Games".into(),
                standing: me,
                channels,
            }];
            s.member_roles
                .arrived_for_tests(workspace, &[(kim, Level::Member)]);
            s.room_members
                .arrived_for_tests(office, &[s.client.user_id()]);
            cx.notify();
        })
    });
    cx.run_until_parked();
    Rooms {
        shell,
        client,
        cx,
        rt,
        kim,
        workspace,
        lounge,
        studio,
        office,
        _dir: dir,
    }
}

impl Rooms<'_> {
    /// The middle of what's drawn as `selector`.
    fn at(&mut self, selector: String) -> Point<Pixels> {
        // Kept for the test's life: the map of what's drawn takes a static name.
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        self.cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} isn't drawn"))
            .center()
    }

    fn kim_at(&mut self) -> Point<Pixels> {
        self.at(format!("in-voice-{}", self.kim))
    }

    fn room_at(&mut self, room: ChannelId) -> Point<Pixels> {
        self.at(format!("voice-room-{room}"))
    }

    fn press(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    }

    fn move_to(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn let_go(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    /// Pick Kim up and carry them to `to`.
    fn carry_kim(&mut self, to: Point<Pixels>) {
        let from = self.kim_at();
        self.press(from);
        self.move_to(from + gpui::point(px(4.0), px(0.0)));
        self.move_to(to);
    }

    fn landing(&mut self, room: ChannelId) -> Option<Landing> {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).landings().get(&room).copied())
    }

    fn toast(&mut self) -> Option<String> {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).toasts.showing().map(|(t, _)| t.to_string()))
    }

    /// Whether moving Kim was tried: offline it always fails, and says so.
    fn tried_to_move(&mut self) -> bool {
        let shell = self.shell.clone();
        run_jobs_until(&self.rt, self.cx, |cx| {
            let said = cx.update(|_, cx| shell.read(cx).toasts.showing().map(|(t, _)| t));
            said.is_some_and(|said| said.starts_with("Kim wasn't moved"))
        })
    }

    /// That moving Kim isn't tried. Offline a try fails, and says so, within a few of the
    /// rounds this waits.
    fn didnt_try_to_move(&mut self) -> bool {
        run_jobs(&self.rt, self.cx);
        self.toast()
            .is_none_or(|said| !said.starts_with("Kim wasn't moved"))
    }

    fn labels(&mut self, role: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let nodes = tree.with_role(role);
        nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    /// The items of the open menu called `menu`.
    fn items_in(&mut self, menu: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let items = tree.children_of(tree.labelled(menu)).into_iter();
        items.filter_map(|item| item.label.clone()).collect()
    }

    /// In the open menu, go to the row that starts with `label` and press Enter.
    fn choose(&mut self, label: &str) {
        let tree = a11y_tree::tree(self.cx);
        let mut rows = (tree.nodes.iter()).filter(|n| ["MenuItem", "Slider"].contains(&&*n.role));
        let ix = rows.position(|n| n.label.as_deref().is_some_and(|l| l.starts_with(label)));
        self.cx.simulate_keystrokes("home");
        for _ in 0..ix.expect("there") {
            self.cx.simulate_keystrokes("down");
        }
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn rooms_that_can_take_someone_say_so_while_they_are_dragged(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let studio = r.room_at(r.studio);
    assert_eq!(r.landing(r.studio), None, "nobody is dragged");
    r.carry_kim(studio);
    assert_eq!(r.landing(r.studio), Some(Landing::Takes));
    let here = Some(Landing::Cant(CantTake::AlreadyHere));
    assert_eq!(r.landing(r.lounge), here);
    let not_theirs = Some(Landing::Cant(CantTake::NotAMember));
    assert_eq!(r.landing(r.office), not_theirs);
    r.let_go(studio);
    assert_eq!(r.landing(r.studio), None, "over with the drag");
    assert!(r.tried_to_move());
}

#[gpui::test]
fn a_click_that_slips_a_little_moves_nobody(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let from = r.kim_at();
    let slipped = from + gpui::point(px(6.0), px(3.0));
    r.press(from);
    r.move_to(from + gpui::point(px(3.0), px(0.0)));
    r.move_to(slipped);
    assert_eq!(r.landing(r.studio), None);
    r.let_go(slipped);
    assert!(r.didnt_try_to_move());
    assert_eq!(r.toast(), None);
}

/// They're let go before any room said it takes them: that may be a press that went wrong,
/// and it can't be undone.
#[gpui::test]
fn a_quick_flick_moves_nobody(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let (from, studio) = (r.kim_at(), r.room_at(r.studio));
    r.press(from);
    r.move_to(studio);
    assert_eq!(r.landing(r.studio), None, "no room says so yet");
    r.let_go(studio);
    assert!(r.didnt_try_to_move());
    assert_eq!(r.toast(), None);
}

/// It's far from where they were pressed, though not from where the app first heard of it.
#[gpui::test]
fn its_far_from_the_press_that_counts(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let from = r.kim_at();
    r.press(from);
    for right in [6.0, 12.0] {
        r.move_to(from + gpui::point(px(right), px(0.0)));
    }
    assert_eq!(r.landing(r.studio), Some(Landing::Takes));
}

#[gpui::test]
fn escape_or_letting_go_elsewhere_puts_them_back(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let studio = r.room_at(r.studio);
    r.carry_kim(studio);
    r.cx.simulate_keystrokes("escape");
    r.cx.run_until_parked();
    assert_eq!(r.landing(r.studio), None);
    r.let_go(studio);
    assert!(r.didnt_try_to_move(), "after Escape");

    let nowhere = gpui::point(px(700.0), px(300.0));
    r.carry_kim(nowhere);
    r.let_go(nowhere);
    assert_eq!(r.landing(r.studio), None);
    assert!(r.didnt_try_to_move(), "let go beside the rooms");
}

#[gpui::test]
fn a_room_that_cant_take_them_says_why(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let office = r.room_at(r.office);
    r.carry_kim(office);
    r.let_go(office);
    assert_eq!(r.toast().as_deref(), Some("Kim can't join Office"));
    assert!(r.didnt_try_to_move());
}

#[gpui::test]
fn you_cant_take_yourself_to_a_room_only_others_may_join(cx: &mut TestAppContext) {
    let r = open(cx, Role::Member);
    let (me, access) = (r.client.user_id(), not_for_you(ChannelUse::Join));
    r.client.pretend_access(r.workspace, r.studio, access);
    let (lounge, studio) = (r.lounge, r.studio);
    let shell = r.shell.clone();
    let rooms = r.cx.update(|_, cx| shell.read(cx).rooms_for(me, lounge));
    let there = rooms.iter().find(|room| room.channel == studio);
    assert_eq!(there.expect("listed").cant, Some(CantTake::NotYou));
}

#[gpui::test]
fn someone_you_may_not_move_cant_be_dragged(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let studio = r.room_at(r.studio);
    r.carry_kim(studio);
    assert_eq!(r.landing(r.studio), None);
    r.let_go(studio);
    assert!(r.didnt_try_to_move());
    // Until the workspace lets everyone.
    let me = Standing::before_roles(Role::Member);
    r.client.pretend_hosting(r.workspace, me, true);
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
    r.cx.run_until_parked();
    r.carry_kim(studio);
    assert_eq!(r.landing(r.studio), Some(Landing::Takes));
}

#[gpui::test]
fn the_menu_moves_without_a_mouse(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let kim = r.kim_at();
    r.cx.simulate_click(kim, Modifiers::none());
    r.cx.run_until_parked();
    let rows = r.labels("MenuItem");
    for row in ["Move to", "Mute for everyone", "Disconnect…"] {
        assert!(rows.iter().any(|r| r == row), "{row} in {rows:?}");
    }
    let shell = r.shell.clone();
    r.choose("Mute for everyone");
    let lengths = r.items_in("Mute Kim for everyone");
    assert_eq!(lengths, ["15 minutes", "1 hour", "1 day"]);
    r.cx.simulate_keystrokes("left");
    r.choose("Move to");
    let open =
        r.cx.update(|_, cx| shell.read(cx).person_menu.target().is_some());
    assert!(open, "the menu stays");
    let rooms = r.items_in("Move Kim to");
    assert_eq!(rooms, ["Lounge", "Studio", "Office"]);
    // The first that can take them: Kim is in the lounge.
    r.cx.simulate_keystrokes("enter");
    assert!(r.tried_to_move());
}

#[gpui::test]
fn a_member_is_offered_nothing_to_do_to_others(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let kim = r.kim_at();
    r.cx.simulate_click(kim, Modifiers::none());
    r.cx.run_until_parked();
    let rows = r.labels("MenuItem");
    assert!(rows.iter().any(|r| r == "Message"), "{rows:?}");
    for row in ["Move to", "Mute for everyone", "Disconnect…"] {
        assert!(!rows.iter().any(|r| r == row), "{row}");
    }
}

/// The rows about someone's sounds in Kim's menu, opened anew; `choose` picks the first.
fn sound_rows(r: &mut Rooms<'_>, choose: bool) -> Vec<String> {
    let kim = r.kim_at();
    (r.cx).simulate_mouse_down(kim, MouseButton::Right, Modifiers::none());
    (r.cx).simulate_mouse_up(kim, MouseButton::Right, Modifiers::none());
    r.cx.run_until_parked();
    let rows = r.labels("MenuItem");
    let about_sounds = |row: &String| row.ends_with("their sounds");
    let rows: Vec<String> = rows.into_iter().filter(about_sounds).collect();
    match rows.first().filter(|_| choose) {
        Some(row) => r.choose(row),
        None => r.cx.simulate_keystrokes("escape"),
    }
    r.cx.run_until_parked();
    rows
}

#[gpui::test]
fn the_sounds_of_someone_in_your_call_can_be_muted(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.client.pretend_server_has_soundboard(true);
    assert!(sound_rows(&mut r, false).is_empty(), "you're in no call");
    let (me, kim) = (r.client.user_id(), r.kim);
    let seats = vec![seat(me, r.lounge), seat(kim, r.lounge)];
    r.client.pretend_in_voice(r.lounge, seats);

    assert_eq!(sound_rows(&mut r, true), ["Mute their sounds"]);
    assert!(r.client.soundboard_prefs().muted.contains(&kim));
    assert_eq!(sound_rows(&mut r, true), ["Unmute their sounds"]);
    assert!(r.client.soundboard_prefs().muted.is_empty());

    r.client.pretend_server_has_soundboard(false);
    assert!(sound_rows(&mut r, false).is_empty(), "on an older server");
}

/// You, in the lounge with an open microphone, moved to the studio by Kim.
fn moved(r: &mut Rooms<'_>) {
    r.client.pretend_my_seat(seat(r.client.user_id(), r.lounge));
    r.client.pretend_moved(r.kim, r.lounge, r.studio);
}

fn tell(r: &mut Rooms<'_>) {
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.tell_of_move(cx)));
    r.cx.run_until_parked();
}

const MOVED: &str = "Kim moved you from Lounge to Studio";

#[gpui::test]
fn being_moved_is_said_with_the_way_back_before_the_microphone_opens(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    moved(&mut r);
    assert!(!r.client.mic_open(), "nothing said yet");
    tell(&mut r);
    assert!(r.labels("Status").iter().any(|l| l == MOVED));
    let buttons = r.labels("Button");
    for button in ["Go back", "Leave voice"] {
        assert!(buttons.iter().any(|b| b == button), "{button}");
    }
    assert!(!r.client.mic_open(), "only just said");
    let client = r.client.clone();
    assert!(
        r.rt.block_on(async {
            tokio::time::sleep(yapp_client_core::MOVED_PAUSE).await;
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            client.mic_open()
        }),
        "a second after it was said"
    );
}

#[gpui::test]
fn a_move_nobody_could_see_opens_no_microphone(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.sight_changed(true, cx)));
    moved(&mut r);
    tell(&mut r);
    assert!(!r.labels("Status").iter().any(|l| l == MOVED));
    let client = r.client.clone();
    let wait = std::time::Duration::from_millis(1300);
    r.rt.block_on(async { tokio::time::sleep(wait).await });
    assert!(client.voice_choice().self_mute, "muted, for all to see");
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.sight_changed(false, cx)));
    r.cx.run_until_parked();
    assert!(r.labels("Status").iter().any(|l| l == MOVED), "once back");
    r.rt.block_on(async { tokio::time::sleep(wait).await });
    assert!(!client.mic_open(), "and it takes a press to open");
}

impl Rooms<'_> {
    /// The notice of a move, as it's read out; `None` if it isn't there.
    fn notice(&mut self) -> Option<String> {
        let said = self.labels("Status");
        said.into_iter().find(|l| l.starts_with(MOVED))
    }

    fn wait(&mut self, seconds: u64) {
        let time = std::time::Duration::from_secs(seconds);
        self.cx.executor().advance_clock(time);
        self.cx.run_until_parked();
    }

    fn come_back(&mut self) {
        self.cx.update(|window, _| window.activate_window());
        self.cx.run_until_parked();
    }

    /// Cover the window with another app's.
    fn cover(&mut self) {
        self.cx.deactivate_window();
        self.cx.run_until_parked();
    }

    /// Whether the microphone is open a second after the move was said.
    fn opens_by_itself(&mut self) -> bool {
        let wait = yapp_client_core::MOVED_PAUSE + std::time::Duration::from_millis(300);
        self.rt.block_on(async { tokio::time::sleep(wait).await });
        self.client.mic_open()
    }

    /// Take down what the system is asked to notify of.
    fn with_notifications(&mut self) {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| {
            cx.set_app_identity("test", "Test");
            shell.update(cx, |s, _| s.notifications = Some(Default::default()));
        });
    }

    /// The titles of the notifications there now.
    fn notified(&mut self) -> Vec<String> {
        let there = self.cx.delivered_system_notifications();
        there.into_iter().map(|n| n.title.to_string()).collect()
    }
}

/// Twenty seconds nobody looks at aren't time to read it.
#[gpui::test]
fn the_notice_waits_while_yapp_is_behind_something_else(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.with_notifications();
    r.come_back();
    r.cover();
    moved(&mut r);
    tell(&mut r);
    r.wait(60);
    assert_eq!(r.notified(), [MOVED]);
    r.come_back();
    assert!(r.notice().is_some(), "still to read");
    r.wait(15);
    r.cover();
    r.wait(60);
    assert_eq!(r.notified(), [MOVED]);
    r.come_back();
    r.wait(4);
    assert!(r.notice().is_some(), "five seconds left");
    r.wait(2);
    assert_eq!(r.notice(), None);
    assert!(r.notified().is_empty(), "it goes with the notice");
}

#[gpui::test]
fn behind_something_else_a_move_you_cant_hear_opens_no_microphone(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    r.cover();
    // The tests' app plays nothing.
    moved(&mut r);
    tell(&mut r);
    assert!(!r.opens_by_itself());
    assert!(r.client.voice_choice().self_mute, "muted, for all to see");
    r.come_back();
    assert!(!r.opens_by_itself(), "and it takes a press to open");
}

#[gpui::test]
fn behind_something_else_a_move_has_its_sound(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    let (sounds, overheard) = Sounds::overheard();
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |s, _| s.sounds = sounds));
    let changed = |r: &mut Rooms<'_>| {
        let shell = r.shell.clone();
        r.cx.update(|_, cx| shell.update(cx, |s, cx| s.observe_sounds(cx)));
        tell(r);
    };
    changed(&mut r);
    r.client.pretend_my_seat(seat(r.client.user_id(), r.lounge));
    changed(&mut r);
    assert_eq!(overheard.played(), [Sound::JoinSelf]);
    r.cover();
    r.client.pretend_moved(r.kim, r.lounge, r.studio);
    changed(&mut r);
    assert_eq!(overheard.played(), [Sound::Moved], "its own, and only that");
    changed(&mut r);
    assert_eq!(overheard.played(), [], "once");
    assert!(r.opens_by_itself(), "you heard it");
}

/// The way back can fail (the room is full, or gone): the notice says why, wherever in
/// YAPP you are, and leaves time to read that.
#[gpui::test]
fn going_back_that_fails_says_why_in_the_notice(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    moved(&mut r);
    tell(&mut r);
    r.wait(15);
    let back = r.at("moved-go-back".into());
    r.cx.simulate_click(back, Modifiers::none());
    let shell = r.shell.clone();
    let said = run_jobs_until(&r.rt, r.cx, |cx| {
        let tree = a11y_tree::tree(cx);
        let said = tree.with_role("Status");
        let why = |l: &String| {
            l.starts_with(MOVED) && l.contains("Couldn't go back. ") && l.ends_with("You're muted.")
        };
        said.iter().filter_map(|n| n.label.clone()).any(|l| why(&l))
    });
    assert!(said, "{:?}", r.labels("Status"));
    r.cx.update(|_, cx| assert!(shell.read(cx).composer_notice.is_none()));
    r.wait(15);
    assert!(r.notice().is_some(), "time to read it");
    r.wait(6);
    assert_eq!(r.notice(), None);
}

#[gpui::test]
fn being_disconnected_behind_something_else_is_notified(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.with_notifications();
    r.come_back();
    let (shell, kim, lounge) = (r.shell.clone(), r.kim, r.lounge);
    let disconnect = |r: &mut Rooms<'_>| {
        let shell = shell.clone();
        r.cx.update(|_, cx| shell.update(cx, |s, cx| s.tell_of_disconnect(kim, lounge, cx)));
    };
    disconnect(&mut r);
    let line = "Kim disconnected you from Lounge";
    assert_eq!(r.toast().as_deref(), Some(line));
    assert!(r.notified().is_empty(), "you're looking");
    r.cover();
    disconnect(&mut r);
    assert_eq!(r.notified(), [line]);
}

#[gpui::test]
fn the_notice_goes_with_the_room(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    moved(&mut r);
    tell(&mut r);
    r.client.pretend_my_seat(seat(r.client.user_id(), r.lounge));
    tell(&mut r);
    assert!(!r.labels("Status").iter().any(|l| l == MOVED));
}

#[gpui::test]
fn unmuting_while_muted_by_a_moderator_says_why_it_wont_work(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let mine = VoiceStateDto {
        self_mute: true,
        muted_by_staff: true,
        terminal: None,
        ..seat(r.client.user_id(), r.lounge)
    };
    r.client.pretend_my_seat(mine);
    r.client.pretend_held_back(HeldBack {
        by: HeldBackBy::Mute,
        until: None,
    });
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.toggle_microphone(cx)));
    assert_eq!(
        r.toast().as_deref(),
        Some("Muted by a moderator. Unmuting won't work for now.")
    );
    // Rules have no lines of their own in the voice bar, but a press is answered too.
    r.client.pretend_held_back(HeldBack {
        by: HeldBackBy::Rules,
        until: None,
    });
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.toggle_microphone(cx)));
    assert_eq!(r.toast().as_deref(), Some("Unmuting won't work for now."));
}

/// The sidebar is narrow: beside the buttons, the reason ran over six short lines.
#[gpui::test]
fn why_nobody_hears_you_has_the_bars_width_over_its_buttons(cx: &mut TestAppContext) {
    let r = open(cx, Role::Member);
    let mine = seat(r.client.user_id(), r.lounge);
    let off = YourCamera::Off;
    r.client.pretend_in_call(r.lounge, vec![mine], off);
    r.client.pretend_held_back(HeldBack {
        by: HeldBackBy::Mute,
        until: None,
    });
    r.cx.update(|window, _| window.refresh());
    r.cx.run_until_parked();
    let bar = r.cx.debug_bounds("your-call").expect("drawn");
    let words = r.cx.debug_bounds("voice-bar-words").expect("in a call");
    let buttons = r.cx.debug_bounds("voice-bar-buttons").expect("in a call");
    assert!(words.bottom() <= buttons.top());
    assert!(words.size.width > bar.size.width - gpui::px(28.0));
}

const LOST: &str = "The call ended because the server restarted";

fn lose_the_call(r: &mut Rooms<'_>) {
    let (shell, lounge) = (r.shell.clone(), r.lounge);
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.tell_of_lost_call(lounge, cx)));
    r.cx.run_until_parked();
}

fn shows(r: &mut Rooms<'_>, role: &str, start: &str) -> bool {
    r.labels(role).iter().any(|l| l.starts_with(start))
}

#[gpui::test]
fn a_call_lost_to_a_restart_is_said_with_a_way_to_join_again(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.with_notifications();
    lose_the_call(&mut r);
    assert_eq!(r.notified(), [LOST], "behind another app");
    r.wait(60);
    r.come_back();
    assert!(shows(&mut r, "Status", LOST), "still to read");
    assert!(!r.client.mic_open());
    // Offline it can't work, and says why right there.
    let join = r.at("call-lost-join".into());
    r.cx.simulate_click(join, Modifiers::none());
    let failed = run_jobs_until(&r.rt, r.cx, |cx| {
        let tree = a11y_tree::tree(cx);
        let said = tree.with_role("Status");
        (said.iter().filter_map(|n| n.label.clone()))
            .any(|l| l.starts_with(LOST) && l.contains("Couldn't join. "))
    });
    assert!(failed, "{:?}", r.labels("Status"));
    r.wait(21);
    assert!(!shows(&mut r, "Status", LOST), "read by now");
}

#[gpui::test]
fn theres_no_joining_again_in_a_room_that_is_gone(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    lose_the_call(&mut r);
    assert!(shows(&mut r, "Button", "Join again"));
    let shell = r.shell.clone();
    r.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.workspaces.clear();
            cx.notify();
        })
    });
    r.cx.run_until_parked();
    assert!(shows(&mut r, "Status", LOST));
    assert!(!shows(&mut r, "Button", "Join again"));
}

#[gpui::test]
fn back_in_a_call_the_lost_one_is_no_news(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.come_back();
    lose_the_call(&mut r);
    r.client.pretend_my_seat(seat(r.client.user_id(), r.studio));
    let shell = r.shell.clone();
    r.cx.update(|_, cx| shell.update(cx, |s, cx| s.lost_call_follows_voice(cx)));
    r.cx.run_until_parked();
    assert!(!shows(&mut r, "Status", LOST));
}
