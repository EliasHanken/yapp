//! Voice messages through the shell, over an offline client. The microphone and speakers
//! are the pretend ones, at work in real time.

mod asking;
mod by_itself;
mod in_a_call;
mod leaving;
mod listening;
mod narrow;
mod on_its_way;
mod out_of_sight;

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_client_core::cache::Timeline;
use yapp_client_core::{ClientHandle, UndoSend};
use yapp_domain::{ChannelId, Role, Standing, WorkspaceId};
use yapp_protocol::http::MessageDto;

use super::{HELD, Stage, TICK};
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::form::testing::offline_client_with;
use crate::shell::Shell;
use crate::shell_fixture::workspace;

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    rt: tokio::runtime::Runtime,
    workspace: WorkspaceId,
    channel: ChannelId,
    /// Another one there.
    elsewhere: ChannelId,
    _dir: tempfile::TempDir,
}

/// A chat with a channel open, on a server with voice messages, connected or not.
fn open(cx: &mut TestAppContext, online: bool) -> Opened<'_> {
    open_with(cx, online, |_| Vec::new())
}

/// [`open`], with the messages `said` makes for its channel.
fn open_with(
    cx: &mut TestAppContext,
    online: bool,
    said: impl FnOnce(ChannelId) -> Vec<MessageDto>,
) -> Opened<'_> {
    let here = workspace("Acme", Role::Member, &["general", "design"]);
    let (workspace, channel, elsewhere) = (here.id, here.channels[0].id, here.channels[1].id);
    let said = said(channel);
    let (rt, client, dir) = offline_client_with(|cache| async move {
        let kept = cache.upsert_directory(vec![here], Vec::new()).await;
        kept.expect("workspaces kept");
        cache.apply_messages(said).await.expect("messages kept");
    });
    client.pretend_server_has_voice_messages(true);
    if online {
        client.pretend_online();
    }
    cx.update(|cx| {
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
        crate::confirm::bind_keys(cx);
        crate::message_row::bind_keys(cx);
        crate::tabbing::bind_keys(cx);
        crate::bind_keys(cx);
    });
    let (handle, for_shell) = (rt.handle().clone(), client.clone());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, for_shell, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.select_channel(channel, cx);
            s.focus_composer(window, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    Opened {
        shell,
        cx,
        client,
        rt,
        workspace,
        channel,
        elsewhere,
        _dir: dir,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    Nothing,
    Asking,
    Recording,
    Ready,
    Held,
    Uploading,
}

impl Opened<'_> {
    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>) -> R,
    ) -> R {
        let shell = self.shell.clone();
        let done = (self.cx).update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.cx.run_until_parked();
        done
    }

    fn now(&mut self) -> Now {
        self.update(
            |s, _, _| match s.voice_messages.now.as_ref().map(|v| &v.stage) {
                None => Now::Nothing,
                Some(Stage::Asking(_)) => Now::Asking,
                Some(Stage::Recording(_)) => Now::Recording,
                Some(Stage::Ready { .. }) => Now::Ready,
                Some(Stage::Going(going)) if going.is_uploading() => Now::Uploading,
                Some(Stage::Going(_)) => Now::Held,
            },
        )
    }

    /// Let time pass until `done`: the devices' and the server jobs' real time, and the
    /// app's own.
    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            // Far longer than any of it takes, for a busy machine.
            if start.elapsed() >= Duration::from_secs(120) {
                panic!("never: {what}. {}", self.as_it_is());
            }
            self.rt
                .block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
            self.cx.executor().advance_clock(TICK);
            self.cx.run_until_parked();
        }
    }

    /// What there is now, for a test that gives up to say.
    fn as_it_is(&mut self) -> String {
        let (now, length) = (self.now(), self.length());
        let (ending, problem, toast) = (self.is_ending(), self.problem(), self.toast());
        format!(
            "It's {now:?}, {length:?} recorded, ending: {ending}, problem: {problem:?}, \
             toast: {toast:?}"
        )
    }

    /// How much has been recorded so far; zero when nothing is being.
    fn length(&mut self) -> Duration {
        self.update(
            |s, _, _| match s.voice_messages.now.as_ref().map(|v| &v.stage) {
                Some(Stage::Recording(under_way)) => under_way.recording.length(),
                _ => Duration::ZERO,
            },
        )
    }

    fn record(&mut self) {
        self.update(|s, window, cx| s.toggle_voice_message(window, cx));
        assert_eq!(self.now(), Now::Recording);
        self.wait_until("some sound", |o| o.length() > Duration::from_millis(200));
    }

    fn recorded(&mut self) {
        self.record();
        self.update(|s, _, cx| s.stop_voice_message(cx));
        self.wait_until("the recording", |o| o.now() == Now::Ready);
    }

    /// What was asked to end, whether or not the microphone's thread has answered yet.
    fn is_ending(&mut self) -> bool {
        self.update(
            |s, _, _| match s.voice_messages.now.as_ref().map(|v| &v.stage) {
                Some(Stage::Recording(under_way)) => under_way.ending.is_some(),
                _ => false,
            },
        )
    }

    /// Delete it, if there is one, ready or still being recorded.
    fn clear(&mut self) {
        self.update(|s, window, cx| s.delete_voice_message(window, cx));
        self.wait_until("it's gone", |o| o.now() == Now::Nothing);
    }

    /// As if a microphone that hangs for good did let go.
    fn unstick(&mut self) {
        self.update(|s, _, _| s.voice_messages.microphone = Default::default());
    }

    /// What a screen reader is told as it happens.
    fn statuses(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let statuses = tree.with_role("Status").into_iter();
        statuses.filter_map(|n| n.label.clone()).collect()
    }

    fn says(&mut self, what: &str) -> bool {
        self.statuses().iter().any(|line| line.contains(what))
    }

    fn focused(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let focus = tree.focus.as_ref();
        let node = tree.nodes.iter().find(|n| Some(&n.key) == focus)?;
        node.label.clone()
    }

    fn typed(&mut self) -> String {
        self.update(|s, _, cx| s.composer.input.read(cx).text().to_owned())
    }

    fn toast(&mut self) -> Option<String> {
        self.update(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()))
    }

    fn question(&mut self) -> bool {
        self.update(|s, _, _| s.confirming.is_some())
    }

    /// What the line under the composer says about a problem.
    fn problem(&mut self) -> String {
        self.update(|s, _, _| {
            let line = s.composer_notice.as_ref();
            line.and_then(|n| n.line(Instant::now()))
                .unwrap_or_default()
        })
    }
}

#[gpui::test]
fn holding_the_button_records_until_you_let_go_and_sends_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let pressed = Instant::now();
    o.update(|s, window, cx| {
        s.record_voice_message(ComposeTarget::Channel, Some(pressed), window, cx)
    });
    o.wait_until("the microphone", |o| !o.length().is_zero());
    o.update(|s, _, cx| s.voice_button_let_go(pressed + HELD, cx));
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    // And there it stays.
    o.cx.executor().advance_clock(Duration::from_secs(60));
    assert_eq!(o.now(), Now::Ready);
}

#[gpui::test]
fn while_trying_out_a_role_the_microphone_stays_closed(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let workspace = o.workspace;
    o.client
        .try_out(workspace, Standing::built_in(Role::Member), Vec::new());
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
    let why = o.problem();
    assert!(why.contains("trying out"), "{why}");
    o.client.stop_trying_out();
    o.record();
    o.clear();
}

#[gpui::test]
fn the_button_beside_send_starts_and_a_press_records_hands_free(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let at =
        o.cx.debug_bounds("composer-voice")
            .expect("the button")
            .center();
    o.cx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(o.now(), Now::Recording, "already while it's down");
    o.cx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    o.wait_until("more than was held", |o| {
        assert_eq!(o.now(), Now::Recording, "it goes on by itself");
        o.length() > Duration::from_millis(400)
    });
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.labelled("Recording a voice message").role, "Group");
    assert_eq!(tree.labelled("Stop").role, "Button");

    // Held for longer, and let go of somewhere else entirely.
    o.update(|s, window, cx| s.delete_voice_message(window, cx));
    o.wait_until("it's gone", |o| o.now() == Now::Nothing);
    let at =
        o.cx.debug_bounds("composer-voice")
            .expect("the button")
            .center();
    o.cx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    // With nothing recorded yet, letting go would end it as too short.
    o.wait_until("the microphone", |o| !o.length().is_zero());
    std::thread::sleep(HELD);
    let elsewhere = gpui::point(gpui::px(2.0), gpui::px(2.0));
    o.cx.simulate_mouse_up(elsewhere, gpui::MouseButton::Left, gpui::Modifiers::none());
    o.wait_until("the recording", |o| o.now() == Now::Ready);
}

/// Held down, ⌘⇧R comes again and again: it starts one recording and doesn't stop it.
#[gpui::test]
fn holding_the_shortcut_down_doesnt_stop_what_it_started(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let press = |o: &mut Opened<'_>, is_held| {
        o.cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("cmd-shift-r").expect("a key"),
            is_held,
            prefer_character_input: false,
        });
    };
    press(&mut o, false);
    for _ in 0..5 {
        press(&mut o, true);
        assert!(!o.is_ending());
    }
    assert_eq!(o.now(), Now::Recording);
    press(&mut o, false);
    assert!(o.is_ending(), "pressed again");
}

/// All of it from the keyboard. Enter stops, and only a second Enter sends.
#[gpui::test]
fn it_is_recorded_and_sent_from_the_keyboard(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.cx.simulate_keystrokes("cmd-shift-r");
    assert_eq!(o.now(), Now::Recording);
    o.wait_until("some sound", |o| !o.length().is_zero());
    // Held down, the key comes again and again.
    let enter = gpui::Keystroke::parse("enter").expect("a key");
    for repeat in 0..5 {
        o.cx.simulate_event(gpui::KeyDownEvent {
            keystroke: enter.clone(),
            is_held: repeat > 0,
            prefer_character_input: false,
        });
    }
    o.cx.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    o.cx.simulate_input("listen");
    o.cx.simulate_keystrokes("enter");
    assert_eq!(o.now(), Now::Held);
    assert_eq!(o.toast().as_deref(), Some("Sending"));
}

#[gpui::test]
fn escape_stops_and_deletes_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.cx.simulate_keystrokes("escape");
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(o.now(), Now::Ready);
}

#[gpui::test]
fn deleting_can_be_undone(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.update(|s, window, cx| s.delete_voice_message(window, cx));
    o.wait_until("it's gone", |o| o.now() == Now::Nothing);
    assert_eq!(o.toast().as_deref(), Some("Voice message deleted"));
    o.update(|s, window, cx| s.undo_toast(window, cx));
    assert_eq!(o.now(), Now::Ready);
}

#[gpui::test]
fn it_plays_to_its_end_and_stops_when_sent(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.update(|s, window, cx| s.play_voice_message(window, cx));
    let playing = |o: &mut Opened<'_>| o.update(|s, _, _| s.voice_messages.is_busy());
    assert!(playing(&mut o));
    o.wait_until("its end", |o| !playing(o));
    assert_eq!(o.problem(), "");
    o.update(|s, window, cx| {
        s.play_voice_message(window, cx);
        s.submit(window, cx);
    });
    assert!(!playing(&mut o));
}

/// Undo while it's held: nothing was uploaded, and all of it is back.
#[gpui::test]
fn a_send_can_be_undone_while_it_is_held(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.cx.simulate_input("about tonight");
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!((o.now(), o.typed().as_str()), (Now::Held, ""));
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
    let mut drafts = labels.filter(|label| label.starts_with("Voice message,"));
    assert_eq!(drafts.next(), None, "out of the composer");
    o.update(|s, window, cx| s.undo_toast(window, cx));
    assert_eq!((o.now(), o.typed().as_str()), (Now::Ready, "about tonight"));
    o.cx.executor().advance_clock(Duration::from_secs(60));
    o.cx.run_until_parked();
    assert_eq!(o.now(), Now::Ready, "the hold ending changes nothing");
}

/// The upload fails: the recording is back, and can be sent again.
#[gpui::test]
fn what_could_not_be_sent_comes_back_to_try_again(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let client = o.client.clone();
    (o.rt)
        .block_on(client.set_undo_send(UndoSend::Off))
        .expect("kept");
    o.recorded();
    o.cx.simulate_input("again");
    for _ in 0..2 {
        o.update(|s, window, cx| s.submit(window, cx));
        assert_eq!(o.now(), Now::Uploading, "no Undo asked for");
        o.wait_until("the answer", |o| o.now() == Now::Ready);
        assert_eq!(o.typed(), "again");
        assert!(
            o.problem().starts_with("Voice message not sent"),
            "{}",
            o.problem()
        );
    }
}

#[gpui::test]
fn offline_it_waits_for_you_and_never_sends_itself(cx: &mut TestAppContext) {
    let mut o = open(cx, false);
    o.recorded();
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Ready);
    assert!(o.problem().starts_with("You're offline"), "{}", o.problem());
    o.client.pretend_online();
    o.cx.executor().advance_clock(Duration::from_secs(60));
    o.cx.run_until_parked();
    assert_eq!(o.now(), Now::Ready);
}

#[gpui::test]
fn going_elsewhere_stops_it_and_keeps_it_where_it_was(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    let (begun_in, elsewhere) = (o.channel, o.elsewhere);
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    let ready = |o: &mut Opened<'_>, channel| {
        o.update(|s, _, _| s.voice_message_ready(Timeline::Channel(channel)))
    };
    assert!(ready(&mut o, begun_in) && !ready(&mut o, elsewhere));
    assert!(o.problem().contains("#general"), "{}", o.problem());
}

/// There's one at a time, so recording anywhere else offers to delete it: also when it
/// can't be reached any more, its channel being gone.
#[gpui::test]
fn one_left_elsewhere_can_be_deleted_from_wherever_you_are(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    let elsewhere = o.elsewhere;
    o.update(|s, _, cx| {
        s.select_channel(elsewhere, cx);
        s.workspaces[0].channels.retain(|c| c.id == elsewhere);
        cx.notify();
    });
    let press = |o: &mut Opened<'_>| {
        o.update(|s, window, cx| s.toggle_voice_message(window, cx));
        assert_eq!(o.now(), Now::Ready, "asked first");
        assert!(o.question());
    };
    press(&mut o);
    o.cx.simulate_keystrokes("escape");
    assert_eq!((o.question(), o.now()), (false, Now::Ready));
    press(&mut o);
    o.cx.simulate_keystrokes("enter");
    assert_eq!((o.question(), o.now()), (false, Now::Nothing));
    o.record();
}

#[gpui::test]
fn it_is_not_offered_where_it_cannot_go(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.client.pretend_server_has_voice_messages(false);
    o.update(|s, window, cx| {
        assert!(!s.may_record_in(ComposeTarget::Channel));
        s.toggle_voice_message(window, cx);
        cx.notify();
    });
    assert_eq!(o.now(), Now::Nothing);
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
    let buttons: Vec<_> = labels
        .filter(|label| label.contains("oice message"))
        .collect();
    assert!(buttons.is_empty(), "{buttons:?}");
}

/// A server takes one voice message to a message and nothing beside it but text.
#[gpui::test]
fn it_goes_without_files(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let file = o._dir.path().join("notes.txt");
    std::fs::write(&file, "notes").expect("a file");
    let add = |o: &mut Opened<'_>| {
        let file = file.clone();
        o.update(|s, _, cx| s.add_files(ComposeTarget::Channel, [file], cx));
        o.wait_until("the file", |o| {
            o.update(|s, _, _| !s.composer.model().attachments().is_empty())
        });
    };
    add(&mut o);
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
    assert!(o.problem().starts_with("Files and GIFs"), "{}", o.problem());

    o.update(|s, _, _| {
        let file = file.clone();
        s.composer.model_mut().forget_files(&[file]);
    });
    o.recorded();
    add(&mut o);
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Ready, "nothing is left out in silence");
    assert!(o.problem().starts_with("Files and GIFs"), "{}", o.problem());
}
