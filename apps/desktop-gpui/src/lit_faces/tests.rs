//! Someone speaking draws their ring, and not the sidebar, however many are in the room.
//!
//! `YAPP_MEASURE_SPEAKING=1` also times it: see docs/benchmarks/speaking.md.

use std::time::Instant;

use gpui::{TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::Speaker;
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;

use super::Face;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

fn seat(room: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
    }
}

struct InCall<'a> {
    o: Opened<'a>,
    room: ChannelId,
    /// Everyone in it, you last.
    people: Vec<UserId>,
}

/// You in the call in lounge with `others` more, looking at general, full of messages.
fn in_call(cx: &mut TestAppContext, others: usize) -> InCall<'_> {
    let mut home = workspace("Home", Role::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, room) = (home.channels[0].id, home.channels[1].id);
    let mira = person("Mira");
    let messages = (1..=60)
        .map(|n| message(general, n, &mira, "hello"))
        .collect();
    let mut o = open(cx, vec![home], messages);
    let mut people: Vec<UserId> = (0..others).map(|_| UserId::new()).collect();
    people.push(o.shell(|s, _, _| s.client.user_id()));
    let seats = people.iter().map(|p| seat(room, *p)).collect();
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(room, seats);
        s.left_at.details_open = false;
        cx.notify();
    });
    InCall { o, room, people }
}

impl InCall<'_> {
    /// `speakers` speak now, each this loud.
    fn speak(&mut self, speakers: &[(UserId, f32)]) {
        let speakers = (speakers.iter())
            .map(|&(user, level)| Speaker { user, level })
            .collect();
        self.o.shell(|s, _, cx| {
            s.client.pretend_speakers(speakers);
            s.on_event(Some(ClientEvent::SpeakingChanged), cx);
        });
    }

    /// How often the rail, sidebar and messages were drawn so far.
    fn drawn(&mut self) -> [usize; 3] {
        self.o.shell(|s, _, cx| {
            let parts = [&s.sections.rail, &s.sections.sidebar, &s.sections.messages];
            parts.map(|part| part.read(cx).drawn)
        })
    }
}

#[gpui::test]
fn someone_speaking_draws_neither_the_sidebar_nor_the_messages(cx: &mut TestAppContext) {
    for others in [1, 5, 30] {
        let mut call = in_call(cx, others);
        let before = call.drawn();
        assert!(before.iter().all(|n| *n > 0), "drawn at all: {before:?}");
        let someone = call.people[0];
        for n in 0..20 {
            call.speak(&[(someone, n as f32 / 20.0)]);
        }
        call.speak(&[]);
        assert_eq!(call.drawn(), before, "with {others} others");
    }
}

#[gpui::test]
fn a_ring_lights_right_where_the_face_is(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 5);
    let you = *call.people.last().expect("you");
    // As they're listed: by id.
    let mut listed: Vec<UserId> = (call.people.iter().copied())
        .filter(|p| *p != you)
        .collect();
    listed.sort();
    let (gone, someone) = (listed[0], listed[1]);
    assert!(call.o.cx.debug_bounds("lit-in-room").is_none());
    call.speak(&[(you, 0.4)]);
    let at = |call: &mut InCall<'_>, face: Face| {
        call.o.shell(|s, _, _| {
            let spots = s.lit_faces.spots.borrow();
            spots
                .iter()
                .find(|spot| spot.face == face)
                .map(|spot| spot.at)
        })
    };
    // You light in the room, and on the bar.
    let yours = at(&mut call, Face::InRoom(you)).expect("you're listed");
    assert_eq!(call.o.cx.debug_bounds("lit-in-room"), Some(yours));
    let bar = at(&mut call, Face::Yours).expect("on the bar");
    assert_eq!(call.o.cx.debug_bounds("lit-yours"), Some(bar));

    call.speak(&[(someone, 0.4)]);
    let theirs = at(&mut call, Face::InRoom(someone)).expect("they're listed");
    assert_eq!(call.o.cx.debug_bounds("lit-in-room"), Some(theirs));
    assert_ne!(theirs, yours);

    // The list moves under it: someone above them leaves.
    let room = call.room;
    let seats = (call.people.iter().filter(|p| **p != gone)).map(|p| seat(room, *p));
    let seats = seats.collect();
    call.o.shell(|s, _, cx| {
        s.client.pretend_in_voice(room, seats);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
    let moved = at(&mut call, Face::InRoom(someone)).expect("still listed");
    assert!(moved.origin.y < theirs.origin.y);
    assert_eq!(call.o.cx.debug_bounds("lit-in-room"), Some(moved));
}

#[gpui::test]
fn with_reduced_motion_a_ring_doesnt_follow_the_voice(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let someone = call.people[0];
    let shown = |call: &mut InCall<'_>, level| {
        call.speak(&[(someone, level)]);
        call.o.shell(|s, _, cx| s.speaking_level(someone, cx))
    };
    call.o.cx.update(|_, cx| cx.set_reduce_motion(false));
    assert_ne!(shown(&mut call, 0.1), shown(&mut call, 0.9), "louder shows");
    call.o.cx.update(|_, cx| cx.set_reduce_motion(true));
    assert!(shown(&mut call, 0.1).is_some(), "still lit");
    assert_eq!(shown(&mut call, 0.1), shown(&mut call, 0.9));
}

#[gpui::test]
fn a_screen_reader_hears_who_is_speaking(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1);
    let speaking = |call: &mut InCall<'_>| {
        let tree = a11y_tree::tree(call.o.cx);
        let listed = tree.children_of(tree.labelled("In voice"));
        let labels = listed.iter().filter_map(|n| n.label.as_deref());
        labels.filter(|l| l.ends_with(", speaking")).count()
    };
    assert_eq!(speaking(&mut call), 0);
    let someone = call.people[0];
    call.speak(&[(someone, 0.5)]);
    assert_eq!(speaking(&mut call), 1);
}

#[gpui::test]
fn someone_speaking_among_thirty_is_measured(cx: &mut TestAppContext) {
    if std::env::var_os("YAPP_MEASURE_SPEAKING").is_none() {
        return;
    }
    let mut call = in_call(cx, 30);
    call.o.cx.simulate_resize(size(px(1440.0), px(900.0)));
    let people = call.people.clone();
    let mut time = |whole: bool| {
        let mut spent = Vec::new();
        // The first rounds warm up: text laid out.
        for n in 0..600 {
            let speaker = people[n % people.len()];
            let start = Instant::now();
            call.speak(&[(speaker, 0.5)]);
            if whole {
                call.o.shell(|_, _, cx| cx.notify());
            }
            if n >= 100 {
                spent.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let s = crate::bench::summarize(&spent).expect("samples");
        format!("median {:.2} ms, p95 {:.2}, max {:.2}", s.p50, s.p95, s.max)
    };
    println!("only the rings: {}", time(false));
    println!("and everything, as before: {}", time(true));
}
