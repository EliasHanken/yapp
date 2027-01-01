//! An edit that is back where you left it: your keys are in the message box, and nothing you
//! do there throws away what you changed.

use std::time::Duration;

use gpui::{EntityInputHandler as _, TestAppContext, point, px, size};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_client_core::call::ChatPlace;
use yapp_client_core::{Appearance, ClientEvent, KnownSounds};
use yapp_domain::{AttachmentId, ChannelId, MessageId};
use yapp_protocol::http::{MessageDto, UserDto};

use super::asked_tests::{anns, has_keys, rooms};
use super::reached_tests::{edit, edited, in_a_thread, your_reply};
use super::shell_tests::put;
use crate::a11y_tree::tree;
use crate::composer::ComposeTarget;
use crate::edit_gif::tests::gif;
use crate::edit_lost::NOT_SENT;
use crate::emoji_picker::EmojiTarget;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, composing, message, person, seq};
use crate::watch_and_talk::tests::{press, watching};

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

/// Someone deletes `sent`, and this device is told.
fn deleted(o: &mut Opened<'_>, sent: &MessageDto) {
    let gone = MessageDto {
        deleted: true,
        body: String::new(),
        rev: 1,
        ..sent.clone()
    };
    let kept = o.cache.apply_messages(vec![gone]);
    o.rt.block_on(kept).expect("kept");
    let channel_id = sent.channel_id;
    let came = match sent.thread_root {
        Some(root) => ClientEvent::ThreadChanged { channel_id, root },
        None => ClientEvent::MessagesChanged { channel_id },
    };
    o.shell(|s, _, cx| s.on_event(Some(came), cx));
    o.cx.run_until_parked();
}

/// What's said of an edit whose message was deleted.
fn note(o: &mut Opened<'_>) -> Option<String> {
    let tree = tree(o.cx);
    let said = tree.with_role("Status").into_iter();
    said.filter_map(|n| n.label.clone())
        .find(|l| l.contains("deleted"))
}

/// What's written in `target`'s message box.
fn written(o: &mut Opened<'_>, target: ComposeTarget) -> String {
    o.shell(|s, _, cx| {
        let composer = s.composer(target).expect("open");
        composer.input.read(cx).text().to_owned()
    })
}

fn on_the_window(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, _| s.focus.is_focused(window))
}

fn copied(o: &mut Opened<'_>) -> Option<String> {
    let clip = o.cx.update(|_, cx| cx.read_from_clipboard());
    clip.and_then(|c| c.text())
}

/// The keys go on with Tab until they're on `label`.
fn tab_to(o: &mut Opened<'_>, label: &str) {
    for _ in 0..80 {
        o.press("tab");
        let tree = tree(o.cx);
        let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
        if on.any(|n| n.label.as_deref() == Some(label)) {
            return;
        }
    }
    panic!("Tab never gets to {label}");
}

/// Longer than any note shows.
fn long() -> String {
    let lines: Vec<_> = (0..60).map(|n| format!("Line {n} of many")).collect();
    lines.join("\n")
}

/// Someone deletes the message while you're writing in its edit: all you wrote is in the
/// message box, which was empty. What you type on goes nowhere, not into the box, where Enter
/// would send it to everybody, nor to the messages, whose keys pin and delete.
#[gpui::test]
fn an_edit_goes_at_once_with_its_message(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First", "Second", "Third"]);
    let second = row(&mut o, said[1].id);
    edit(&mut o, ComposeTarget::Channel, &second, &long());
    // Another's going is nothing to you.
    deleted(&mut o, &said[0]);
    assert_eq!((edited(&mut o), note(&mut o)), (Some(long()), None));
    deleted(&mut o, &said[1]);
    assert_eq!(edited(&mut o), None);
    assert_eq!(written(&mut o, ComposeTarget::Channel), long());
    let says = note(&mut o).expect("said");
    assert!(
        says.contains("in the message box") && says.contains("not sent"),
        "{says}"
    );
    assert!(on_the_window(&mut o), "on nothing that takes letters");
    o.cx.simulate_input("p s");
    o.press("enter");
    o.press("backspace");
    assert_eq!(
        written(&mut o, ComposeTarget::Channel),
        long(),
        "not sent, nor added to"
    );
    assert!(o.shell(|s, _, _| s.confirming.is_none()));
    assert_eq!(copied(&mut o), None);
}

/// Nothing changed, nothing lost: it only goes.
#[gpui::test]
fn an_unchanged_edit_goes_without_a_word(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "First");
    deleted(&mut o, &said[0]);
    assert_eq!((edited(&mut o), note(&mut o)), (None, None));
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
}

/// You're back in the message box, about to write: the text comes in, and the keys leave.
#[gpui::test]
fn an_enter_in_the_empty_box_doesnt_send_what_an_edit_had(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    deleted(&mut o, &said[0]);
    o.press("enter");
    assert_eq!(written(&mut o, ComposeTarget::Channel), "Firstly");
    assert!(on_the_window(&mut o));
}

/// The GIFs or a dialog opened from the edit give the keys to the message box as they close.
#[gpui::test]
fn nor_does_one_after_what_was_open_over_it(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    o.shell(|s, window, cx| {
        s.fixture = false;
        s.open_emoji_picker(EmojiTarget::Edit, window, cx);
        s.fixture = true;
    });
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.has_modal()));
    deleted(&mut o, &said[0]);
    assert!(o.shell(|s, _, _| s.has_modal()), "it's not pulled away");
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()));
    o.press("enter");
    assert_eq!(written(&mut o, ComposeTarget::Channel), "Firstly");
    assert!(on_the_window(&mut o));
}

/// Something is in the message box already: that stays as it is, and the note has all you
/// wrote to copy until you answer it.
#[gpui::test]
fn beside_a_draft_what_an_edit_had_is_there_to_copy(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First", "Second"]);
    let [first, second] = [0, 1].map(|i| said[i].id).map(|id| row(&mut o, id));
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input("A draft");
    edit(&mut o, ComposeTarget::Channel, &first, &long());
    deleted(&mut o, &said[0]);
    let says = note(&mut o).expect("said");
    assert!(says.contains("Line 0 of many"), "{says}");
    assert!(on_the_window(&mut o));
    // A toast has gone by then, and no other takes its place.
    o.cx.executor().advance_clock(Duration::from_secs(600));
    o.shell(|s, _, cx| s.show_toast("Nothing", None, cx));
    assert_eq!(note(&mut o), Some(says));
    assert_eq!(copied(&mut o), None, "not unasked");
    // Another one's text comes to it.
    edit(&mut o, ComposeTarget::Channel, &second, "Secondly");
    deleted(&mut o, &said[1]);
    tab_to(&mut o, "Copy");
    o.press("enter");
    assert_eq!(copied(&mut o), Some(format!("{}\n\nSecondly", long())));
    assert_eq!(note(&mut o), None);
    assert_eq!(written(&mut o, ComposeTarget::Channel), "A draft");
}

/// It can be closed too, and a reply about to be written isn't an empty box.
#[gpui::test]
fn a_reply_isnt_given_what_an_edit_had(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    o.shell(|s, window, cx| {
        let ann = anns(s);
        s.start_reply(ComposeTarget::Channel, &ann, window, cx);
    });
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    deleted(&mut o, &said[0]);
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
    assert!(note(&mut o).is_some_and(|n| n.contains("Firstly")));
    tab_to(&mut o, "Close");
    o.press("enter");
    assert_eq!((note(&mut o), copied(&mut o)), (None, None));
}

/// Where you may not write there's no message box to put it in.
#[gpui::test]
fn timed_out_what_an_edit_had_is_there_to_copy(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    o.shell(|s, _, _| {
        let (home, here) = (s.workspaces[0].id, s.channel.expect("open"));
        s.client.pretend_timed_out(home, here);
    });
    deleted(&mut o, &said[0]);
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
    tab_to(&mut o, "Copy");
    o.press("enter");
    assert_eq!(copied(&mut o).as_deref(), Some("Firstly"));
}

/// A GIF and files can't be put anywhere: that they're gone is said in words.
#[gpui::test]
fn the_gif_and_files_of_an_edit_are_said_to_be_gone(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = you_said(&mut o, &["First", "Second"]);
    let [first, second] = [0, 1].map(|i| said[i].id).map(|id| row(&mut o, id));
    edit(&mut o, ComposeTarget::Channel, &first, "First");
    o.shell(|s, _, _| {
        let edit = s.editing.as_mut().expect("editing");
        edit.gif.replace(gif("wave"), None);
        edit.removed.push(AttachmentId::new());
    });
    deleted(&mut o, &said[0]);
    let says = note(&mut o).expect("said");
    assert!(says.contains("the GIF you picked and its files"), "{says}");
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
    // With words changed too, both are said.
    edit(&mut o, ComposeTarget::Channel, &second, "Secondly");
    o.shell(|s, _, _| {
        let edit = s.editing.as_mut().expect("editing");
        edit.gif.replace(gif("wave"), None);
    });
    deleted(&mut o, &said[1]);
    let says = note(&mut o).expect("said");
    assert!(
        says.contains("in the message box") && says.contains("the GIF you picked"),
        "{says}"
    );
}

/// The keys are on one of the edit's buttons: that's the edit as much as its text.
#[gpui::test]
fn the_keys_on_an_edits_buttons_go_with_it_too(cx: &mut TestAppContext) {
    let buttons = [
        "Add or swap the GIF",
        "Emoji",
        "cancel",
        "save",
        "Swap GIF",
        "Remove GIF",
    ];
    for button in buttons {
        let mut o = watching(cx, 1200.0);
        o.bring_to_front();
        let said = you_said(&mut o, &["First"]);
        let first = row(&mut o, said[0].id);
        edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
        o.shell(|s, _, cx| {
            let edit = s.editing.as_mut().expect("editing");
            edit.gif.replace(gif("wave"), None);
            cx.notify();
        });
        tab_to(&mut o, button);
        deleted(&mut o, &said[0]);
        assert!(on_the_window(&mut o), "{button}");
        o.press("enter");
        assert_eq!(
            written(&mut o, ComposeTarget::Channel),
            "Firstly",
            "{button}"
        );
    }
}

/// A button of the edit that's gone once it's pressed leaves the keys in the edit, not on the
/// messages.
#[gpui::test]
fn a_button_that_goes_gives_the_keys_to_its_edit(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let said = you_said(&mut o, &["First"]);
    let first = row(&mut o, said[0].id);
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    o.shell(|s, _, cx| {
        let edit = s.editing.as_mut().expect("editing");
        edit.gif.replace(gif("wave"), None);
        cx.notify();
    });
    tab_to(&mut o, "Remove GIF");
    o.press("enter");
    o.cx.run_until_parked();
    o.cx.simulate_input("p");
    assert_eq!(edited(&mut o).as_deref(), Some("Firstlyp"));
}

/// The same for a reply, which its thread tells of: it's in the thread's box.
#[gpui::test]
fn an_edit_of_a_reply_goes_at_once_with_it(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let [lounge, _] = rooms(&mut o);
    let reply = your_reply(&mut o);
    let sent = MessageDto {
        id: reply.id.expect("sent"),
        thread_root: reply.thread_root,
        thread_seq: Some(seq(1)),
        seq: None,
        ..message(lounge, 2, &person("You"), "Which one")
    };
    // `your_reply` wrote "Yes" there.
    let thread = |o: &mut Opened<'_>| written(o, ComposeTarget::Thread);
    assert_eq!(thread(&mut o), "Yes");
    o.shell(|s, _, cx| {
        let input = s.composer(ComposeTarget::Thread).expect("open");
        (input.input.clone()).update(cx, |input, cx| input.set_text("", cx));
    });
    o.cx.run_until_parked();
    edit(&mut o, ComposeTarget::Thread, &reply, "Which branch");
    deleted(&mut o, &sent);
    assert_eq!(edited(&mut o), None);
    assert!(note(&mut o).is_some_and(|n| n.contains("in the thread's message box")));
    o.press("enter");
    assert_eq!(thread(&mut o), "Which branch");
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
    assert!(on_the_window(&mut o));
}

/// Its message went while you were elsewhere: the edit isn't back, and what you had written is
/// in the message box, where no Enter sends it before you go there yourself.
#[gpui::test]
fn an_edit_of_a_deleted_message_isnt_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let [lounge, general] = rooms(&mut o);
    let said = you_said(&mut o, &["First", "Second"]);
    let [first, second] = [0, 1].map(|i| said[i].id).map(|id| row(&mut o, id));
    let back = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            s.select_channel(lounge, cx);
            s.focus_composer(window, cx);
        });
        o.cx.run_until_parked();
    };
    edit(&mut o, ComposeTarget::Channel, &first, "Firstly");
    edit(&mut o, ComposeTarget::Channel, &second, &long());
    o.shell(|s, _, cx| s.select_channel(general, cx));
    deleted(&mut o, &said[1]);
    assert_eq!(note(&mut o), None, "not before you're back");
    back(&mut o);
    assert_eq!(edited(&mut o).as_deref(), Some("Firstly"), "the other is");
    assert!(note(&mut o).is_some_and(|n| n.contains("in the message box")));
    o.press("enter");
    assert_eq!(written(&mut o, ComposeTarget::Channel), long());
    // It's said once, and kept as any draft is.
    o.shell(|s, _, cx| {
        s.show_toast("Nothing", None, cx);
        s.select_channel(general, cx);
    });
    assert_eq!(written(&mut o, ComposeTarget::Channel), "");
    back(&mut o);
    assert_eq!(note(&mut o), None);
    assert_eq!(written(&mut o, ComposeTarget::Channel), long());
    assert!(has_keys(&mut o, ComposeTarget::Channel), "as ever");
    // The other's has no room there now.
    o.shell(|s, _, cx| s.select_channel(general, cx));
    deleted(&mut o, &said[0]);
    back(&mut o);
    assert_eq!(written(&mut o, ComposeTarget::Channel), long());
    assert!(note(&mut o).is_some_and(|n| n.contains("Firstly")));
    assert!(has_keys(&mut o, ComposeTarget::Channel));
}

/// Your edit of "First", with the keys in the empty message box.
fn an_edit_beside_the_box(o: &mut Opened<'_>) -> MessageDto {
    o.bring_to_front();
    let said = you_said(o, &["First"]).remove(0);
    let first = row(o, said.id);
    edit(o, ComposeTarget::Channel, &first, "Firstly");
    o.shell(|s, window, cx| {
        s.client.pretend_server_has(true, true);
        s.focus_composer(window, cx);
    });
    o.cx.run_until_parked();
    said
}

/// The message box with what an edit had is in sight for the first time, by `way`: Enter
/// doesn't send it, and once you go there yourself you write on in it.
fn no_enter_sends_it(o: &mut Opened<'_>, way: &str) {
    o.cx.run_until_parked();
    assert_eq!(written(o, ComposeTarget::Channel), "Firstly", "{way}");
    o.press("enter");
    assert_eq!(written(o, ComposeTarget::Channel), "Firstly", "{way}: sent");
    assert!(on_the_window(o), "{way}");
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.run_until_parked();
    assert!(has_keys(o, ComposeTarget::Channel), "{way}: once");
}

#[gpui::test]
fn no_enter_sends_what_came_under_a_page(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, _] = rooms(&mut o);
    o.shell(|s, window, cx| s.open_requests(window, cx));
    o.cx.run_until_parked();
    deleted(&mut o, &said);
    assert!(o.shell(|s, _, _| s.page_open()));
    o.shell(|s, window, cx| {
        s.select_channel(lounge, cx);
        s.focus_composer(window, cx);
    });
    no_enter_sends_it(&mut o, "a page");
}

/// ⇧⌘J's list, and the menus of the message box, give it the keys as they close.
#[gpui::test]
fn no_enter_sends_what_came_under_a_list(cx: &mut TestAppContext) {
    for list in ["cmd-shift-j", "composer-add", "composer-format"] {
        let mut o = watching(cx, 1200.0);
        let said = an_edit_beside_the_box(&mut o);
        let is_open = |o: &mut Opened<'_>| {
            o.shell(|s, _, _| {
                s.actions.is_some() || s.add_menu.is_open() || s.format_menu.is_open()
            })
        };
        match list {
            "cmd-shift-j" => o.press(list),
            button => {
                let at = o.cx.debug_bounds(button).expect("a button").center();
                press(&mut o, at, 1);
            }
        }
        o.cx.run_until_parked();
        assert!(is_open(&mut o), "{list}");
        deleted(&mut o, &said);
        assert!(is_open(&mut o), "{list} stays");
        o.press("escape");
        assert!(!is_open(&mut o), "{list}");
        no_enter_sends_it(&mut o, list);
    }
}

/// The call's large picture has the chat's room as the message goes.
#[gpui::test]
fn no_enter_sends_what_came_behind_a_large_tile(cx: &mut TestAppContext) {
    type Goes = fn(&mut Opened<'_>);
    let away: Goes = |o| put(o, ChatPlace::Away);
    let alone: Goes = |o| o.shell(|s, _, cx| s.toggle_only_picture(cx));
    let ways: [(&str, Goes, Goes); 3] = [
        ("Escape", alone, |o| o.press("escape")),
        ("beside it again", away, |o| put(o, ChatPlace::Beside)),
        ("the chat", away, |o| {
            o.shell(|s, window, cx| s.go_to_chat(window, cx))
        }),
    ];
    for (way, hide, back) in ways {
        let mut o = watching(cx, 1200.0);
        let said = an_edit_beside_the_box(&mut o);
        hide(&mut o);
        assert!(!o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        deleted(&mut o, &said);
        back(&mut o);
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        no_enter_sends_it(&mut o, way);
    }
}

/// You're in another channel before the box was ever in sight: it's so when you're back too.
#[gpui::test]
fn no_enter_sends_it_however_late_you_see_it(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, general] = rooms(&mut o);
    o.shell(|s, window, cx| s.open_requests(window, cx));
    o.cx.run_until_parked();
    deleted(&mut o, &said);
    for channel in [general, lounge] {
        o.shell(|s, window, cx| {
            s.select_channel(channel, cx);
            s.focus_composer(window, cx);
        });
        o.cx.run_until_parked();
        assert_eq!(
            has_keys(&mut o, ComposeTarget::Channel),
            channel == general,
            "only the box with it"
        );
    }
    no_enter_sends_it(&mut o, "back");
}

/// YAPP quits while the notice still has what found no room: it's in that chat's draft next
/// time.
#[gpui::test]
fn what_waits_to_be_copied_outlives_the_app(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, general] = rooms(&mut o);
    o.cx.simulate_input("A draft");
    deleted(&mut o, &said);
    assert!(note(&mut o).is_some_and(|n| n.contains("Firstly")));
    o.shell(|s, _, cx| s.select_channel(general, cx));
    let client = o.shell(|s, _, _| s.client.clone());
    TestAppContext::update(o.cx, |cx| cx.shutdown());
    let kept = || client.draft(Timeline::Channel(lounge)).expect("read");
    for _ in 0..200 {
        if kept().contains("Firstly") {
            break;
        }
        o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
    }
    assert_eq!(kept(), "Firstly\nA draft");
}

/// The restart an update asked for may not happen: then it's in the message box, once, and no
/// Enter sends it.
#[gpui::test]
fn a_restart_that_isnt_leaves_it_in_the_message_box(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    o.cx.simulate_input("A draft");
    deleted(&mut o, &said);
    o.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        s.keep_drafts_now(cx);
        s.keep_drafts_now(cx);
        cx.notify();
    });
    o.cx.run_until_parked();
    let both = "Firstly\nA draft";
    assert_eq!(written(&mut o, ComposeTarget::Channel), both);
    assert_eq!(note(&mut o), None);
    o.press("enter");
    assert_eq!(written(&mut o, ComposeTarget::Channel), both);
}

/// `open` is open beside the message box as the words come into it, and gives it the keys as
/// it's closed: no Enter sends them then either.
fn no_enter_sends_what_came_beside(
    cx: &mut TestAppContext,
    open: impl FnOnce(&mut Opened<'_>),
    is_open: fn(&Shell) -> bool,
    close: impl FnOnce(&mut Opened<'_>),
) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    open(&mut o);
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| is_open(s)));
    deleted(&mut o, &said);
    assert!(o.shell(|s, _, _| is_open(s)), "it stays");
    close(&mut o);
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| is_open(s)));
    no_enter_sends_it(&mut o, "closed");
}

fn your_card(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| s.write_status(window, cx));
}

fn the_sounds(o: &mut Opened<'_>) {
    let [lounge, _] = rooms(o);
    o.shell(|s, _, _| {
        let home = s.workspaces[0].id;
        s.client.pretend_server_has_soundboard(true);
        let none = KnownSounds::Known(Vec::new().into());
        s.client.pretend_call_sounds(home, &[lounge], none);
    });
    o.press("cmd-shift-p");
}

#[gpui::test]
fn no_enter_sends_what_came_beside_a_profile_card(cx: &mut TestAppContext) {
    no_enter_sends_what_came_beside(
        cx,
        your_card,
        |s| s.profile_card.is_open(),
        |o| {
            // What you say you're up to first, then the card.
            o.press("escape");
            o.press("escape");
        },
    );
}

#[gpui::test]
fn no_enter_sends_what_came_beside_the_sounds(cx: &mut TestAppContext) {
    no_enter_sends_what_came_beside(cx, the_sounds, Shell::sounds_open, |o| o.press("escape"));
}

#[gpui::test]
fn no_enter_sends_what_came_beside_a_menu(cx: &mut TestAppContext) {
    let open = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            // As a right-click beside the picture does.
            (s.chat_place_menu).open_at((), point(px(600.0), px(300.0)), window, cx);
            cx.notify();
        })
    };
    let is_open = |s: &Shell| s.chat_place_menu.target().is_some();
    no_enter_sends_what_came_beside(cx, open, is_open, |o| o.press("escape"));
}

/// The keys are in the thread's box, which goes.
#[gpui::test]
fn no_enter_sends_what_came_beside_a_thread(cx: &mut TestAppContext) {
    let open = |o: &mut Opened<'_>| {
        o.cx.simulate_resize(size(px(1900.0), px(800.0)));
        o.shell(|s, window, cx| {
            // The stage has its tiles, and the thread room beside the chat.
            s.close_large(cx);
            let ann = anns(s);
            s.open_thread(&ann, window, cx);
        });
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.chat_in_sight()));
    };
    let close = |o: &mut Opened<'_>| o.shell(|s, window, cx| s.close_thread(window, cx));
    no_enter_sends_what_came_beside(cx, open, |s| s.thread.is_some(), close);
}

/// The click that closes what's beside the message box is into its text: that's you going
/// there. One on anything else isn't.
#[gpui::test]
fn a_click_into_the_box_is_your_own(cx: &mut TestAppContext) {
    type Opens = fn(&mut Opened<'_>);
    type IsOpen = fn(&Shell) -> bool;
    let ways: [(&str, Opens, IsOpen); 2] = [
        ("a card", your_card, |s| s.profile_card.is_open()),
        ("the sounds", the_sounds, Shell::sounds_open),
    ];
    for (what, open, is_open) in ways {
        for into_the_box in [true, false] {
            let mut o = watching(cx, 1200.0);
            let said = an_edit_beside_the_box(&mut o);
            open(&mut o);
            o.cx.run_until_parked();
            deleted(&mut o, &said);
            assert!(o.shell(|s, _, _| is_open(s)), "{what}");
            let frame = o.cx.debug_bounds("composer-box").expect("drawn");
            let at = match into_the_box {
                true => point(frame.center().x, frame.top() + px(24.0)),
                // On the messages.
                false => point(frame.center().x, frame.top() - px(60.0)),
            };
            press(&mut o, at, 1);
            assert!(!o.shell(|s, _, _| is_open(s)), "{what}");
            if !into_the_box {
                o.press("enter");
                let left = written(&mut o, ComposeTarget::Channel);
                assert_eq!(left, "Firstly", "{what}: sent");
                assert!(!has_keys(&mut o, ComposeTarget::Channel), "{what}");
                continue;
            }
            assert!(has_keys(&mut o, ComposeTarget::Channel), "{what}");
            o.cx.simulate_input("!");
            assert!(
                written(&mut o, ComposeTarget::Channel).contains('!'),
                "{what}"
            );
        }
    }
}

/// Once you went into the box yourself, what closes beside it leaves the keys there.
#[gpui::test]
fn what_closes_later_leaves_your_keys_in_the_box(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    deleted(&mut o, &said);
    assert!(on_the_window(&mut o));
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.run_until_parked();
    assert!(has_keys(&mut o, ComposeTarget::Channel));
    o.cx.simulate_input(" and more");
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.watching_large()));
    assert!(has_keys(&mut o, ComposeTarget::Channel));
    o.press("cmd-shift-j");
    o.press("escape");
    assert!(has_keys(&mut o, ComposeTarget::Channel));
}

/// An input method is in the middle of a word as YAPP quits: the box can't be changed then,
/// but the draft next time has both.
#[gpui::test]
fn what_waits_outlives_the_app_while_you_compose(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, _] = rooms(&mut o);
    o.cx.simulate_input("A draft");
    deleted(&mut o, &said);
    composing(&o.shell, o.cx);
    let client = o.shell(|s, _, _| s.client.clone());
    TestAppContext::update(o.cx, |cx| cx.shutdown());
    let kept = || client.draft(Timeline::Channel(lounge)).expect("read");
    for _ in 0..200 {
        if kept().contains("Firstly") {
            break;
        }
        o.rt.block_on(async { tokio::time::sleep(Duration::from_millis(10)).await });
    }
    assert_eq!(kept(), "Firstly\nA draftni");
}

/// It doesn't close after all: what isn't in the message box is still there to copy, and goes
/// in once the word is written.
#[gpui::test]
fn a_restart_that_isnt_keeps_the_notice_while_you_compose(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, _] = rooms(&mut o);
    o.cx.simulate_input("A draft");
    deleted(&mut o, &said);
    composing(&o.shell, o.cx);
    let both = "Firstly\nA draftni";
    for _ in 0..2 {
        o.shell(|s, _, cx| s.keep_drafts_now(cx));
        o.cx.run_until_parked();
        assert!(note(&mut o).is_some_and(|n| n.contains("Firstly")));
        assert_eq!(written(&mut o, ComposeTarget::Channel), "A draftni");
        let draft = o.shell(|s, _, _| s.drafts.get(&s.client, Timeline::Channel(lounge)));
        assert_eq!(draft, both, "once");
    }
    let input = o.shell(|s, _, _| s.composer.input.clone());
    (o.cx).update(|window, cx| input.update(cx, |i, cx| i.unmark_text(window, cx)));
    o.shell(|s, _, cx| s.keep_drafts_now(cx));
    o.cx.run_until_parked();
    assert_eq!(note(&mut o), None);
    assert_eq!(written(&mut o, ComposeTarget::Channel), both);
}

/// What wasn't sent joins what an edit had: the notice says what happened to each, once, and
/// both are in the draft next time.
#[gpui::test]
fn what_wasnt_sent_waits_with_what_an_edit_had(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let said = an_edit_beside_the_box(&mut o);
    let [lounge, _] = rooms(&mut o);
    let place = Timeline::Channel(lounge);
    composing(&o.shell, o.cx);
    deleted(&mut o, &said);
    for text in ["lunch?", "at noon"] {
        let back = o.shell(|s, _, cx| s.put_back_unsent(place, text, NOT_SENT, cx));
        assert!(!back);
    }
    let why =
        "The message you were editing was deleted. Not sent, and not back in the message box.";
    let wrote = "You had written: “Firstly lunch? at noon”";
    assert_eq!(note(&mut o), Some(format!("{why} {wrote}")));
    o.shell(|s, _, cx| s.keep_drafts_now(cx));
    let draft = o.shell(|s, _, _| s.drafts.get(&s.client, place));
    assert_eq!(draft, "Firstly\nlunch?\nat noon\nni");
}
