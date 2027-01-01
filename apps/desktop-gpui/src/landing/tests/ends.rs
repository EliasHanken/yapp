//! A flight that ends otherwise than in peace: taken back, refused, covered, or left for another
//! channel.
//! And the note with Undo, which stands where the words fly.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::TestAppContext;
use yapp_client_core::composer::Attachment;
use yapp_domain::Role;
use yapp_protocol::http::UserDto;

use super::{chat, field, lands, rests, rows, says, says_its_sending, words};
use crate::composer::ComposeTarget;
use crate::landing::Landing;
use crate::motion::frames::frame;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::small_moves::arriving::Room;

const WORDS: &str = "On my way";

/// Sends [`WORDS`] from the field, and goes on until `there`.
fn sends(o: &mut Opened<'_>, there: usize) {
    o.cx.simulate_input(WORDS);
    frame(o.cx);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == there)));
}

fn flies(o: &mut Opened<'_>) -> bool {
    let now = o.cx.executor().now();
    o.shell(|s, _, _| s.landings.in_the_air(now))
}

/// Nothing waits to fly, and nothing does.
fn all_landed(o: &mut Opened<'_>) -> bool {
    !flies(o) && o.shell(|s, _, _| s.landings.leaving.is_empty())
}

fn written(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

fn note_is_offered(o: &mut Opened<'_>) -> bool {
    o.until(|s| s.toasts.id().is_some())
}

#[gpui::test]
fn its_note_comes_once_the_words_have_landed(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    sends(&mut o, 41);
    assert!(note_is_offered(&mut o));
    let mut hidden = 0;
    while flies(&mut o) {
        assert!(o.cx.debug_bounds("toast").is_none(), "after {hidden}");
        frame(o.cx);
        hidden += 1;
        assert!(hidden < 200, "it never lands");
    }
    assert!(hidden > 10, "it flew");
    for _ in 0..8 {
        frame(o.cx);
    }
    assert!(o.cx.debug_bounds("toast").is_some());
    let id = o.shell(|s, _, _| s.toasts.id()).expect("showing");
    let seen = |o: &mut Opened<'_>| {
        let now = o.cx.executor().now();
        o.shell(|s, _, _| s.landings.note_seen(id, now).0)
    };
    assert!(seen(&mut o) < 1.0, "softly");
    rests(&mut o);
    assert_eq!(seen(&mut o), 1.0);
}

/// The note comes to where it stays: clear of the newest words, also of those still landing.
#[gpui::test]
fn its_note_doesnt_jump_once_all_of_it_has_landed(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    let long = "A line of it, which goes on for a while and then some more of it. ".repeat(6);
    o.cx.simulate_input(&long);
    rests(&mut o);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    assert!(o.until(|s| s.toasts.id().is_some()));
    says_its_sending(&mut o, ComposeTarget::Channel, 40);
    let mut tops = Vec::new();
    for nth in 0..80 {
        frame(o.cx);
        if let Some(toast) = o.cx.debug_bounds("toast") {
            tops.push((
                nth,
                f32::from(toast.top()),
                f32::from(words(&mut o, 40).top()),
            ));
        }
    }
    let first = tops.first().expect("it comes").1;
    assert!(
        tops.iter().all(|(_, top, _)| (top - first).abs() < 1.0),
        "frame, its top, and the words' top: {:?}",
        &tops[..tops.len().min(30)]
    );
}

/// A row that was to come in and is never drawn, as its thread closed in that moment: the note
/// doesn't wait for it, and nothing is drawn until the note comes.
#[gpui::test]
fn its_note_comes_though_the_row_is_never_drawn(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    sends(&mut o, 41);
    assert!(note_is_offered(&mut o));
    let now = o.cx.executor().now();
    let drawn = Rc::new(Cell::new(0));
    let draws = drawn.clone();
    o.shell(|s, _, cx| {
        let (_, seen) = s.landings.landed.pop_back().expect("it lands");
        let unseen = Landing {
            shared: Rc::default(),
            room: Room::opens(now, now),
            began: now,
            ..seen
        };
        s.landings.landed.clear();
        let nowhere = (ComposeTarget::Thread, i64::MAX);
        s.landings.landed.push_back((nowhere, unseen));
        cx.observe_self(move |_, _| draws.set(draws.get() + 1))
            .detach();
    });
    o.cx.run_until_parked();
    drawn.set(0);
    assert!(flies(&mut o) && o.cx.debug_bounds("toast").is_none());
    o.cx.executor().advance_clock(Duration::from_millis(100));
    o.cx.run_until_parked();
    assert_eq!(drawn.get(), 0, "nobody asks for anything meanwhile");
    // No frame is asked for here: it's the clock that brings it.
    o.cx.executor().advance_clock(Duration::from_millis(900));
    o.cx.run_until_parked();
    assert!(!flies(&mut o), "still waited for");
    assert!(o.cx.debug_bounds("toast").is_some());
    assert!(drawn.get() > 0);
}

#[gpui::test]
fn with_less_motion_its_note_is_there_at_once(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    sends(&mut o, 41);
    assert!(note_is_offered(&mut o));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("toast").is_some());
}

/// ⌘Z takes it back before its note is seen.
#[gpui::test]
fn taken_back_on_its_way_its_in_the_field_again(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    sends(&mut o, 41);
    assert!(note_is_offered(&mut o));
    for _ in 0..4 {
        frame(o.cx);
    }
    assert!(flies(&mut o) && o.cx.debug_bounds("toast").is_none());
    o.cx.simulate_keystrokes("secondary-z");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 40)));
    assert_eq!(written(&mut o), WORDS);
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("text-40").is_none(), "in the air");
    rests(&mut o);
    assert!(all_landed(&mut o));
    // And it can be sent again.
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    says_its_sending(&mut o, ComposeTarget::Channel, 40);
    let lies = lands(&mut o, 40);
    assert!(lies.bottom() < field(&mut o).top());
}

#[gpui::test]
fn in_another_channel_nothing_of_it_flies(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general", "design"]);
    let [general, design] = [0, 1].map(|nth| home.channels[nth].id);
    let ann = person("Ann");
    let said = (1..=40).map(|n| message(general, n, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], said.collect());
    o.bring_to_front();
    o.shell(|s, window, cx| {
        s.select_channel(general, cx);
        s.focus_composer(window, cx);
    });
    rests(&mut o);
    sends(&mut o, 41);
    for _ in 0..4 {
        frame(o.cx);
    }
    assert!(flies(&mut o));
    o.shell(|s, _, cx| s.select_channel(design, cx));
    assert!(all_landed(&mut o));
    frame(o.cx);
    o.shell(|s, _, cx| s.select_channel(general, cx));
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    says_its_sending(&mut o, ComposeTarget::Channel, 40);
    let there = words(&mut o, 40);
    rests(&mut o);
    assert_eq!(there, words(&mut o, 40), "it's simply there");
}

/// What flies is drawn over all else, so nothing may once something covers the chat.
#[gpui::test]
fn under_what_covers_the_window_nothing_flies_on(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    o.cx.simulate_input("On my way");
    frame(o.cx);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    for _ in 0..4 {
        frame(o.cx);
    }
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    let now = o.cx.executor().now();
    assert!(o.shell(|s, _, _| s.window_covered()));
    let row = rows(&mut o) - 1;
    let flown = o.shell(|s, _, cx| {
        let row = s
            .list
            .as_mut()
            .and_then(|list| list.row(row))
            .expect("there");
        s.landing(ComposeTarget::Channel, &row, cx)
            .map(|l| l.flown(now))
    });
    assert_eq!(flown, None, "still on its way, over the settings");
}

/// The server says no while the words are on their way: they land, and it says why there.
#[gpui::test]
fn refused_at_once_it_lands_and_says_so(cx: &mut TestAppContext) {
    let (mut o, channel, _) = chat(cx, 40);
    sends(&mut o, 41);
    let row = o.shell(|s, _, _| s.list.as_mut().and_then(|list| list.row(40)));
    let refused = o
        .cache
        .mark_failed(row.expect("there").local_id, "Too fast".into());
    o.rt.block_on(refused).expect("kept");
    o.shell(|s, _, cx| {
        let changed = yapp_client_core::ClientEvent::MessagesChanged {
            channel_id: channel,
        };
        s.on_event(Some(changed), cx);
    });
    let lies = lands(&mut o, 40);
    assert!(all_landed(&mut o));
    assert!(lies.bottom() < field(&mut o).top());
    let tree = crate::a11y_tree::tree(o.cx);
    assert!(tree.has("Button", "Retry sending"));
}

fn attaches_a_picture(o: &mut Opened<'_>) {
    o.shell(|s, _, cx| {
        let file = Attachment {
            path: "/nowhere/cat.png".into(),
            name: "cat.png".into(),
            bytes: 4,
            image: true,
            approved: None,
        };
        s.composer.model_mut().attach(file, 10);
        cx.notify();
    });
}

/// With a picture the words stay in the field until that has gone up. If it doesn't, they still
/// do, and nothing waits to fly.
#[gpui::test]
fn a_picture_that_doesnt_go_up_keeps_the_words(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    attaches_a_picture(&mut o);
    o.cx.simulate_input(WORDS);
    o.press("enter");
    assert!(o.until(|s| s.sending.is_empty()));
    assert_eq!((rows(&mut o), written(&mut o).as_str()), (40, WORDS));
    assert!(all_landed(&mut o));
}

/// And once it has, they fly from where they are.
#[gpui::test]
fn with_a_picture_they_fly_when_it_has_gone_up(cx: &mut TestAppContext) {
    let (mut o, channel, _) = chat(cx, 40);
    attaches_a_picture(&mut o);
    o.cx.simulate_input(WORDS);
    rests(&mut o);
    let from = field(&mut o);
    o.shell(|s, _, cx| {
        let goes = s.goes(ComposeTarget::Channel);
        s.words_leave(ComposeTarget::Channel, goes, WORDS, true, cx);
    });
    o.cx.executor().advance_clock(Duration::from_secs(20));
    assert!(!flies(&mut o), "its note wouldn't wait for that");
    let me = o.shell(|s, _, _| s.client.user_id());
    let me = UserDto {
        id: me,
        ..person("Ida")
    };
    says(&mut o, channel, 41, &me, WORDS);
    let sets_out = words(&mut o, 40);
    assert!((sets_out.top() - from.top()).abs() < gpui::px(3.0));
    lands(&mut o, 40);
    assert!(all_landed(&mut o));
}
