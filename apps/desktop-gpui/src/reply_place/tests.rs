//! One Reply, and choosing where it goes, over the whole shell.

use gpui::{Focusable as _, TestAppContext};
use time::OffsetDateTime;
use yapp_domain::Role;
use yapp_protocol::http::{MessageDto, ThreadDto};

use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

/// #general with `n` messages from Ann, the last with a thread under it if
/// `with_thread`, on a server with threads unless told otherwise.
fn channel(cx: &mut TestAppContext, with_thread: bool, threads: bool) -> Opened<'_> {
    let mut home = workspace("Home", Role::Member, &["general"]);
    home.channels[0].latest_seq = seq(1);
    let ann = person("Ann");
    let mut asked: MessageDto = message(home.channels[0].id, 1, &ann, "Lunch at one?");
    asked.thread = with_thread.then(|| ThreadDto {
        root_id: asked.id,
        channel_id: asked.channel_id,
        last_seq: seq(2),
        reply_count: 2,
        last_reply_at: OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(29_000_002),
        repliers: vec![ann.clone()],
        rev: 1,
    });
    let mut o = open(cx, vec![home], vec![asked]);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_threads(threads);
        cx.notify();
    });
    o
}

/// Reply to the newest message with the key, from its row.
fn reply(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        s.go_to_rows(ComposeTarget::Channel, window, cx);
    });
    o.cx.simulate_keystrokes("r");
}

/// The choice on the reply line that's picked, and what the line says; `None` where
/// there's nothing to choose.
fn picked(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let group = (tree.with_role("RadioGroup").into_iter())
        .find(|n| n.label.as_deref() == Some("Where your reply goes"))?;
    let on = (tree.children_of(group).into_iter()).find(|n| n.toggled.as_deref() == Some("True"));
    on.and_then(|n| n.label.clone())
}

fn line(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    (tree.with_role("Status").into_iter())
        .filter_map(|n| n.label.clone())
        .find(|l| l.starts_with("Replying to"))
}

fn typed(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

/// The channel follows its newest message: closing the thread, you type on in the message box.
/// On the summary, letters would go nowhere and Space open the thread again.
#[gpui::test]
fn after_a_thread_you_type_on_in_the_message_box(cx: &mut TestAppContext) {
    for width in [1400.0, 760.0] {
        let mut o = channel(cx, true, true);
        o.bring_to_front();
        o.cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.0)));
        o.shell(|s, window, cx| {
            s.focus_composer(window, cx);
            let row = s.list.as_mut().expect("open").row(0).expect("a message");
            s.open_thread(&row, window, cx);
        });
        o.cx.run_until_parked();
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
        o.cx.simulate_input("See you there");
        o.cx.run_until_parked();
        assert_eq!(typed(&mut o), "See you there", "at {width}");
        let (closed, follows) = o.shell(|s, _, _| {
            let list = &s.list.as_ref().expect("open").state;
            (s.thread.is_none(), list.is_following_tail())
        });
        assert!(closed && follows, "{closed} {follows} at {width}");
    }
}

/// How many messages the open thread shows, if one is open.
fn in_thread(s: &crate::shell::Shell) -> Option<usize> {
    s.thread.as_ref().map(|t| t.list.len())
}

fn in_channel(s: &crate::shell::Shell) -> usize {
    s.list.as_ref().map_or(0, |l| l.len())
}

/// Side by side in a strip no wider than its words, equal shares cut the longer one off.
#[gpui::test]
fn both_places_have_room_for_their_words(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    reply(&mut o);
    let mut wide = |selector| o.cx.debug_bounds(selector).expect("drawn").size.width;
    let (here, in_thread) = (wide("reply-here"), wide("reply-in-thread"));
    assert!(in_thread > here, "{in_thread} for the longer, {here}");
}

#[gpui::test]
fn a_reply_says_where_it_goes_and_flips_without_losing_your_text(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    reply(&mut o);
    assert_eq!(picked(&mut o).as_deref(), Some("Here"));
    assert_eq!(
        line(&mut o).as_deref(),
        Some("Replying to Ann: Lunch at one?")
    );
    o.cx.simulate_input("Yes please");
    o.cx.simulate_keystrokes("cmd-shift-t");
    assert_eq!(picked(&mut o).as_deref(), Some("In a thread"));
    assert_eq!(
        line(&mut o).as_deref(),
        Some("Replying to Ann in a thread: Lunch at one?")
    );
    assert_eq!(typed(&mut o), "Yes please");
    assert_eq!(o.shell(|s, _, _| in_thread(s)), None, "nothing opened yet");
    o.cx.simulate_keystrokes("cmd-shift-t");
    assert_eq!(picked(&mut o).as_deref(), Some("Here"));
    o.cx.simulate_input("!");
    assert_eq!(typed(&mut o), "Yes please!", "the caret stayed");
}

#[gpui::test]
fn a_reply_flipped_to_the_thread_goes_there_and_the_thread_opens(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    reply(&mut o);
    o.cx.simulate_input("Yes please");
    o.cx.simulate_keystrokes("cmd-shift-t enter");
    assert!(
        o.until(|s| {
            s.refresh_thread_list();
            in_thread(s) == Some(1)
        }),
        "in the thread"
    );
    assert_eq!(o.shell(|s, _, _| in_channel(s)), 1, "not in the channel");
    assert_eq!(typed(&mut o), "");
    assert_eq!(line(&mut o), None, "answered");
    let here = o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
    assert!(here, "the caret stays in the channel");
}

#[gpui::test]
fn a_reply_said_here_stays_in_the_channel(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    reply(&mut o);
    o.cx.simulate_input("Yes please");
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| in_channel(s) == 2), "in the channel");
    assert_eq!(o.shell(|s, _, _| in_thread(s)), None);
}

#[gpui::test]
fn a_message_with_a_thread_picks_the_thread(cx: &mut TestAppContext) {
    let mut o = channel(cx, true, true);
    reply(&mut o);
    assert_eq!(picked(&mut o).as_deref(), Some("In a thread"));
}

#[gpui::test]
fn a_server_without_threads_has_nothing_to_choose(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, false);
    reply(&mut o);
    assert!(line(&mut o).is_some());
    assert_eq!(picked(&mut o), None);
}

/// Taken back, an answer meant for the thread mustn't become a message to everyone.
#[gpui::test]
fn an_answer_taken_back_is_still_for_its_thread(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    reply(&mut o);
    o.cx.simulate_input("Yes please");
    o.cx.simulate_keystrokes("cmd-shift-t enter");
    assert!(o.until(|s| s.toasts.showing().is_some()), "Undo is offered");
    o.shell(|s, window, cx| s.undo_toast(window, cx));
    assert!(
        o.until(|s| s.composer.replying_to().is_some()),
        "answering it again"
    );
    assert_eq!(typed(&mut o), "Yes please");
    assert_eq!(picked(&mut o).as_deref(), Some("In a thread"));
}

/// T still opens the thread, as it always did.
#[gpui::test]
fn t_still_opens_the_thread(cx: &mut TestAppContext) {
    let mut o = channel(cx, false, true);
    o.shell(|s, window, cx| {
        s.go_to_rows(ComposeTarget::Channel, window, cx);
    });
    o.cx.simulate_keystrokes("t");
    assert_eq!(o.shell(|s, _, _| in_thread(s)), Some(0));
}
