//! An edit that is back where you left it: your keys are in the message box, and nothing you
//! do there throws away what you changed.

use gpui::TestAppContext;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{Appearance, ClientEvent};
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::{MessageDto, UserDto};

use super::asked_tests::{anns, has_keys, rooms};
use super::reached_tests::{edit, edited, in_a_thread, your_reply};
use crate::composer::ComposeTarget;
use crate::shell_fixture::{Opened, message, person, seq};
use crate::watch_and_talk::tests::watching;

/// You wrote these in the call's channel, after Ann.
fn you_said(o: &mut Opened<'_>, said: &[&str]) -> Vec<MessageDto> {
    let [lounge, _] = rooms(o);
    let you = UserDto {
        id: o.shell(|s, _, _| s.client.user_id()),
        ..person("You")
    };
    let said: Vec<_> = (2..)
        .zip(said)
        .map(|(n, body)| message(lounge, n, &you, body))
        .collect();
    let kept = o.cache.apply_messages(said.clone());
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.refresh_list();
        cx.notify();
    });
    said
}

fn row(o: &mut Opened<'_>, id: MessageId) -> MessageView {
    o.shell(|s, _, _| s.client.message(id).expect("read").expect("kept"))
}

/// Leave the call's channel, and come back to write there.
fn leave_and_return(o: &mut Opened<'_>, meanwhile: impl FnOnce(&mut Opened<'_>, ChannelId)) {
    let [lounge, general] = rooms(o);
    o.shell(|s, _, cx| s.select_channel(general, cx));
    assert_eq!(edited(o), None);
    meanwhile(o, lounge);
    o.shell(|s, window, cx| {
        s.select_channel(lounge, cx);
        s.focus_composer(window, cx);
    });
    o.cx.run_until_parked();
    assert!(has_keys(o, ComposeTarget::Channel));
}

#[gpui::test]
fn up_goes_on_with_the_edit_thats_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First", "Second"]);
    let last = row(&mut o, said[1].id);
    edit(&mut o, ComposeTarget::Channel, &last, "Second thoughts");
    leave_and_return(&mut o, |_, _| {});
    o.cx.simulate_keystrokes("up");
    o.cx.run_until_parked();
    assert!(!has_keys(&mut o, ComposeTarget::Channel), "in the edit");
    assert_eq!(edited(&mut o).as_deref(), Some("Second thoughts"));
}

/// Editing another message, the first edit waits for you to edit that one again.
#[gpui::test]
fn a_second_edit_leaves_the_first(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First", "Second"]);
    let [first, second] = [0, 1].map(|i| said[i].id).map(|id| row(&mut o, id));
    let again = |o: &mut Opened<'_>, row: &MessageView| {
        o.shell(|s, window, cx| s.start_edit(ComposeTarget::Channel, row, window, cx));
        edited(o)
    };
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    edit(&mut o, ComposeTarget::Channel, &second, "Secondly");
    assert_eq!(again(&mut o, &first).as_deref(), Some("Firstly"));
    assert_eq!(again(&mut o, &second).as_deref(), Some("Secondly"));
    // Both wait: the last you had open is back first.
    leave_and_return(&mut o, |_, _| {});
    assert_eq!(edited(&mut o).as_deref(), Some("Secondly"));
    assert_eq!(again(&mut o, &first).as_deref(), Some("Firstly"));
}

/// Your keys are in the message box: what you're doing there goes before the edit.
#[gpui::test]
fn escape_in_the_message_box_is_for_whats_in_it(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    leave_and_return(&mut o, |_, _| {});
    o.shell(|s, window, cx| {
        let ann = anns(s);
        s.start_reply(ComposeTarget::Channel, &ann, window, cx);
    });
    let replies = |o: &mut Opened<'_>| o.shell(|s, _, _| s.composer.replying_to().is_some());
    let suggests = |o: &mut Opened<'_>| o.shell(|s, _, _| s.composer.suggesting());
    o.cx.simulate_input(":smi");
    o.cx.run_until_parked();
    assert!(suggests(&mut o) && replies(&mut o));
    let left = Some("Firstly".to_owned());
    o.press("escape");
    assert_eq!((suggests(&mut o), edited(&mut o)), (false, left.clone()));
    o.press("escape");
    assert_eq!((replies(&mut o), edited(&mut o)), (false, left));
    // Nothing there any more, and you see the edit: it's its turn.
    o.press("escape");
    assert_eq!(edited(&mut o), None);
}

/// Scrolled away, what you changed stays, whatever has the keys.
#[gpui::test]
fn escape_leaves_an_edit_you_dont_see(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let bodies = ["One\nof\nmany\nmessages"; 60];
    let said = you_said(&mut o, &bodies);
    let first = row(&mut o, said[0].id);
    let scroll = |o: &mut Opened<'_>, to: usize| {
        o.shell(|s, _, cx| {
            let list = s.list.as_ref().expect("open");
            crate::list_scroll::reveal(&list.state, to);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    for in_the_edit in [false, true] {
        scroll(&mut o, 1);
        edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
        if !in_the_edit {
            o.shell(|s, window, cx| s.focus_composer(window, cx));
        }
        scroll(&mut o, 60);
        o.press("escape");
        o.press("escape");
        o.cx.run_until_parked();
        let at = format!("in the edit: {in_the_edit}");
        assert_eq!(edited(&mut o).as_deref(), Some("Firstly"), "{at}");
        // Back in sight, it goes.
        scroll(&mut o, 1);
        o.shell(|s, window, cx| {
            let input = s.editing.as_ref().expect("editing").input.clone();
            window.focus(&gpui::Focusable::focus_handle(&input, cx), cx);
        });
        o.press("escape");
        assert_eq!(edited(&mut o), None, "{at}");
    }
}

#[gpui::test]
fn a_waiting_edit_takes_the_new_theme(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let reply = your_reply(&mut o);
    edit(&mut o, ComposeTarget::Thread, &reply, "Which branch");
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    let colours = |o: &mut Opened<'_>| {
        in_a_thread(o);
        o.shell(|s, window, cx| {
            let edit = s.editing.as_ref().expect("editing");
            let its = edit.input.read(cx).drawn_in();
            let boxs = s.composer.input.read(cx).drawn_in();
            s.go_to_chat(window, cx);
            (its, boxs)
        })
    };
    let mut seen = Vec::new();
    for theme in [Appearance::Light, Appearance::Dark] {
        o.shell(|s, _, cx| s.set_theme_to(theme, cx));
        o.cx.run_until_parked();
        let (its, boxs) = colours(&mut o);
        assert_eq!(its, boxs, "{theme:?}");
        seen.push(its);
    }
    assert_ne!(seen[0], seen[1]);
}

/// Its message is gone: the edit is too, and what you had written is said.
#[gpui::test]
fn an_edit_of_a_deleted_message_isnt_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = you_said(&mut o, &["First", "Second"]);
    let [first, second] = [0, 1].map(|i| said[i].id).map(|id| row(&mut o, id));
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    edit(&mut o, ComposeTarget::Channel, &second, "A better word");
    let gone = MessageDto {
        deleted: true,
        body: String::new(),
        rev: 1,
        ..said[1].clone()
    };
    leave_and_return(&mut o, |o, _| {
        let kept = o.cache.apply_messages(vec![gone]);
        o.rt.block_on(kept).expect("kept");
    });
    assert_eq!(edited(&mut o).as_deref(), Some("Firstly"), "the other is");
    let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    let toast = toast.expect("said");
    assert!(
        toast.contains("deleted") && toast.contains("A better word"),
        "{toast}"
    );
    // It's said once.
    leave_and_return(&mut o, |o, _| {
        o.shell(|s, _, cx| s.show_toast("Nothing", None, cx));
    });
    let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert_eq!(toast.as_deref(), Some("Nothing"));
}

/// Someone deletes a message while you're writing in its edit: that's said at once, and what
/// you type on goes nowhere, not into the message box nor to the messages, whose keys pin and
/// delete.
#[gpui::test]
fn an_edit_goes_at_once_with_its_message(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let [lounge, _] = rooms(&mut o);
    let said = you_said(&mut o, &["First", "Second", "Third"]);
    let deleted = |o: &mut Opened<'_>, sent: &MessageDto| {
        let gone = MessageDto {
            deleted: true,
            body: String::new(),
            rev: 1,
            ..sent.clone()
        };
        let kept = o.cache.apply_messages(vec![gone]);
        o.rt.block_on(kept).expect("kept");
        o.shell(|s, _, cx| {
            s.show_toast("Nothing", None, cx);
            let came = ClientEvent::MessagesChanged { channel_id: lounge };
            s.on_event(Some(came), cx);
        });
        let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
        toast.expect("said")
    };
    let second = row(&mut o, said[1].id);
    edit(&mut o, ComposeTarget::Channel, &second, "A better");
    // Another's going is nothing to you.
    assert_eq!(deleted(&mut o, &said[0]), "Nothing");
    assert_eq!(edited(&mut o).as_deref(), Some("A better"));
    o.cx.simulate_input(" word");
    let toast = deleted(&mut o, &said[1]);
    assert_eq!(edited(&mut o), None);
    assert!(
        toast.contains("deleted") && toast.contains("A better word"),
        "{toast}"
    );
    let on_the_window = o.shell(|s, window, _| s.focus.is_focused(window));
    assert!(on_the_window, "the keys are on nothing that takes letters");
    o.cx.simulate_input("p");
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "");
    // Nothing changed, nothing lost: it only goes.
    let third = row(&mut o, said[2].id);
    edit(&mut o, ComposeTarget::Channel, &third, "Third");
    assert_eq!(deleted(&mut o, &said[2]), "Nothing");
    assert_eq!(edited(&mut o), None);
}

/// The same for a reply, which its thread tells of.
#[gpui::test]
fn an_edit_of_a_reply_goes_at_once_with_it(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let reply = your_reply(&mut o);
    edit(&mut o, ComposeTarget::Thread, &reply, "Which branch");
    let root = reply.thread_root.expect("a reply");
    let gone = MessageDto {
        id: reply.id.expect("sent"),
        deleted: true,
        rev: 1,
        thread_root: Some(root),
        thread_seq: Some(seq(1)),
        seq: None,
        ..message(lounge, 2, &person("You"), "")
    };
    let kept = o.cache.apply_messages(vec![gone]);
    o.rt.block_on(kept).expect("kept");
    let changed = ClientEvent::ThreadChanged {
        channel_id: lounge,
        root,
    };
    o.shell(|s, _, cx| s.on_event(Some(changed), cx));
    assert_eq!(edited(&mut o), None);
    let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert!(toast.is_some_and(|t| t.contains("Which branch")));
}
