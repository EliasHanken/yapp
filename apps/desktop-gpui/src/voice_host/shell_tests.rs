//! Hosting voice inside the shell, on an offline client told what a connection would have
//! said: dragging someone in the voice list, their menu, and being moved yourself.

use std::rc::Rc;

use gpui::{
    Entity, KeyBinding, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    px,
};
use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
use yapp_client_core::{ClientHandle, HeldBack};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Role, Seq, UserId, WorkspaceId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::voice_host::HeldBackBy;

use super::CantTake;
use super::dragging::Landing;
use crate::a11y_tree;
use crate::form::testing::{offline_client_with, run_jobs_until};
use crate::shell::{CloseTopmost, Shell};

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
    }
}

/// Three voice rooms with Kim, a member, in the lounge, seen by someone who is `me` there.
fn open(cx: &mut TestAppContext, me: Role) -> Rooms<'_> {
    cx.update(|cx| {
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
        crate::confirm::bind_keys(cx);
        crate::ui::menu::bind_keys(cx);
        cx.bind_keys([KeyBinding::new("escape", CloseTopmost, Some("Shell"))]);
    });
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
    client.pretend_in_voice(seat(kim, lounge));
    let (handle, for_shell) = (rt.handle().clone(), client.clone());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, for_shell, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.workspaces = vec![WorkspaceView {
                id: workspace,
                name: "Games".into(),
                role: me,
                channels,
            }];
            s.member_roles
                .arrived_for_tests(workspace, &[(kim, Role::Member)]);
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

    fn labels(&mut self, role: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let nodes = tree.with_role(role);
        nodes.iter().filter_map(|n| n.label.clone()).collect()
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
    assert!(!r.tried_to_move());
    assert_eq!(r.toast(), None);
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
    assert!(!r.tried_to_move(), "after Escape");

    let nowhere = gpui::point(px(700.0), px(300.0));
    r.carry_kim(nowhere);
    r.let_go(nowhere);
    assert_eq!(r.landing(r.studio), None);
    assert!(!r.tried_to_move(), "let go beside the rooms");
}

#[gpui::test]
fn a_room_that_cant_take_them_says_why(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let office = r.room_at(r.office);
    r.carry_kim(office);
    r.let_go(office);
    assert_eq!(r.toast().as_deref(), Some("Kim can't join Office"));
    assert!(!r.tried_to_move());
}

#[gpui::test]
fn someone_you_may_not_move_cant_be_dragged(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let studio = r.room_at(r.studio);
    r.carry_kim(studio);
    assert_eq!(r.landing(r.studio), None);
    r.let_go(studio);
    assert!(!r.tried_to_move());
    // Until the workspace lets everyone.
    r.client.pretend_hosting(r.workspace, Role::Member, true);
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
    let choose = |r: &mut Rooms<'_>, label: &str| {
        let ix = (r.labels("MenuItem").iter())
            .position(|l| l.starts_with(label))
            .expect("there");
        r.cx.simulate_keystrokes("home");
        for _ in 0..ix {
            r.cx.simulate_keystrokes("down");
        }
        r.cx.simulate_keystrokes("enter");
        r.cx.run_until_parked();
    };
    choose(&mut r, "Mute for everyone");
    let lengths = r.labels("MenuItem");
    assert_eq!(lengths, ["15 minutes", "1 hour", "1 day", "Back"]);
    choose(&mut r, "Back");
    choose(&mut r, "Move to");
    let open =
        r.cx.update(|_, cx| shell.read(cx).person_menu.target().is_some());
    assert!(open, "the rooms are a page of the same menu");
    let rooms = r.labels("MenuItem");
    assert!(rooms[1].starts_with("Studio"), "{rooms:?}");
    r.cx.simulate_keystrokes("home enter");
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

/// You, in the lounge with an open microphone, moved to the studio by Kim.
fn moved(r: &mut Rooms<'_>) {
    r.client
        .pretend_in_voice(seat(r.client.user_id(), r.lounge));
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

#[gpui::test]
fn the_notice_goes_with_the_room(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    moved(&mut r);
    tell(&mut r);
    r.client
        .pretend_in_voice(seat(r.client.user_id(), r.lounge));
    tell(&mut r);
    assert!(!r.labels("Status").iter().any(|l| l == MOVED));
}

#[gpui::test]
fn unmuting_while_muted_by_a_moderator_says_why_it_wont_work(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let mine = VoiceStateDto {
        self_mute: true,
        muted_by_staff: true,
        ..seat(r.client.user_id(), r.lounge)
    };
    r.client.pretend_in_voice(mine);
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
}
