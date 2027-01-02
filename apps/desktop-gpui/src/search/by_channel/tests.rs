//! What was said, found channel by channel, as the server answers.

use gpui::{Context, Entity, IntoElement, Render, TestAppContext, Window};
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{MessageDto, SearchResponse, UserDto};

use crate::a11y_tree;
use crate::motion::frames::{a_second, frame, until_still};
use crate::search::SearchOverlay;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// Home with #general, #plans and #random, and a search for "boat" in which the message in
/// #general is found on this computer.
struct Search<'a> {
    o: Opened<'a>,
    overlay: Entity<SearchOverlay>,
    channels: [ChannelId; 3],
    ann: UserDto,
    held: MessageDto,
}

impl<'a> Search<'a> {
    fn begin(cx: &'a mut TestAppContext) -> Self {
        let home = workspace("Home", Role::Member, &["general", "plans", "random"]);
        let channels = [0, 1, 2].map(|i| home.channels[i].id);
        let ann = person("Ann");
        let held = message(channels[0], 2, &ann, "boat two");
        let mut o = open(cx, vec![home], vec![held.clone()]);
        o.cx.simulate_keystrokes("cmd-k");
        o.cx.simulate_input("boat");
        let overlay = o.shell(|s, _, _| s.search_overlay()).expect("open");
        // Nobody else answers.
        overlay.update(o.cx, |s, _| s._server_task = None);
        a_second(o.cx);
        Search {
            o,
            overlay,
            channels,
            ann,
            held,
        }
    }

    fn said(&self, channel: usize, n: i64, body: &str) -> MessageDto {
        message(self.channels[channel], n, &self.ann, body)
    }

    /// The server found these, and there are `more`.
    fn answers(&mut self, mut messages: Vec<MessageDto>, has_more: bool) {
        messages.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        let page = SearchResponse { messages, has_more };
        self.overlay.update(self.o.cx, |s, cx| {
            s.answered(page, "boat", None);
            cx.notify();
        });
        self.o.cx.run_until_parked();
    }

    /// 1 is the newest, in #plans; then one in #general, one more in #plans, and the one that
    /// was found here.
    fn answers_from_two(&mut self) {
        let found = vec![
            self.said(1, 5, "boat five"),
            self.said(0, 4, "boat four"),
            self.said(1, 3, "boat three"),
            self.held.clone(),
        ];
        self.answers(found, false);
    }

    /// The messages listed, by their last word; the chosen one has a star.
    fn listed(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let results = tree.labelled("Results");
        let rows = tree.children_of(results).into_iter();
        rows.filter_map(|n| {
            let (_, word) = n.label.as_deref()?.rsplit_once(": boat ")?;
            let chosen = if n.selected == Some(true) { "*" } else { "" };
            Some(format!("{word}{chosen}"))
        })
        .collect()
    }

    fn top(&mut self, what: &'static str) -> f32 {
        let bounds = self.o.cx.debug_bounds(what);
        f32::from(bounds.unwrap_or_else(|| panic!("{what} is drawn")).top())
    }
}

#[gpui::test]
fn each_channels_messages_are_together_the_newest_first(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    search.answers_from_two();
    assert_eq!(search.listed(), ["five*", "three", "four", "two"]);
    let order = [
        "found-in-0",
        "hit-0",
        "hit-1",
        "found-in-2",
        "hit-2",
        "hit-3",
    ];
    a_second(search.o.cx);
    let tops = order.map(|what| search.top(what));
    assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
}

#[gpui::test]
fn how_many_there_are_is_said_once_its_known(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    let said = |search: &mut Search, words: &str| {
        let tree = a11y_tree::tree(search.o.cx);
        tree.said().contains(&("Polite", words))
    };
    assert!(
        !said(&mut search, "1 message"),
        "the server may find others"
    );
    search.answers_from_two();
    assert!(said(&mut search, "4 messages in 2 channels"));
    let one = vec![search.held.clone()];
    search.answers(one, false);
    assert!(said(&mut search, "1 message"));
    let some = vec![search.said(1, 5, "boat five"), search.held.clone()];
    search.answers(some, true);
    assert!(
        said(&mut search, "The newest 2 messages in 2 channels"),
        "not as if that were all"
    );
}

#[gpui::test]
fn the_choice_stays_on_its_message_as_others_come(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    let other = search.said(0, 1, "boat one");
    let both = vec![search.held.clone(), other.clone()];
    search.answers(both, false);
    search.o.cx.simulate_keystrokes("down");
    assert_eq!(search.listed(), ["two", "one*"]);
    let newest = search.said(1, 5, "boat five");
    let three = vec![newest, search.held.clone(), other];
    search.answers(three, false);
    assert_eq!(search.listed(), ["five", "two", "one*"]);
}

#[gpui::test]
fn what_comes_settles_and_what_was_there_stands(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    search.answers_from_two();
    let came = ["found-in-0", "hit-0", "hit-1", "hit-2"];
    let stands = ["found-in-2", "hit-3"];
    let at_first = (
        came.map(|what| search.top(what)),
        stands.map(|what| search.top(what)),
    );
    a_second(search.o.cx);
    let at_rest = (
        came.map(|what| search.top(what)),
        stands.map(|what| search.top(what)),
    );
    for (first, rest) in at_first.0.iter().zip(at_rest.0) {
        assert!(*first > rest, "{at_first:?} {at_rest:?}");
    }
    assert_eq!(at_first.1, at_rest.1);
}

#[gpui::test]
fn nothing_is_drawn_once_all_of_it_is_there(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    let found = vec![search.said(1, 5, "boat five"), search.held.clone()];
    let overlay = search.overlay.clone();
    // By itself: the whole app's window asks for frames of its own in tests.
    let (_, alone) = search.o.cx.add_window_view(|_, _| Alone(overlay.clone()));
    until_still(alone);
    overlay.update(alone, |s, cx| {
        let page = SearchResponse {
            messages: found,
            has_more: false,
        };
        s.answered(page, "boat", None);
        cx.notify();
    });
    alone.run_until_parked();
    assert!(until_still(alone) > 5, "it comes");
    assert!(!frame(alone), "and that was all");
}

struct Alone(Entity<SearchOverlay>);

impl Render for Alone {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

#[gpui::test]
fn with_less_motion_all_of_it_is_there_at_once(cx: &mut TestAppContext) {
    let mut search = Search::begin(cx);
    search.o.cx.update(|_, cx| cx.set_reduce_motion(true));
    search.answers_from_two();
    let rows = ["hit-0", "hit-1", "hit-2", "hit-3"];
    let at_first = rows.map(|row| search.top(row));
    a_second(search.o.cx);
    assert_eq!(at_first, rows.map(|row| search.top(row)));
}
