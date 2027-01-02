use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_client_core::UndoSend;
use yapp_client_core::cache::DeliveryState;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{MessageDto, UserDto};

use super::*;
use crate::motion::frames::frame;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const WORDS: &str = "On my way";
/// The most anything here may move in one frame.
const A_STEP: f32 = 6.0;

/// #general with 40 messages in it, nobody to send to, and [`WORDS`] sent from its field. And how
/// long the sending took by the computer's clock, which the wait began by.
fn sent(cx: &mut TestAppContext, holds: UndoSend, less: bool) -> (Opened<'_>, ChannelId, Duration) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann = person("Ann");
    let said = (1..=40).map(|nth| message(channel, nth, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], said.collect());
    o.cx.update(|_, cx| cx.set_reduce_motion(less));
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.bring_to_front();
    let client = o.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        s.client.clone()
    });
    (o.rt.block_on(client.set_undo_send(holds))).expect("kept");
    goes_on(&mut o, Duration::from_secs(1));
    let began = Instant::now();
    o.cx.simulate_input(WORDS);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    (o, channel, began.elapsed())
}

fn goes_on(o: &mut Opened<'_>, time: Duration) {
    for _ in 0..time.as_millis() / 16 {
        frame(o.cx);
    }
}

fn words(o: &mut Opened<'_>) -> Bounds<Pixels> {
    o.cx.debug_bounds("text-40").expect("drawn")
}

fn line(o: &mut Opened<'_>) -> Option<Bounds<Pixels>> {
    let id = o.shell(|s, _, _| {
        let row = s.list.as_mut().and_then(|list| list.row(40));
        row.expect("there").local_id
    });
    let name: &'static str = Box::leak(format!("sending-{id}").into_boxed_str());
    o.cx.debug_bounds(name)
}

fn is_heard(o: &mut Opened<'_>) -> bool {
    let tree = crate::a11y_tree::tree(o.cx);
    tree.times_said(&format!("{WORDS}, sending")) == 1
}

/// Goes on until the words are somewhere else and stay there, softly. How far up they went.
fn they_move(o: &mut Opened<'_>, within: Duration) -> f32 {
    let (from, mut last) = (words(o), words(o));
    for _ in 0..within.as_millis() / 16 {
        frame(o.cx);
        let now = words(o);
        let step = f32::from(now.top() - last.top()).abs();
        assert!(step < A_STEP, "{step} at once");
        last = now;
    }
    f32::from(from.top() - last.top())
}

#[gpui::test]
fn while_it_can_be_taken_back_its_row_stays_where_it_landed(cx: &mut TestAppContext) {
    let (mut o, _, took) = sent(cx, UndoSend::Seconds5, false);
    goes_on(&mut o, Duration::from_millis(1500));
    let lies = words(&mut o);
    let rest = Duration::from_millis(3400).saturating_sub(took);
    for nth in 0..rest.as_millis() / 16 {
        frame(o.cx);
        assert_eq!(words(&mut o), lies, "frame {nth}");
    }
    assert!(line(&mut o).is_none() && !is_heard(&mut o));
    // Nobody took it: now it says so, and makes room for that softly.
    let up = they_move(&mut o, Duration::from_millis(1500));
    assert!(up > 15.0, "{up}");
    assert!(line(&mut o).is_some() && is_heard(&mut o));
}

#[gpui::test]
fn once_its_sent_the_line_goes_softly(cx: &mut TestAppContext) {
    let (mut o, channel, _) = sent(cx, UndoSend::Seconds5, false);
    goes_on(&mut o, Duration::from_secs(7));
    assert!(line(&mut o).is_some());
    let queued = o.cache.next_outbox(i64::MAX).expect("read");
    let me = o.shell(|s, _, _| s.client.user_id());
    let me = UserDto {
        id: me,
        ..person("Ida")
    };
    let arrived = MessageDto {
        client_message_id: queued[0].client_message_id,
        ..message(channel, 41, &me, WORDS)
    };
    let lies = words(&mut o);
    o.rt.block_on(o.cache.apply_messages(vec![arrived]))
        .expect("kept");
    o.shell(|s, _, cx| {
        let came = yapp_client_core::ClientEvent::MessagesChanged {
            channel_id: channel,
        };
        s.on_event(Some(came), cx);
    });
    assert!(o.until(|s| {
        let row = s.list.as_mut().and_then(|list| list.row(40));
        row.is_some_and(|row| row.state == DeliveryState::Sent)
    }));
    let begun = f32::from(words(&mut o).top() - lies.top());
    assert!(begun.abs() < A_STEP, "{begun} at once");
    assert!(!is_heard(&mut o));
    let down = begun - they_move(&mut o, Duration::from_secs(1));
    assert!(down > 15.0, "{down}");
    assert!(line(&mut o).is_none());
    assert!(o.shell(|s, _, _| s.still_sending.0.is_empty()));
}

#[gpui::test]
fn taken_back_in_time_nothing_is_said_of_it(cx: &mut TestAppContext) {
    let (mut o, ..) = sent(cx, UndoSend::Seconds5, false);
    goes_on(&mut o, Duration::from_secs(2));
    o.cx.simulate_keystrokes("secondary-z");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 40)));
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, WORDS);
    goes_on(&mut o, Duration::from_secs(6));
    let tree = crate::a11y_tree::tree(o.cx);
    assert!(!tree.nodes.iter().any(|node| {
        let label = node.label.as_deref().unwrap_or_default();
        label.ends_with(", sending")
    }));
}

/// Without Undo Send it's late after half a second, as without a connection here.
#[gpui::test]
fn one_that_isnt_held_says_it_soon(cx: &mut TestAppContext) {
    let (mut o, ..) = sent(cx, UndoSend::Off, false);
    goes_on(&mut o, Duration::from_millis(1500));
    assert!(line(&mut o).is_some() && is_heard(&mut o));
}

#[gpui::test]
fn with_less_motion_the_line_is_there_at_once(cx: &mut TestAppContext) {
    let (mut o, ..) = sent(cx, UndoSend::Off, true);
    let lies = words(&mut o);
    let mut places = vec![lies.top()];
    for _ in 0..60 {
        frame(o.cx);
        places.push(words(&mut o).top());
    }
    places.dedup();
    assert!(places.len() <= 2, "{places:?}");
    assert!(line(&mut o).is_some());
}

/// A channel that's opened while one in it waits: it stands there, and says the same.
#[gpui::test]
fn what_was_late_before_says_so_from_the_first_frame(cx: &mut TestAppContext) {
    let (mut o, ..) = sent(cx, UndoSend::Off, false);
    let row = o.shell(|s, _, _| s.list.as_mut().and_then(|list| list.row(40)));
    let row = row.expect("there");
    let (sent, now) = (row.created_at_ms, Instant::now());
    let first = |row: &MessageView, now_ms| StillSending::default().look(row, now_ms, now, false);
    let (look, again) = first(&row, sent + GRACE_MS);
    let there = Look {
        says: true,
        line: 1.0,
        grey: 1.0,
        moves: false,
    };
    assert_eq!((look, again), (there, None));
    // Held, it isn't late before that's over.
    let held = MessageView {
        held_until_ms: Some(sent + 5000),
        ..row
    };
    let (look, again) = first(&held, sent + 3000);
    assert_eq!(
        (look, again),
        (Look::default(), Some(Duration::from_millis(2500)))
    );
}
