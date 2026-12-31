//! What you pin or save shows on the click (#840). If the server says no, it's as the server
//! last said, and says why.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::TestAppContext;
use tokio::sync::watch;
use yapp_domain::{ChannelId, MessageId, Role};
use yapp_protocol::http::MessageDto;

use crate::a11y_tree::tree;
use crate::form::testing::Asked;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open_served, person, workspace};

/// A server with one message, saved or pinned there or not.
struct Server {
    said: MessageDto,
    saved: AtomicBool,
    pinned: AtomicBool,
    /// It says no to every change.
    refuses: AtomicBool,
    /// Changes are answered; until then they wait.
    answers: watch::Sender<bool>,
}

impl Server {
    async fn answer(self: Arc<Self>, request: Asked) -> (u16, Vec<u8>) {
        let of = match request.path.rsplit('/').next() {
            Some("saved") => &self.saved,
            Some("pin" | "pins") => &self.pinned,
            _ => return refusal(),
        };
        if request.method == "GET" {
            let there = of.load(Ordering::SeqCst).then_some(&self.said);
            let list = serde_json::json!({"messages": there.into_iter().collect::<Vec<_>>()});
            return (200, list.to_string().into());
        }
        let mut answers = self.answers.subscribe();
        answers.wait_for(|go| *go).await.expect("a server");
        if self.refuses.load(Ordering::SeqCst) {
            return refusal();
        }
        of.store(request.method == "PUT", Ordering::SeqCst);
        (204, Vec::new())
    }
}

fn refusal() -> (u16, Vec<u8>) {
    let no = r#"{"error": {"code": "forbidden", "message": "no"}}"#;
    (403, no.into())
}

/// A window of someone who may pin, at a server that refuses and hasn't answered yet.
struct Window<'a> {
    o: Opened<'a>,
    server: Arc<Server>,
    /// Where the message is, and another channel.
    channels: [ChannelId; 2],
    message: MessageId,
}

fn window(cx: &mut TestAppContext) -> Window<'_> {
    let mut w = unconnected(cx);
    w.o.shell(|s, _, _| s.client.pretend_online());
    w
}

fn unconnected(cx: &mut TestAppContext) -> Window<'_> {
    let home = workspace("Home", Role::Admin, &["general", "plans"]);
    let channels = [home.channels[0].id, home.channels[1].id];
    let said = message(channels[0], 1, &person("Mira"), "bring cake");
    let id = said.id;
    let server = Arc::new(Server {
        said: said.clone(),
        saved: false.into(),
        pinned: false.into(),
        refuses: true.into(),
        answers: watch::Sender::new(false),
    });
    let asked = server.clone();
    let mut o = open_served(cx, vec![home], move |r| asked.clone().answer(r));
    o.rt.block_on(o.cache.apply_messages(vec![said]))
        .expect("kept");
    o.shell(|s, _, cx| s.select_channel(channels[0], cx));
    o.run_jobs();
    Window {
        o,
        server,
        channels,
        message: id,
    }
}

/// Saved or pinned: what's the same about them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Saved,
    Pinned,
}

impl Mark {
    const BOTH: [Mark; 2] = [Mark::Saved, Mark::Pinned];
}

impl Window<'_> {
    fn press(&mut self, mark: Mark, on: bool) {
        let (channel, message) = (self.channels[0], self.message);
        self.o.shell(|s, _, cx| match mark {
            Mark::Saved => s.set_saved(channel, message, on, cx),
            Mark::Pinned => s.set_pinned(channel, message, on, cx),
        });
    }

    fn shows(&mut self, mark: Mark) -> bool {
        let (channel, message) = (self.channels[0], self.message);
        self.o.shell(|s, _, _| match mark {
            Mark::Saved => s.is_saved(message),
            Mark::Pinned => s.is_pinned(channel, message),
        })
    }

    /// What the server holds, as somebody else or your other device changed it.
    fn changed_elsewhere(&mut self, mark: Mark, on: bool) {
        match mark {
            Mark::Saved => self.server.saved.store(on, Ordering::SeqCst),
            Mark::Pinned => self.server.pinned.store(on, Ordering::SeqCst),
        }
        self.reads_again(mark);
    }

    fn reads_again(&mut self, mark: Mark) {
        let channel = self.channels[0];
        self.o.shell(|s, _, cx| match mark {
            Mark::Saved => s.load_saved_ids(cx),
            Mark::Pinned => s.load_pinned(channel, cx),
        });
        self.o.run_jobs();
    }

    /// The server answers what waits, and what comes from now on.
    fn answers(&mut self) {
        self.server.answers.send_replace(true);
        self.o.run_jobs();
    }

    fn says_why(&mut self) -> bool {
        self.o.shell(|s, _, _| s.composer_notice.is_some())
    }
}

#[gpui::test]
fn a_refused_one_goes_back_and_says_why(cx: &mut TestAppContext) {
    let mut w = window(cx);
    for mark in Mark::BOTH {
        w.server.answers.send_replace(false);
        w.press(mark, true);
        assert!(w.shows(mark), "{mark:?}: on the click");
        w.answers();
        assert!(!w.shows(mark) && w.says_why(), "{mark:?}");
        w.o.shell(|s, _, _| s.composer_notice = None);
    }
}

#[gpui::test]
fn pressed_twice_with_both_refused_its_as_it_was(cx: &mut TestAppContext) {
    let mut w = window(cx);
    for mark in Mark::BOTH {
        w.server.answers.send_replace(false);
        for on in [true, false] {
            w.press(mark, on);
            assert_eq!(w.shows(mark), on, "{mark:?}: as the last click");
        }
        w.answers();
        assert!(!w.shows(mark), "{mark:?}: it never was");
    }
}

#[gpui::test]
fn a_refusal_leaves_what_changed_elsewhere_meanwhile(cx: &mut TestAppContext) {
    let mut w = window(cx);
    for mark in Mark::BOTH {
        w.server.answers.send_replace(false);
        w.press(mark, true);
        w.changed_elsewhere(mark, true);
        w.answers();
        assert!(w.says_why() && w.shows(mark), "{mark:?} by somebody else");
    }
}

#[gpui::test]
fn what_you_pinned_still_shows_back_from_another_channel(cx: &mut TestAppContext) {
    let mut w = window(cx);
    w.server.refuses.store(false, Ordering::SeqCst);
    let [here, elsewhere] = w.channels;
    w.press(Mark::Pinned, true);
    // Nothing is sent before the jobs run: an answer that takes a second is given up here.
    for channel in [elsewhere, here] {
        w.o.shell(|s, _, cx| s.select_channel(channel, cx));
    }
    assert!(w.shows(Mark::Pinned), "not answered yet");
    w.o.shell(|s, _, cx| s.select_channel(elsewhere, cx));
    w.answers();
    w.o.shell(|s, _, cx| s.select_channel(here, cx));
    assert!(w.shows(Mark::Pinned), "without asking first");
}

#[gpui::test]
fn without_a_connection_nothing_looks_done(cx: &mut TestAppContext) {
    let mut w = unconnected(cx);
    for mark in Mark::BOTH {
        w.press(mark, true);
        assert!(!w.shows(mark), "{mark:?}");
    }
    w.answers();
    assert!(w.says_why());
}

/// How many messages the open list has.
fn listed(w: &mut Window<'_>) -> usize {
    let tree = tree(w.o.cx);
    let inside = tree.children_of(tree.one("Dialog")).into_iter();
    let lists = inside.filter(|n| n.role == "List");
    let rows = lists.flat_map(|list| tree.children_of(list));
    rows.filter(|n| n.role == "ListItem").count()
}

#[gpui::test]
fn a_row_taken_off_a_list_is_back_if_its_refused(cx: &mut TestAppContext) {
    let mut w = window(cx);
    w.server.saved.store(true, Ordering::SeqCst);
    w.server.pinned.store(true, Ordering::SeqCst);
    type Opens = fn(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>);
    let lists: [(Opens, &str); 2] = [
        (Shell::open_saved, "Nothing saved yet"),
        (Shell::open_pins, "Nothing pinned yet"),
    ];
    for (opens, empty) in lists {
        w.server.answers.send_replace(false);
        w.o.shell(opens);
        w.o.run_jobs();
        assert_eq!(listed(&mut w), 1);
        let takes_off = w.o.cx.debug_bounds("panel-remove").expect("a cross");
        w.o.cx
            .simulate_click(takes_off.center(), gpui::Modifiers::none());
        w.o.cx.run_until_parked();
        assert_eq!(listed(&mut w), 0, "on the click");
        assert!(tree(w.o.cx).has("Status", empty));
        w.answers();
        assert_eq!(listed(&mut w), 1, "back");
    }
}
