//! Rooms inside the shell: a private one is never swapped for your open one, and what
//! happens to the page, the keyboard and what you were writing when the room (or any
//! channel) you're looking at goes.

use std::rc::Rc;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use yapp_client_core::cache::Cache;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Role, Seq, UserId, WorkspaceId};
use yapp_protocol::http::{ChannelDto, ListWorkspacesResponse, WorkspaceDto};
use yapp_protocol::rooms::RoomDto;

use crate::a11y_tree;
use crate::form::testing::offline_client;
use crate::shell::Shell;

const ENDED: &str = "The room ended, and its messages were deleted";

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    dir: tempfile::TempDir,
}

fn channel(ws: WorkspaceId, name: &str, kind: ChannelKind) -> ChannelDto {
    ChannelDto {
        id: ChannelId::new(),
        workspace_id: ws,
        name: name.into(),
        kind,
        medium: ChannelMedium::Text,
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
        muted_until: None,
        slow_mode_s: 0,
        room: None,
    }
}

fn room(ws: WorkspaceId, name: &str, kind: ChannelKind, made_by: UserId) -> ChannelDto {
    ChannelDto {
        medium: ChannelMedium::Voice,
        room: Some(RoomDto {
            made_by: Some(made_by),
        }),
        ..channel(ws, name, kind)
    }
}

/// Two workspaces: the first has the `general` an app starts in; the second, a text
/// channel and then `last`.
fn two_workspaces(last: impl FnOnce(WorkspaceId) -> ChannelDto) -> ListWorkspacesResponse {
    let workspace = |id, name: &str, channels| WorkspaceDto {
        id,
        name: name.into(),
        role: Role::Member,
        sign_up_allowed: false,
        channels,
        lockdown: None,
        timed_out_until: None,
        rules_pending: false,
        may_start_rooms: true,
    };
    let (first, second) = (WorkspaceId::new(), WorkspaceId::new());
    let general = channel(first, "general", ChannelKind::Public);
    let lobby = channel(second, "lobby", ChannelKind::Public);
    ListWorkspacesResponse {
        workspaces: vec![
            workspace(first, "Work", vec![general]),
            workspace(second, "Gamers", vec![lobby, last(second)]),
        ],
        direct: vec![],
    }
}

impl<'a> Opened<'a> {
    /// The shell with `list` as its workspaces, showing the last channel of the last one.
    fn at(
        cx: &'a mut TestAppContext,
        list: impl FnOnce(UserId) -> ListWorkspacesResponse,
    ) -> (Self, ListWorkspacesResponse) {
        cx.update(|cx| {
            crate::form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
            crate::confirm::bind_keys(cx);
        });
        let (rt, client, dir) = offline_client();
        let list = list(client.user_id());
        let handle = rt.handle().clone();
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let mut opened = Opened { shell, cx, rt, dir };
        opened.listed(&list);
        let shown = list.workspaces[1].channels[1].id;
        let shell = opened.shell.clone();
        opened.cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.select_channel(shown, cx);
                s.focus_composer(window, cx);
            })
        });
        opened.cx.run_until_parked();
        (opened, list)
    }

    /// The server's list is now `list`.
    fn listed(&mut self, list: &ListWorkspacesResponse) {
        let path = self.dir.path().join("cache.db");
        let workspaces = list.workspaces.clone();
        self.rt.block_on(async {
            let cache = Cache::open(&path).expect("the cache");
            (cache.upsert_directory(workspaces, vec![]).await).expect("listed");
            cache.close().await;
        });
        self.cx.update(|_, cx| {
            self.shell.update(cx, |s, cx| {
                s.client.list_rooms_for_tests(list);
                s.channels_changed(cx);
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    fn start_private(&mut self) {
        let shell = self.shell.clone();
        (self.cx).update(|window, cx| shell.update(cx, |s, cx| s.start_room(true, window, cx)));
        self.cx.run_until_parked();
    }

    fn channel(&mut self) -> Option<ChannelId> {
        self.cx.update(|_, cx| self.shell.read(cx).channel)
    }

    fn workspace(&mut self) -> Option<WorkspaceId> {
        self.cx
            .update(|_, cx| self.shell.read(cx).shown_workspace())
    }

    fn typed(&mut self) -> String {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).composer.input.read(cx).text().to_owned())
    }

    fn writing(&mut self) -> bool {
        let shell = self.shell.clone();
        self.cx.update(|window, cx| {
            let input = shell.read(cx).composer.input.clone();
            input.focus_handle(cx).is_focused(window)
        })
    }

    /// Whether the page says `text`.
    fn says(&mut self, text: &str) -> bool {
        let tree = a11y_tree::tree(self.cx);
        (tree.nodes.iter()).any(|n| n.label.as_deref().is_some_and(|l| l.contains(text)))
    }
}

/// `list` without the channel on screen.
fn without_the_last(mut list: ListWorkspacesResponse) -> ListWorkspacesResponse {
    list.workspaces[1].channels.pop();
    list
}

#[gpui::test]
fn asking_for_a_private_room_never_puts_you_in_your_open_one(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |me| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, me))
    });
    let lobby = list.workspaces[1].channels[0].id;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(lobby, cx)));
    o.start_private();
    assert_eq!(o.channel(), Some(lobby), "you stay where you are");
    let tree = a11y_tree::tree(o.cx);
    let question = tree.one("AlertDialog").label.clone();
    assert_eq!(question.as_deref(), Some("You already have a room open"));
    for answer in ["Cancel", "Go to it", "End room"] {
        assert_eq!(tree.labelled(answer).role, "Button");
    }
    // Enter does what can be undone.
    o.cx.simulate_keystrokes("enter");
    assert_eq!(o.channel(), Some(list.workspaces[1].channels[1].id));
}

#[gpui::test]
fn asking_for_a_private_room_again_goes_to_it(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |me| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Private, me))
    });
    let lobby = list.workspaces[1].channels[0].id;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(lobby, cx)));
    o.start_private();
    assert_eq!(o.channel(), Some(list.workspaces[1].channels[1].id));
}

#[gpui::test]
fn a_room_that_ends_says_so_and_keeps_what_you_were_writing(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let here = Some(list.workspaces[1].id);
    let [lobby, room] = [0, 1].map(|i| list.workspaces[1].channels[i].id);
    let shell = o.shell.clone();
    let select = |o: &mut Opened<'_>, channel| {
        (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(channel, cx)));
        o.cx.run_until_parked();
    };
    select(&mut o, lobby);
    o.cx.simulate_input("later, for the lobby");
    select(&mut o, room);
    assert!(o.writing());
    o.cx.simulate_input("only for the room");
    let list = without_the_last(list);
    o.listed(&list);
    assert_eq!(o.workspace(), here, "the same workspace");
    assert_eq!(o.channel(), None, "no other channel to write in by mistake");
    assert!(o.says(ENDED));
    assert!(o.says("only for the room"), "to copy");
    assert!(!o.writing());
    o.cx.simulate_input(" and more");
    o.cx.simulate_keystrokes("enter");

    // Another change in the list leaves it there, and a channel takes its place, clean.
    o.listed(&list);
    assert!(o.says(ENDED));
    select(&mut o, lobby);
    assert_eq!(o.typed(), "later, for the lobby");
    assert!(!o.says(ENDED));
}

#[gpui::test]
fn a_channel_you_were_taken_out_of_says_that(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Private))
    });
    let here = Some(list.workspaces[1].id);
    o.cx.simulate_input("half a plan");
    o.listed(&without_the_last(list));
    assert_eq!(o.workspace(), here);
    assert!(o.says("You're no longer in #plans"));
    assert!(o.says("half a plan"));
    assert!(!o.writing());
}

#[gpui::test]
fn both_message_boxes_of_a_room_say_its_messages_go(cx: &mut TestAppContext) {
    use crate::composer::ComposeTarget::{Channel, Thread};
    let (o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let shell = o.shell.clone();
    o.cx.update(|_, cx| {
        for target in [Channel, Thread] {
            let shown = shell.read(cx).placeholder_in(target);
            assert!(shown.contains("deleted when the room ends"), "{shown}");
        }
        shell.update(cx, |s, cx| {
            s.select_channel(list.workspaces[1].channels[0].id, cx);
            assert_eq!(s.placeholder_in(Channel), "Message #lobby");
            assert_eq!(s.placeholder_in(Thread), "Reply in the thread");
        });
    });
}
