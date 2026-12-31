//! Rooms inside the shell: a private one is never swapped for your open one, and what
//! happens to the page, the keyboard and what you were writing when the room (or any
//! channel) you're looking at goes. [`Opened`] serves `crate::keeping_out`'s tests too.

use std::rc::Rc;

use gpui::{Context, Entity, Focusable as _, TestAppContext, VisualTestContext, Window};
use yapp_client_core::cache::{Cache, Timeline};
use yapp_client_core::call::YourCamera;
use yapp_client_core::{ClientEvent, ClientHandle};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelUse, ClientMessageId, MessageBody, MessageId,
    Role, Seq, UserId, WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, ListWorkspacesResponse, UserDto, WorkspaceDto};
use yapp_protocol::rooms::RoomDto;

use crate::a11y_tree;
use crate::call_refusals::{NO_CAMERA, NO_SHARE};
use crate::composer::ComposeTarget;
use crate::form::testing::{ClosesWindow, offline_client, run_jobs_until};
use crate::shell::Shell;
use crate::shell_fixture::not_for_you;

const ENDED: &str = "The room ended, and its messages were deleted";

pub(crate) struct Opened<'a> {
    pub(crate) shell: Entity<Shell>,
    _closes: ClosesWindow,
    pub(crate) cx: &'a mut VisualTestContext,
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) dir: tempfile::TempDir,
}

pub(crate) fn channel(ws: WorkspaceId, name: &str, kind: ChannelKind) -> ChannelDto {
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
        access: Default::default(),
        repository: None,
    }
}

fn room(ws: WorkspaceId, name: &str, kind: ChannelKind, made_by: UserId) -> ChannelDto {
    ChannelDto {
        medium: ChannelMedium::Voice,
        room: Some(RoomDto {
            made_by: Some(made_by),
        }),
        access: Default::default(),
        ..channel(ws, name, kind)
    }
}

/// Two workspaces: the first has the `general` an app starts in; the second, a text
/// channel and then `last`.
pub(crate) fn two_workspaces(
    last: impl FnOnce(WorkspaceId) -> ChannelDto,
) -> ListWorkspacesResponse {
    let workspace = |id, name: &str, channels| WorkspaceDto {
        id,
        name: name.into(),
        role: Role::Member,
        sign_up_allowed: false,
        channels,
        lockdown: None,
        timed_out_until: None,
        rules_pending: false,
        welcome_waits: false,
        may_start_rooms: true,
        may_make_events: false,
        everyone_starts_rooms: false,
        everyone_makes_events: false,
        everyone_moves: false,
        link_cards_off: false,
        youtube_cards_off: false,
        games_off: false,
        kept_out: Vec::new(),
        tone: Default::default(),
        soundboard: false,
        standing: None,
        sections: Vec::new(),
        look: Default::default(),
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
    /// Lay the sidebar over the page, in a window too small to have it beside.
    pub(crate) fn lay_sidebar_over(&mut self) {
        let shell = self.shell.clone();
        self.cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                assert_eq!(s.sidebar_is(), crate::sidebar::Sits::Away);
                s.toggle_sidebar(window, cx);
            })
        });
        self.cx.run_until_parked();
    }

    /// The shell with `list` as its workspaces, showing the last channel of the last one.
    pub(crate) fn at(
        cx: &'a mut TestAppContext,
        list: impl FnOnce(UserId) -> ListWorkspacesResponse,
    ) -> (Self, ListWorkspacesResponse) {
        Self::with(cx, offline_client(), list)
    }

    /// The same, for this client.
    pub(crate) fn with(
        cx: &'a mut TestAppContext,
        (rt, client, dir): (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir),
        list: impl FnOnce(UserId) -> ListWorkspacesResponse,
    ) -> (Self, ListWorkspacesResponse) {
        cx.update(crate::keys::bind_keys);
        let list = list(client.user_id());
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let mut opened = Opened {
            shell,
            _closes: ClosesWindow::of(cx),
            cx,
            rt,
            dir,
        };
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
    pub(crate) fn listed(&mut self, list: &ListWorkspacesResponse) {
        let client = (self.cx).update(|_, cx| self.shell.read(cx).client.clone());
        let told = client.list_for_tests(list.clone());
        self.rt.block_on(told).expect("listed");
        self.cx.update(|_, cx| {
            self.shell.update(cx, |s, cx| {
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

    pub(crate) fn channel(&mut self) -> Option<ChannelId> {
        self.cx.update(|_, cx| self.shell.read(cx).channel)
    }

    fn workspace(&mut self) -> Option<WorkspaceId> {
        self.cx
            .update(|_, cx| self.shell.read(cx).shown_workspace())
    }

    pub(crate) fn typed(&mut self) -> String {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).composer.input.read(cx).text().to_owned())
    }

    pub(crate) fn writing(&mut self) -> bool {
        let shell = self.shell.clone();
        self.cx.update(|window, cx| {
            let input = shell.read(cx).composer.input.clone();
            input.focus_handle(cx).is_focused(window)
        })
    }

    /// What the toast showing says.
    pub(crate) fn toast(&mut self) -> String {
        let shell = self.shell.clone();
        let showing = (self.cx).update(|_, cx| shell.read(cx).toasts.showing());
        showing
            .map(|(said, _)| said.to_string())
            .unwrap_or_default()
    }

    /// Whether the page says `text`.
    pub(crate) fn says(&mut self, text: &str) -> bool {
        let tree = a11y_tree::tree(self.cx);
        (tree.nodes.iter()).any(|n| n.label.as_deref().is_some_and(|l| l.contains(text)))
    }
}

/// Do `change` to what this device holds.
fn cached<T>(o: &Opened<'_>, change: impl AsyncFnOnce(&Cache) -> T) -> T {
    let path = o.dir.path().join("cache.db");
    o.rt.block_on(async {
        let cache = Cache::open(&path).expect("the cache");
        let done = change(&cache).await;
        cache.close().await;
        done
    })
}

/// You wrote `text` in `channel`, and it waits to be sent: until you can't take it back
/// any more, if `held`. Its key, and its place on this device.
fn wrote(o: &mut Opened<'_>, channel: ChannelId, text: &str, held: bool) -> (ClientMessageId, i64) {
    let me = UserDto {
        id: (o.cx).update(|_, cx| o.shell.read(cx).client.user_id()),
        username: "me".into(),
        display_name: "Me".into(),
        avatar: None,
        bot: false,
    };
    let (key, body) = (ClientMessageId::new(), MessageBody::parse(text).unwrap());
    let row = cached(o, async |cache| match held {
        true => {
            cache
                .enqueue_held(channel, key, body, me, 1, i64::MAX)
                .await
        }
        false => cache.enqueue_send(channel, key, body, me, 1).await,
    });
    (key, row.expect("queued"))
}

#[gpui::test]
fn what_waited_to_be_sent_in_it_is_on_the_page_too(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let room = list.workspaces[1].channels[1].id;
    wrote(&mut o, room, "written on the train", false);
    let (_, failed) = wrote(&mut o, room, "refused once", false);
    let thread = Timeline::Thread {
        channel: room,
        root: MessageId::new(),
    };
    cached(&o, async |cache| {
        cache.mark_failed(failed, "too long".into()).await.unwrap();
        cache.save_draft(thread, "half a reply").await.unwrap();
    });
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| {
        shell.update(cx, |s, _| {
            let file = yapp_client_core::composer::Attachment {
                path: "/tmp/cat.png".into(),
                name: "cat.png".into(),
                bytes: 4,
                image: true,
                approved: None,
            };
            s.composer.model_mut().attach(file, 10);
        })
    });
    o.cx.simulate_input("just now");
    o.listed(&without_the_last(list));
    for text in [
        "written on the train",
        "refused once",
        "half a reply",
        "just now",
        "cat.png",
    ] {
        assert!(o.says(text), "{text}");
    }
}

#[gpui::test]
fn a_room_that_ends_elsewhere_says_what_you_hadnt_sent(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let [lobby, room] = [0, 1].map(|i| list.workspaces[1].channels[i].id);
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(lobby, cx)));
    wrote(&mut o, room, "see you there", false);
    o.listed(&without_the_last(list));
    assert_eq!(o.channel(), Some(lobby), "you stay where you are");
    let said = o.toast();
    assert!(said.contains("adas-room"), "{said}");
    assert!(said.contains("see you there"), "{said}");
}

/// A page or a dialog may lead straight to another channel, so what you hadn't sent can't
/// only be said under it.
#[gpui::test]
fn a_room_that_ends_under_a_page_says_what_you_hadnt_sent_over_it(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let [lobby, room] = [0, 1].map(|i| list.workspaces[1].channels[i].id);
    let shell = o.shell.clone();
    type Cover = fn(&mut Shell, &mut Window, &mut Context<Shell>);
    let covers: [(&str, Cover); 3] = [
        ("Friends", |s, window, cx| {
            s.show_friends(true, crate::friends::no_lists(), cx);
            s.open_friends(window, cx);
        }),
        ("Requests", |s, window, cx| s.open_requests(window, cx)),
        ("the welcome page", |s, window, cx| {
            s.open_welcome(window, cx)
        }),
    ];
    let mut unsaid = Vec::new();
    for (what, cover) in covers {
        o.listed(&list);
        let (_, local) = wrote(&mut o, room, "before", false);
        (o.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.show_toast("Nothing", None, cx);
                s.select_channel(room, cx);
                s.focus_composer(window, cx);
            })
        });
        o.cx.simulate_input("half a thought");
        (o.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                let view = s.client.open_channel(room).unwrap();
                let at = view.position_of(local).unwrap().unwrap();
                let mut row = view.rows(at..at + 1).unwrap()[0].clone();
                row.id = Some(MessageId::new());
                row.body = "a better word".into();
                s.start_edit(ComposeTarget::Channel, &row, window, cx);
                cover(s, window, cx);
            })
        });
        o.cx.run_until_parked();
        let covered = |s: &Shell| (s.page_open(), s.has_modal());
        let before = (o.cx).update(|_, cx| covered(shell.read(cx)));
        assert_ne!(before, (false, false), "{what}");
        o.listed(&without_the_last(list.clone()));
        let said = o.toast();
        for text in ["adas-room", "before", "half a thought", "a better word"] {
            if !said.contains(text) {
                unsaid.push(format!("{what}: {text} in {said:?}"));
            }
        }
        let after = (o.cx).update(|_, cx| covered(shell.read(cx)));
        assert_eq!(after, before, "{what} stays");
        assert_eq!(o.channel(), None, "{what}");
        (o.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.close_modal(window, cx);
                s.select_channel(lobby, cx);
            })
        });
        assert_eq!(o.typed(), "", "{what}");
    }
    assert!(unsaid.is_empty(), "{unsaid:#?}");
}

/// An edit you left there unfinished is said too.
#[gpui::test]
fn a_room_that_ends_while_youre_elsewhere_says_what_an_edit_had(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let [lobby, room] = [0, 1].map(|i| list.workspaces[1].channels[i].id);
    o.listed(&list);
    let (_, local) = wrote(&mut o, room, "before", false);
    let shell = o.shell.clone();
    (o.cx).update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.select_channel(room, cx);
            let view = s.client.open_channel(room).unwrap();
            let at = view.position_of(local).unwrap().unwrap();
            let mut row = view.rows(at..at + 1).unwrap()[0].clone();
            row.id = Some(MessageId::new());
            s.start_edit(ComposeTarget::Channel, &row, window, cx);
            let input = s.editing.as_ref().unwrap().input.clone();
            input.update(cx, |input, cx| input.set_text("a better word", cx));
            s.select_channel(lobby, cx);
        })
    });
    o.cx.run_until_parked();
    o.listed(&without_the_last(list));
    let said = o.toast();
    assert!(said.contains("a better word"), "{said}");
}

#[gpui::test]
fn undo_doesnt_say_sent_of_what_went_with_its_channel(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| room(ws, "adas-room", ChannelKind::Public, UserId::new()))
    });
    let room = list.workspaces[1].channels[1].id;
    let (message, _) = wrote(&mut o, room, "oops", true);
    o.listed(&without_the_last(list));
    let shell = o.shell.clone();
    o.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.show_toast("Sending", None, cx);
            s.undo_send(Timeline::Channel(room), message, None, cx);
        })
    });
    let answered = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let toast = shell.read(cx).toasts.showing();
            toast.is_some_and(|(said, _)| said != "Sending")
        })
    };
    assert!(run_jobs_until(&o.rt, o.cx, answered));
    let said = o.toast();
    assert!(said.contains("isn't there any more"), "{said}");
}

/// `list` without the channel on screen.
pub(crate) fn without_the_last(mut list: ListWorkspacesResponse) -> ListWorkspacesResponse {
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
fn a_channel_you_get_back_opens_again(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Private))
    });
    let plans = Some(list.workspaces[1].channels[1].id);
    o.listed(&without_the_last(list.clone()));
    assert_eq!(o.channel(), None);
    assert!(o.says("You're no longer in #plans"));
    o.listed(&list);
    assert_eq!(o.channel(), plans);
    assert!(!o.says("You're no longer in #plans"));
}

/// What you hadn't sent is only on that page, so it stays, and says how it is now.
#[gpui::test]
fn a_channel_you_get_back_keeps_what_you_hadnt_sent(cx: &mut TestAppContext) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Private))
    });
    o.cx.simulate_input("half a plan");
    o.listed(&without_the_last(list.clone()));
    o.listed(&list);
    assert!(o.says("half a plan"));
    assert!(o.says("You're in #plans again"));
    assert!(!o.says("You're no longer in #plans"));
}

/// You in "stage", a voice channel.
fn on_stage(cx: &mut TestAppContext) -> (Opened<'_>, ListWorkspacesResponse) {
    let (mut o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| ChannelDto {
            medium: ChannelMedium::Voice,
            ..channel(ws, "stage", ChannelKind::Public)
        })
    });
    let stage = list.workspaces[1].channels[1].id;
    o.client()
        .pretend_in_call(stage, Vec::new(), YourCamera::Off);
    o.hears(ClientEvent::VoiceChanged);
    (o, list)
}

/// The last channel of the list has `what` only for others.
fn limited(list: &ListWorkspacesResponse, what: ChannelUse) -> ListWorkspacesResponse {
    let mut list = list.clone();
    let channel = list.workspaces[1].channels.last_mut().expect("one");
    channel.access = not_for_you(what);
    list
}

impl Opened<'_> {
    fn client(&mut self) -> ClientHandle {
        (self.cx).update(|_, cx| self.shell.read(cx).client.clone())
    }

    fn hears(&mut self, event: ClientEvent) {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.update(cx, |s, cx| s.on_event(Some(event), cx)));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn being_shut_out_of_a_call_is_said_whichever_news_comes_first(cx: &mut TestAppContext) {
    let (mut o, list) = on_stage(cx);
    let stage = list.workspaces[1].channels[1].id;
    let told = "You were taken out of stage: only some roles may join it now.";
    let others = limited(&list, ChannelUse::Join);
    for lists_first in [true, false] {
        if lists_first {
            o.listed(&others);
            assert_ne!(o.toast(), told, "not while you're there");
        }
        o.client().pretend_left_call();
        o.hears(ClientEvent::VoiceChanged);
        if !lists_first {
            assert_ne!(o.toast(), told, "it isn't known why");
            o.listed(&others);
        }
        assert_eq!(o.toast(), told);
        o.listed(&list);
        o.client()
            .pretend_in_call(stage, Vec::new(), YourCamera::Off);
        o.hears(ClientEvent::VoiceChanged);
        let shell = o.shell.clone();
        (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.show_toast("Nothing", None, cx)));
    }
}

#[gpui::test]
fn why_you_cant_share_is_said_only_while_you_cant(cx: &mut TestAppContext) {
    let (mut o, list) = on_stage(cx);
    let refused = |o: &mut Opened<'_>| {
        let shell = o.shell.clone();
        o.cx.update(|_, cx| {
            shell.update(cx, |s, cx| {
                s.your_share.note = Some(NO_SHARE.into());
                s.your_camera.note = Some(NO_CAMERA.into());
                cx.notify();
            })
        });
    };
    let notes = |o: &mut Opened<'_>| {
        let shell = o.shell.clone();
        o.cx.update(|_, cx| {
            let s = shell.read(cx);
            (s.your_share.note.clone(), s.your_camera.note.clone())
        })
    };
    refused(&mut o);
    let others = limited(&list, ChannelUse::Share);
    o.listed(&others);
    o.hears(ClientEvent::ChannelsChanged);
    let only_some = Some("Only some roles may share here.".to_owned());
    let camera = Some(NO_CAMERA.to_owned());
    assert_eq!(notes(&mut o), (only_some, camera.clone()));
    o.listed(&list);
    o.hears(ClientEvent::ChannelsChanged);
    assert_eq!(notes(&mut o), (None, camera), "you may again");
    refused(&mut o);
    o.listed(&others);
    o.hears(ClientEvent::ChannelsChanged);
    o.client().pretend_left_call();
    o.hears(ClientEvent::VoiceChanged);
    assert_eq!(notes(&mut o), (None, None), "nor out of the call");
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
