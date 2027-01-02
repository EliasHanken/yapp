use std::collections::BTreeMap;

use gpui::{
    Bounds, Context, InteractiveElement as _, Render, ScrollDelta, ScrollEvent, TestAppContext,
    Window, point, size,
};
use yapp_client_core::{ClientEvent, ConnectionState};
use yapp_domain::{ChannelId, MessageId, Role};
use yapp_protocol::http::{MessageDto, ThreadDto, UserDto};

use super::*;
use crate::composer::ComposeTarget;
use crate::motion::frames::{frame, until_still};
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

/// #general, online and in front, with forty messages of Ann's, and her words.
struct Chat<'a> {
    o: Opened<'a>,
    channel: ChannelId,
    ann: UserDto,
}

fn chat(cx: &mut TestAppContext) -> Chat<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann = person("Ann");
    let said = (1..=40).map(|n| message(channel, n, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], said.collect());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.bring_to_front();
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.connection_is(ConnectionState::Online, cx);
    });
    let mut chat = Chat { o, channel, ann };
    chat.rests();
    chat
}

impl Chat<'_> {
    fn rests(&mut self) {
        for _ in 0..80 {
            frame(self.o.cx);
        }
        assert_eq!(self.on_their_way(), 0);
    }

    fn says(&self, n: i64, body: &str) -> MessageDto {
        message(self.channel, n, &self.ann, body)
    }

    /// Ann's `n`th reply under `root`.
    fn replies(&self, root: MessageId, n: i64) -> MessageDto {
        MessageDto {
            thread_root: Some(root),
            thread_seq: Some(seq(n)),
            seq: None,
            ..self.says(41 + n, "One of many replies")
        }
    }

    fn come(&mut self, messages: Vec<MessageDto>) {
        let kept = self.o.cache.apply_messages(messages);
        self.o.rt.block_on(kept).expect("kept");
        let channel_id = self.channel;
        self.o.shell(|s, _, cx| {
            s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
        });
        self.o.run_jobs();
    }

    fn on_their_way(&mut self) -> usize {
        self.o.shell(|s, _, _| {
            let of = [ComposeTarget::Channel, ComposeTarget::Thread];
            let lists = of.iter().filter_map(|pane| s.moves_in(*pane));
            lists.map(|moves| moves.arrivals.rows.len()).sum()
        })
    }

    fn words(&mut self, row: usize) -> Bounds<Pixels> {
        let name: &'static str = Box::leak(format!("text-{row}").into_boxed_str());
        self.o.cx.debug_bounds(name).expect("drawn")
    }

    /// How far down the words of `row` are, for each of the next frames.
    fn way(&mut self, row: usize) -> Vec<f32> {
        let mut way = vec![self.words(row).top().into()];
        for _ in 0..80 {
            frame(self.o.cx);
            way.push(self.words(row).top().into());
        }
        way
    }
}

/// It goes up from `from` all the way, never back, and never `most` at once.
fn slides(way: &[f32], from: f32, most: f32) {
    assert!((way[0] - from).abs() < 1.0, "from {from}: {way:?}");
    for step in way.windows(2) {
        let up = step[0] - step[1];
        assert!((-0.5..most).contains(&up), "{up} at once: {way:?}");
    }
    let went = from - way[way.len() - 1];
    assert!(went > 15.0, "only {went}");
}

#[gpui::test]
fn those_above_slide_up_as_it_comes(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    let from = chat.words(39).top().into();
    chat.come(vec![chat.says(41, "Lunch?")]);
    slides(&chat.way(39), from, 12.0);
    assert_eq!(chat.on_their_way(), 0);
    let composer = chat.o.cx.debug_bounds("composer-box").expect("drawn");
    assert!(chat.words(40).bottom() <= composer.top());
}

/// Another that comes while one is still on its way doesn't make anything jump.
#[gpui::test]
fn one_after_the_other_is_one_way(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    let from: f32 = chat.words(39).top().into();
    let mut way = Vec::new();
    for n in 41..=45 {
        chat.come(vec![chat.says(n, "And this")]);
        for _ in 0..4 {
            way.push(chat.words(39).top().into());
            frame(chat.o.cx);
        }
    }
    way.extend(chat.way(39));
    slides(&way, from, 20.0);
}

#[gpui::test]
fn several_at_once_come_one_after_the_other(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    let from = chat.words(39).top().into();
    chat.come((41..=43).map(|n| chat.says(n, "Me too")).collect());
    assert_eq!(chat.on_their_way(), 3);
    for _ in 0..8 {
        frame(chat.o.cx);
    }
    let high = |chat: &mut Chat<'_>, row: usize| {
        let (here, next) = (chat.words(row).top(), chat.words(row + 1).top());
        f32::from(next - here)
    };
    let (first, second) = (high(&mut chat, 40), high(&mut chat, 41));
    assert!(first > second + 1.0, "{first} {second}");
    let way = chat.way(39);
    assert!(way[0] < from, "on its way");
    slides(&way, way[0], 20.0);
}

/// That's catching up, and nobody reads along.
#[gpui::test]
fn a_whole_lot_is_there_at_once(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    chat.come((41..=60).map(|n| chat.says(n, "Me too")).collect());
    assert_eq!(chat.on_their_way(), 0);
    let way = chat.way(59);
    assert!(way.iter().all(|at| *at == way[0]), "{way:?}");
}

#[gpui::test]
fn further_up_nothing_moves(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    chat.o.shell(|s, _, cx| {
        crate::list_scroll::reveal(&s.list.as_ref().expect("open").state, 5);
        cx.notify();
    });
    chat.rests();
    let there = chat.words(5);
    chat.come(vec![chat.says(41, "Lunch?")]);
    assert_eq!(chat.on_their_way(), 0);
    let way = chat.way(5);
    assert!(way.iter().all(|at| *at == f32::from(there.top())));
}

/// Whoever scrolls up a little as one comes isn't pulled along.
#[gpui::test]
fn scrolled_up_on_the_way_it_stays_there(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    chat.come(vec![chat.says(41, "Lunch?")]);
    for _ in 0..4 {
        frame(chat.o.cx);
    }
    let position = chat.words(39).center();
    chat.o.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(60.0))),
        ..ScrollEvent::default()
    });
    chat.o.cx.run_until_parked();
    let way = chat.way(35);
    assert!(way.iter().all(|at| *at == way[0]), "{way:?}");
}

#[gpui::test]
fn what_a_connection_catches_up_on_stands_still(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    let offline = ConnectionState::Offline { retry_in_ms: 0 };
    let had = BTreeMap::from([(chat.channel, seq(42))]);
    (chat.o).shell(|s, _, cx| s.connection_is(offline, cx));
    chat.come(vec![chat.says(41, "You were away")]);
    assert_eq!(chat.on_their_way(), 0, "before it says it's online");
    (chat.o).shell(|s, _, _| s.news.connection(&ConnectionState::Online, || had));
    chat.come(vec![chat.says(42, "Then too")]);
    assert_eq!(chat.on_their_way(), 0);
    chat.come(vec![chat.says(43, "Welcome back")]);
    assert_eq!(chat.on_their_way(), 1, "this one is new");
}

#[gpui::test]
fn with_less_motion_its_there(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    chat.o.cx.update(|_, cx| cx.set_reduce_motion(true));
    chat.rests();
    chat.come(vec![chat.says(41, "Lunch?")]);
    let way = chat.way(40);
    assert!(way.iter().all(|at| *at == way[0]), "{way:?}");
}

/// What you write lands, and only that: it doesn't arrive as well.
#[gpui::test]
fn what_you_send_only_lands(cx: &mut TestAppContext) {
    let mut chat = chat(cx);
    (chat.o).shell(|s, window, cx| s.focus_composer(window, cx));
    chat.o.cx.simulate_input("On my way");
    frame(chat.o.cx);
    chat.o.press("enter");
    assert!(
        chat.o
            .until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41))
    );
    chat.o.cx.run_until_parked();
    assert_eq!(chat.on_their_way(), 0);
}

/// The chat with the thread under its last message open, which has `many` replies.
fn with_thread(cx: &mut TestAppContext, many: i64) -> (Chat<'_>, MessageId) {
    let mut chat = chat(cx);
    let asked = chat.says(41, "Lunch at one?");
    let root = asked.id;
    let replies = (1..=many).map(|n| chat.replies(root, n));
    let said = std::iter::once(asked).chain(replies).collect();
    chat.o
        .shell(|s, _, _| s.client.pretend_server_has_threads(true));
    chat.come(said);
    chat.o.shell(|s, window, cx| {
        let list = s.list.as_mut().expect("open");
        let row = list.row(40).expect("a message");
        s.open_thread(&row, window, cx);
    });
    chat.rests();
    (chat, root)
}

/// Replies come as messages do, but not those that were said before and are only fetched.
#[gpui::test]
fn in_a_thread_too(cx: &mut TestAppContext) {
    for many in [40, 3] {
        let (mut chat, root) = with_thread(cx, many);
        let fetching = (chat.o).shell(|s, _, _| {
            let thread = s.thread.as_ref().expect("open");
            thread.list.moves.catch_up()
        });
        chat.come(vec![chat.replies(root, many + 1)]);
        assert_eq!(chat.on_their_way(), 0, "{many}: fetched");
        drop(fetching);
        chat.come(vec![chat.replies(root, many + 2)]);
        assert_eq!(chat.on_their_way(), 1, "{many}");
        chat.rests();
        let last = (chat.o.cx).debug_bounds("thread-composer-box");
        let last = last.expect("drawn").top();
        assert!(chat.words(many as usize + 1).bottom() <= last);
    }
}

/// After a lost connection the thread's summary comes first, and tells what is missing.
#[gpui::test]
fn what_a_thread_lacked_stands_still(cx: &mut TestAppContext) {
    let (mut chat, root) = with_thread(cx, 3);
    let summary = ThreadDto {
        root_id: root,
        channel_id: chat.channel,
        last_seq: seq(4),
        reply_count: 4,
        last_reply_at: chat.says(1, "").created_at,
        repliers: Vec::new(),
        rev: 1000,
    };
    let kept = chat.o.cache.apply_thread(summary);
    assert!(chat.o.rt.block_on(kept).expect("kept"));
    chat.come(Vec::new());
    chat.come(vec![chat.replies(root, 4)]);
    assert_eq!(chat.on_their_way(), 0, "you were away");
    chat.come(vec![chat.replies(root, 5)]);
    assert_eq!(chat.on_their_way(), 1, "this one is new");
}

/// A row this high, in its room.
struct Alone {
    room: Room,
    high: f32,
}

impl Render for Alone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let now = cx.background_executor().now();
        let row = div().w_full().h(px(self.high));
        let row = match self.room.moves(now) {
            true => self.room.around(row.into_any_element(), Lies::Cut, now),
            false => row.into_any_element(),
        };
        let row = div().w_full().child(row).debug_selector(|| "row".into());
        div().size_full().child(row)
    }
}

/// It opens to the row's height without a last jump, a high one too, and then nothing is drawn.
#[gpui::test]
fn it_opens_as_high_as_the_row_and_rests(cx: &mut TestAppContext) {
    for (high, most) in [(40.0, 6.0), (1000.0, 70.0)] {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let now = cx.background_executor().now();
            Alone {
                room: Room::opens(now, now),
                high,
            }
        });
        let is = |cx: &mut gpui::VisualTestContext| {
            f32::from(cx.debug_bounds("row").expect("drawn").size.height)
        };
        let mut heights = vec![is(cx)];
        while frame(cx) {
            heights.push(is(cx));
            assert!(heights.len() < 100, "it never rests");
        }
        assert_eq!(heights[0], 0.0);
        assert_eq!(is(cx), high);
        let steps = heights.windows(2).map(|two| two[1] - two[0]);
        let steps: Vec<f32> = steps.collect();
        assert!(
            steps.iter().all(|up| (-0.1..most).contains(up)),
            "{steps:?}"
        );
        assert!(steps[steps.len() - 1] < 1.0, "{steps:?}");
        assert_eq!(until_still(cx), 0);
    }
}

#[test]
fn what_nobody_saw_come_is_no_news() {
    let mut arrivals = Arrivals::default();
    for row in 1..=3 {
        arrivals.came(vec![row]);
    }
    assert!((1..=3).all(|row| arrivals.is_new(row)));
    arrivals.came(vec![4]);
    assert!(arrivals.rows.is_empty(), "four, and none was drawn");
}
