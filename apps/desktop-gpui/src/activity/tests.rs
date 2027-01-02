//! For you without the shell: what's listed and that it holds still ([`Board`]), what
//! rows say ([`Words`]), and the page with its keys.

mod answering;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Context, Entity, KeyDownEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
};
use time::OffsetDateTime;
use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_client_core::{Inbox, InboxAbout, InboxKey, InboxPlace, InboxPlaceKind, InboxRow};
use yapp_domain::{ChannelId, DocCommentId, DocId, DocMentionId, MessageId, Seq, WorkspaceId};
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::inbox::{InboxItemDto, InboxKind};
use yapp_protocol::reminders::ReminderDto;

use super::board::{Board, Change, Group, Line};
use super::page::{ActivityEvent, ActivityPage};
use super::words::{Face, GONE, Words, since};
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::offline_client;
use crate::friends::tests::person;
use crate::icons::Icon;
use crate::theme::Theme;

fn place(name: &str) -> Option<Arc<InboxPlace>> {
    Some(Arc::new(InboxPlace {
        channel: ChannelId::new(),
        kind: InboxPlaceKind::Channel {
            name: name.into(),
            workspace: WorkspaceId::new(),
            workspace_name: "Acme".into(),
        },
    }))
}

fn row(about: InboxAbout, place: Option<Arc<InboxPlace>>) -> InboxRow {
    InboxRow {
        about,
        place,
        at: Some(OffsetDateTime::now_utc()),
        count: 1,
    }
}

pub(super) fn message(from: &UserDto, body: &str) -> MessageDto {
    MessageDto {
        author: from.clone(),
        body: body.into(),
        attachments: Vec::new(),
        ..crate::message_panel::tests::message()
    }
}

pub(crate) fn item(message: MessageDto, kind: InboxKind) -> InboxItemDto {
    InboxItemDto {
        message,
        kind,
        since: OffsetDateTime::now_utc(),
        event_at: None,
        seen: false,
        done_at: None,
    }
}

fn mention(from: &str, body: &str) -> InboxRow {
    let item = item(message(&person(from), body), InboxKind::Mention);
    row(InboxAbout::Message(Arc::new(item)), place("design"))
}

fn view(from: &UserDto, body: &str) -> MessageView {
    MessageView {
        link_cards: Vec::new(),
        components: Vec::new(),
        local_id: 1,
        id: Some(MessageId::new()),
        seq: Some(Seq::try_from(1).unwrap()),
        author: from.clone(),
        body: body.into(),
        created_at_ms: 0,
        state: DeliveryState::Sent,
        held_until_ms: None,
        edited: false,
        attachments: Vec::new(),
        reply_to: None,
        reactions: Vec::new(),
        reactions_wait: Vec::new(),
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        poll: None,
        event: None,
        play: None,
        silent: false,
        deleted: false,
        forwarded: None,
    }
}

fn conversation(with: &str, unread: u32, latest: Option<&str>) -> InboxRow {
    let with = person(with);
    let latest = latest.map(|body| Arc::new(view(&with, body)));
    let about = InboxAbout::Conversation {
        channel: ChannelId::new(),
        with,
        unread,
        latest,
    };
    row(about, None)
}

fn reminder(from: &str, body: &str) -> InboxRow {
    let reminder = Arc::new(ReminderDto {
        message: message(&person(from), body),
        remind_at: OffsetDateTime::now_utc(),
        only_if_no_reply: false,
        due_since: Some(OffsetDateTime::now_utc()),
    });
    let item = None;
    row(InboxAbout::Reminder { reminder, item }, place("design"))
}

fn thread(about: Option<MessageView>, yours: bool, replies: u32) -> InboxRow {
    let about = InboxAbout::Thread {
        root: MessageId::new(),
        about: about.map(Arc::new),
        replies,
        yours,
        in_channel: false,
    };
    row(about, place("design"))
}

/// `by` mentioned you in the page Raid plan, or in a comment on it.
pub(super) fn doc_mention(by: Option<&str>, in_comment: bool, line: &str) -> InboxRow {
    let mention = Arc::new(DocMentionDto {
        id: DocMentionId::new(),
        doc_id: DocId::new(),
        workspace_id: WorkspaceId::new(),
        title: "Raid plan".into(),
        thread: in_comment.then(DocCommentId::new),
        by: by.map(person),
        line: line.into(),
        at: OffsetDateTime::now_utc(),
        done: false,
    });
    let workspace = "Acme".into();
    row(InboxAbout::DocMention { mention, workspace }, None)
}

fn friend_request(from: &str) -> InboxRow {
    row(InboxAbout::FriendRequest { from: person(from) }, None)
}

fn inbox(new: &[&InboxRow], seen: &[&InboxRow], also_new: &[&InboxRow]) -> Arc<Inbox> {
    let rows = |rows: &[&InboxRow]| rows.iter().map(|r| (*r).clone()).collect();
    Arc::new(Inbox {
        new: rows(new),
        seen: rows(seen),
        also_new: rows(also_new),
        later: Vec::new(),
    })
}

/// One that comes `in_minutes`.
fn waits(body: &str, in_minutes: i64) -> InboxRow {
    let at = OffsetDateTime::now_utc() + time::Duration::minutes(in_minutes);
    let reminder = Arc::new(ReminderDto {
        message: message(&person("Mira"), body),
        remind_at: at,
        only_if_no_reply: false,
        due_since: None,
    });
    let item = None;
    InboxRow {
        at: Some(at),
        count: 0,
        ..row(InboxAbout::Reminder { reminder, item }, place("design"))
    }
}

fn with_later(inbox: Arc<Inbox>, later: &[&InboxRow]) -> Arc<Inbox> {
    let later = later.iter().map(|r| (*r).clone()).collect();
    Arc::new(Inbox {
        later,
        ..(*inbox).clone()
    })
}

/// A board, and what a list told only of its changes would have: always the same.
#[derive(Default)]
struct Followed {
    board: Board,
    mirror: Vec<Line>,
}

impl Followed {
    fn of(inbox: Arc<Inbox>) -> Self {
        let mut f = Followed::default();
        f.after(|b| b.take(inbox, false));
        f
    }

    fn after(&mut self, change: impl FnOnce(&mut Board) -> Change) {
        if let Some((gone, come)) = change(&mut self.board) {
            let new = self.board.lines()[gone.start..gone.start + come].to_vec();
            self.mirror.splice(gone, new);
        }
        assert_eq!(
            self.mirror,
            self.board.lines(),
            "the change told is the one made"
        );
    }

    fn keys(&self) -> Vec<InboxKey> {
        self.board.keys().collect()
    }
}

fn keys(rows: &[&InboxRow]) -> Vec<InboxKey> {
    rows.iter().map(|r| r.key()).collect()
}

#[test]
fn rows_are_under_the_heading_of_their_group() {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        thread(None, false, 2),
    );
    let f = Followed::of(inbox(&[&a], &[&b], &[&c]));
    assert_eq!(
        f.board.lines(),
        [
            Line::Heading(Group::New),
            Line::Row(a.key()),
            Line::Heading(Group::Seen),
            Line::Row(b.key()),
            Line::Heading(Group::AlsoNew),
            Line::Row(c.key()),
        ]
    );
    let only_seen = Followed::of(inbox(&[], &[&b], &[]));
    assert_eq!(only_seen.board.lines().len(), 2, "no heading without rows");
    assert!(Followed::of(inbox(&[], &[], &[])).board.is_empty());
}

#[test]
fn while_you_look_new_rows_wait_and_gone_ones_keep_their_place() {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut f = Followed::of(inbox(&[&a, &b], &[], &[]));
    f.after(|board| board.take(inbox(&[&c, &a], &[], &[]), true));
    assert_eq!(f.keys(), keys(&[&a, &b]), "nothing moved");
    assert_eq!(f.board.waiting(), 1);
    assert!(f.board.row(b.key()).is_none(), "its words are gone");
    assert!(f.board.is_untidy());

    f.after(Board::bring_in);
    assert_eq!(f.keys(), keys(&[&c, &a]));
    assert_eq!((f.board.waiting(), f.board.is_untidy()), (0, false));
}

#[test]
fn a_row_you_read_elsewhere_stays_where_it_is_until_you_bring_things_in() {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut f = Followed::of(inbox(&[&a, &b], &[], &[]));
    f.after(|board| board.take(inbox(&[&b], &[&a], &[]), true));
    assert_eq!(f.keys(), keys(&[&a, &b]));
    assert!(
        !f.board.row(a.key()).unwrap().new_to_you(),
        "but it isn't new"
    );
    assert!(f.board.is_untidy(), "and can be moved to where it belongs");
    f.after(Board::bring_in);
    assert_eq!(f.keys(), keys(&[&b, &a]));
}

#[test]
fn not_looking_or_with_nothing_left_the_list_is_simply_fresh() {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut f = Followed::of(inbox(&[&a], &[], &[]));
    f.after(|board| board.take(inbox(&[&b, &a], &[], &[]), false));
    assert_eq!(f.keys(), keys(&[&b, &a]));
    f.after(|board| board.take(inbox(&[], &[], &[]), true));
    assert!(f.board.is_empty(), "nothing left to hold");
    f.after(|board| board.take(inbox(&[&a], &[], &[]), true));
    assert_eq!(f.keys(), keys(&[&a]), "and the first to come shows at once");
}

#[test]
fn what_you_finish_leaves_at_once_and_only_that() {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let all = inbox(&[&a, &b], &[&c], &[]);
    let mut f = Followed::of(all.clone());
    assert_eq!(f.board.after(&[a.key()]), Some(b.key()));
    f.after(|board| board.leave(&[a.key()]));
    assert_eq!(f.keys(), keys(&[&b, &c]));
    // Something else changed before client-core had finished it.
    f.after(|board| board.take(all, true));
    assert_eq!(f.keys(), keys(&[&b, &c]));
    assert_eq!(f.board.waiting(), 0, "it isn't news");
    f.board.answered(&[a.key()]);
    f.after(|board| board.take(inbox(&[&b], &[&c], &[]), true));

    assert_eq!(
        f.board.after(&[c.key()]),
        Some(b.key()),
        "the last: the one before"
    );
    f.after(|board| board.leave(&[c.key()]));
    assert_eq!(f.board.lines().len(), 2, "and its heading");
    f.after(|board| board.leave(&[b.key()]));
    assert!(f.board.is_empty());
    assert_eq!(f.board.after(&[b.key()]), None);
}

#[test]
fn finishing_the_last_one_brings_in_what_waited() {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut f = Followed::of(inbox(&[&a], &[], &[]));
    f.after(|board| board.take(inbox(&[&b, &a], &[], &[]), true));
    assert_eq!(f.board.waiting(), 1);
    f.after(|board| board.leave(&[a.key()]));
    assert_eq!(f.keys(), keys(&[&b]));
}

#[test]
fn undo_puts_a_row_back_where_it_was_and_nothing_else_in() {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let (d, new) = (mention("Ola", "d"), mention("Zed", "new"));
    let mut f = Followed::of(inbox(&[&a, &b, &c], &[&d], &[]));
    f.after(|board| board.leave(&[b.key(), d.key()]));
    f.board.answered(&[b.key(), d.key()]);
    f.after(|board| board.take(inbox(&[&new, &a, &b, &c], &[&d], &[]), true));
    f.after(|board| board.bring_back(&[b.key(), d.key()]));
    assert_eq!(f.keys(), keys(&[&a, &b, &c, &d]));
    assert_eq!(f.board.waiting(), 1, "the new one still waits");
}

#[test]
fn what_comes_later_is_under_the_new_and_is_no_news() {
    let (a, b, soon, late) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        waits("call", 5),
        waits("pay", 9),
    );
    let mut f = Followed::of(with_later(inbox(&[&a], &[&b], &[]), &[&soon]));
    assert_eq!(f.keys(), keys(&[&a, &soon, &b]));
    assert!(!f.board.row(soon.key()).unwrap().new_to_you());
    assert!(!f.board.is_untidy());
    // One more is no reason to say that something's new.
    f.after(|board| board.take(with_later(inbox(&[&a], &[&b], &[]), &[&soon, &late]), true));
    assert_eq!((f.board.waiting(), f.keys().len()), (0, 3));
    assert!(f.board.is_untidy());
    f.after(Board::bring_in);
    assert_eq!(f.keys(), keys(&[&a, &soon, &late, &b]));
    // With only that left there's nothing to hold still.
    let new = mention("Tom", "new");
    f.after(|board| board.leave(&keys(&[&a, &b])));
    f.after(|board| board.take(with_later(inbox(&[&new], &[], &[]), &[&soon]), true));
    assert_eq!(f.keys(), keys(&[&new, &soon]));
}

#[test]
fn a_conversation_you_opened_keeps_its_words_until_you_tidy_up() {
    let (talk, a) = (conversation("Ida", 1, Some("hey")), mention("Mira", "a"));
    let mut f = Followed::of(inbox(&[&talk, &a], &[], &[]));
    f.board.open(talk.key());
    f.after(|board| board.take(inbox(&[&a], &[], &[]), true));
    assert!(f.board.row(talk.key()).is_none(), "it needs nothing more");
    let shown = f.board.shown(talk.key()).expect("its words");
    assert!(!shown.new_to_you());
    assert!(f.board.is_untidy());
    f.after(Board::bring_in);
    assert_eq!(f.keys(), keys(&[&a]));
}

#[test]
fn the_time_at_the_end_of_a_row_is_short() {
    let tz = jiff::tz::TimeZone::UTC;
    // A Tuesday, 29 December 2026, 12:00.
    let now = 1_798_545_600_000;
    let ago = |minutes: i64| since(now - minutes * 60_000, now, &tz);
    let day = 24 * 60;
    assert_eq!(
        [0, 5, 59, 60, day - 1, day, 5 * day, 6 * day, 400 * day].map(ago),
        [
            "now",
            "5 min",
            "59 min",
            "1 h",
            "23 h",
            "Mon",
            "Thu",
            "23 Dec",
            "24 Nov 2025"
        ]
    );
}

#[test]
fn steps_stop_at_either_end() {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let board = Followed::of(inbox(&[&a], &[&b], &[])).board;
    assert_eq!(
        board.beside(Some(a.key()), 1),
        Some(b.key()),
        "over a heading"
    );
    assert_eq!(board.beside(Some(b.key()), 1), Some(b.key()));
    assert_eq!(board.beside(Some(a.key()), -1), Some(a.key()));
    assert_eq!(board.beside(None, 1), Some(a.key()));
    assert_eq!(Board::default().beside(None, 1), None);
}

fn said(row: &InboxRow) -> String {
    Words::of(row, false, OffsetDateTime::now_utc()).spoken(false, None)
}

#[test]
fn each_kind_says_who_what_and_where() {
    let mira = person("Mira");
    let says = |row: &InboxRow, expected: &str| assert_eq!(said(row), expected);
    says(
        &mention("Mira", "can you pick the cover?"),
        "Mira mentioned you in # design, Acme. can you pick the cover?",
    );
    let mut reply = message(&mira, "yes");
    (reply.seq, reply.thread_root) = (None, Some(MessageId::new()));
    let reply = InboxAbout::Message(Arc::new(item(reply, InboxKind::Reply)));
    says(
        &row(reply, place("design")),
        "Mira replied to you in a thread in # design, Acme. yes",
    );
    says(
        &reminder("Mira", "send the notes"),
        "Reminder due in # design, Acme. Mira: send the notes",
    );
    says(
        &conversation("Ida", 1, Some("hi")),
        "Ida · 1 new message. hi",
    );
    says(
        &friend_request("Ola"),
        "Ola wants to be friends. Answer on the Requests page",
    );
    let asks = InboxAbout::MessageRequest {
        channel: ChannelId::new(),
        from: person("Ola"),
    };
    says(
        &row(asks, None),
        "Ola wants to message you. Read it on the Requests page first",
    );
    says(
        &row(InboxAbout::Requests { count: 4 }, None),
        "4 requests waiting. People who want to message you or be friends",
    );
    let reports = InboxAbout::Reports {
        workspace: WorkspaceId::new(),
        name: "Acme".into(),
        open: 2,
    };
    says(
        &row(reports, None),
        "2 open reports in Acme. Waiting for a moderator",
    );
    says(
        &thread(Some(view(&mira, "the plan")), true, 3),
        "3 new replies to your message in # design, Acme. the plan",
    );
    says(
        &thread(Some(view(&mira, "the plan")), false, 1),
        "1 new reply in a thread you follow in # design, Acme. Mira: the plan",
    );
}

#[test]
fn a_mention_in_a_doc_says_who_the_page_and_the_line_as_it_was() {
    let plan = doc_mention(Some("Mira"), false, "- [ ] @offline brings potions");
    assert_eq!(
        said(&plan),
        "Mira mentioned you in Raid plan, Acme. - [ ] @offline brings potions"
    );
    let now = OffsetDateTime::now_utc();
    let face = Words::of(&plan, false, now).face;
    assert!(matches!(face, Face::Person(mira) if mira.display_name == "Mira"));
    assert_eq!(
        said(&doc_mention(Some("Mira"), true, "@offline which one?")),
        "Mira mentioned you in a comment in Raid plan, Acme. @offline which one?"
    );
    let nobodys = doc_mention(None, false, " ");
    assert_eq!(
        said(&nobodys),
        "Someone mentioned you in Raid plan, Acme. Open it to see it"
    );
    assert_eq!(Words::of(&nobodys, false, now).face, Face::Icon(Icon::Book));
}

#[test]
fn what_the_core_left_out_is_said_in_neutral_words() {
    assert_eq!(
        said(&conversation("Ida", 2, None)),
        "Ida · 2 new messages. Open it to read what's new"
    );
    let no_root = said(&thread(None, false, 2));
    assert!(
        no_root.ends_with("Its first message isn't shown here"),
        "{no_root}"
    );
    let mut gone = view(&person("Zed"), "");
    gone.deleted = true;
    let gone = said(&thread(Some(gone), false, 2));
    assert!(gone.ends_with(". Message deleted"), "{gone}");
    assert!(!gone.contains("Zed"), "nor who wrote it");
    // Words of only spaces are no words.
    assert!(said(&mention("Mira", " ")).ends_with(". Open it to see it"));
}

#[test]
fn news_of_an_event_has_its_time_and_nobodys_face() {
    let at = OffsetDateTime::now_utc() + time::Duration::days(3);
    let tz = jiff::tz::TimeZone::system();
    let when = crate::channel_events::words::moment(at, OffsetDateTime::now_utc(), &tz);
    let news = |kind, name: &str, deleted| {
        let mut m = message(&person("Mira"), "Event: its line");
        let event = crate::channel_events::testing::an_event(name, at);
        m.event = (!name.is_empty()).then(|| Box::new(event));
        m.deleted = deleted;
        let mut item = item(m, kind);
        item.event_at = Some(at);
        row(InboxAbout::Message(Arc::new(item)), place("design"))
    };
    let moved = news(InboxKind::EventMoved, "Board games", false);
    assert_eq!(
        said(&moved),
        format!(
            "Board games moved to {when} in # design, Acme. Open it to say whether you’re still coming"
        )
    );
    assert_eq!(
        Words::of(&moved, false, OffsetDateTime::now_utc()).face,
        Face::Icon(Icon::Calendar)
    );
    let off = said(&news(InboxKind::EventCancelled, "Board games", false));
    assert_eq!(
        off,
        format!("Board games is cancelled in # design, Acme. It was {when}")
    );
    // By someone you blocked, and not your plan any more.
    let nameless = said(&news(InboxKind::EventCancelled, "", false));
    assert!(
        nameless.starts_with("An event is cancelled in"),
        "{nameless}"
    );
    // Someone took it away: not a word of it, nor who made it.
    let gone = said(&news(InboxKind::EventRemoved, "", true));
    assert_eq!(
        gone,
        format!(
            "An event you were going to on {when} was removed in # design, Acme. \
             There’s nothing you need to do"
        )
    );
}

#[test]
fn an_event_coming_up_says_when_and_whether_youre_going() {
    let at = OffsetDateTime::now_utc() + time::Duration::minutes(10);
    let mut event = crate::channel_events::testing::an_event("Board games", at);
    if let Some(mine) = event.mine.as_mut() {
        mine.interested = true;
    }
    let about = InboxAbout::Event {
        event: Arc::new(event),
        item: None,
    };
    let said = said(&row(about, place("design")));
    assert!(
        said.starts_with("Coming up: Board games in # design, Acme. "),
        "{said}"
    );
    assert!(said.ends_with(" · Interested"), "{said}");
}

#[test]
fn an_event_without_a_name_is_still_told_of() {
    let at = OffsetDateTime::now_utc() + time::Duration::minutes(10);
    let about = InboxAbout::Event {
        event: Arc::new(crate::channel_events::testing::an_event("", at)),
        item: None,
    };
    let said = said(&row(about, place("design")));
    assert!(
        said.starts_with("An event starts soon in # design, Acme. "),
        "{said}"
    );
}

#[test]
fn a_screen_reader_hears_whether_its_new_and_when() {
    assert_eq!(
        Words::of(&mention("Mira", "hey"), false, OffsetDateTime::now_utc())
            .spoken(true, Some("5 minutes ago")),
        "New: Mira mentioned you in # design, Acme, 5 minutes ago. hey"
    );
}

struct Opened<'a> {
    page: Entity<ActivityPage>,
    cx: &'a mut VisualTestContext,
    asked: Rc<RefCell<Vec<ActivityEvent>>>,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Opened<'_> {
    /// Client-core has `inbox` while the window is in front.
    fn comes(&mut self, inbox: Arc<Inbox>) {
        let page = self.page.clone();
        (self.cx).update(|_, cx| page.update(cx, |p, cx| p.show(inbox, true, cx)));
        self.cx.run_until_parked();
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    /// The key's repeats while it's held down.
    fn holds(&mut self, key: &'static str) {
        let keystroke = Keystroke::parse(key).expect("a key");
        self.cx.simulate_event(KeyDownEvent {
            keystroke,
            is_held: true,
            prefer_character_input: false,
        });
        self.cx.run_until_parked();
    }

    fn click(&mut self, selector: &'static str) {
        let at = self.at(selector).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn at(&mut self, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
        (self.cx.debug_bounds(selector)).unwrap_or_else(|| panic!("{selector} isn't drawn"))
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    /// The names of the rows drawn.
    fn rows(&mut self) -> Vec<String> {
        let tree = self.tree();
        let rows = tree.with_role("ListItem");
        rows.iter().filter_map(|n| n.label.clone()).collect()
    }

    /// The name of the row the keys are on, as a screen reader has it.
    fn on(&mut self) -> Option<String> {
        let tree = self.tree();
        let key = tree.active.clone()?;
        (tree.nodes.iter().find(|n| n.key == key)).and_then(|n| n.label.clone())
    }

    fn asks(&self) -> Vec<ActivityEvent> {
        self.asked.take()
    }
}

/// The page with `inbox`, the keys on its list.
fn open(cx: &mut TestAppContext, inbox: Arc<Inbox>) -> Opened<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let handle = crate::job::Jobs::on(rt.handle());
    let (page, cx) = cx.add_window_view(move |_, cx| {
        let mut page = ActivityPage::new(handle, client, Theme::load(false), cx);
        page.show(inbox, false, cx);
        page.opened(cx);
        page
    });
    let asked: Rc<RefCell<Vec<ActivityEvent>>> = Rc::default();
    let log = asked.clone();
    cx.update(|window, cx| {
        cx.subscribe(&page, move |_, event: &ActivityEvent, _| {
            log.borrow_mut().push(event.clone())
        })
        .detach();
        window.focus(&gpui::Focusable::focus_handle(page.read(cx), cx), cx);
    });
    cx.run_until_parked();
    Opened {
        page,
        cx,
        asked,
        _rt: rt,
        _dir: dir,
    }
}

#[gpui::test]
fn the_keys_go_through_the_rows_and_a_screen_reader_follows(cx: &mut TestAppContext) {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut o = open(cx, inbox(&[&a, &b], &[&c], &[]));
    let starts = |o: &mut Opened<'_>, with: &str| {
        let on = o.on().expect("the keys are on a row");
        assert!(on.starts_with(with), "{on}");
    };
    starts(&mut o, "New: Mira mentioned you");
    o.press("down");
    starts(&mut o, "New: Ida");
    o.press("down");
    starts(&mut o, "Tom mentioned you");
    o.press("down");
    starts(&mut o, "Tom mentioned you");
    o.press("home");
    starts(&mut o, "New: Mira");
    o.press("end");
    starts(&mut o, "Tom");
    let tree = o.tree();
    assert_eq!(tree.labelled("What needs you").role, "List");
    let headings = tree.with_role("Heading");
    let headings: Vec<_> = headings.iter().filter_map(|n| n.label.as_deref()).collect();
    assert_eq!(headings, ["For you", "New", "Seen, not done"]);
    assert_eq!(tree.labelled("Done: Mira mentioned you").role, "Button");
}

#[gpui::test]
fn enter_and_a_click_open_the_row(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    o.press("down enter");
    assert_eq!(o.asks(), [ActivityEvent::Open(b)]);
    o.click("activity-row-1");
    assert_eq!(o.asks(), [ActivityEvent::Open(a)]);
    assert!(
        o.on().unwrap().contains("Mira"),
        "the keys are where you clicked"
    );
}

#[gpui::test]
fn done_leaves_at_once_and_the_keys_are_on_the_next(cx: &mut TestAppContext) {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut o = open(cx, inbox(&[&a, &b, &c], &[], &[]));
    o.press("e");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![a])]);
    assert_eq!(o.rows().len(), 2);
    assert!(o.on().unwrap().contains("Ida"));
    // By its button, further down: only that, not also opened.
    o.click("activity-done-2");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![c])]);
    assert!(o.on().unwrap().contains("Ida"), "the last: the one before");
    o.press("e");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![b])]);
    // Empty, and the keys still have a place.
    let tree = o.tree();
    assert_eq!(
        tree.labelled("Nothing needs you. That's as of when you were last connected.")
            .role,
        "Status"
    );
    let list = tree.labelled("What needs you").key.clone();
    assert_eq!(tree.focus, Some(list));
    o.press("e enter down up");
    assert_eq!(o.asks(), []);
}

#[gpui::test]
fn done_with_all_seen_finishes_only_those(cx: &mut TestAppContext) {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut o = open(cx, inbox(&[&a], &[&b, &c], &[]));
    o.click("activity-finish-seen");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![b, c])]);
    assert_eq!(o.rows().len(), 1);
    assert!(o.on().unwrap().contains("Mira"));
}

#[gpui::test]
fn whats_new_waits_so_nothing_moves_under_the_pointer(cx: &mut TestAppContext) {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    let (first, second) = (o.at("activity-row-1"), o.at("activity-done-2"));
    o.comes(inbox(&[&c, &b], &[], &[]));
    assert_eq!(
        (o.at("activity-row-1"), o.at("activity-done-2")),
        (first, second)
    );
    let rows = o.rows();
    assert_eq!(rows[0], GONE, "{rows:?}");
    assert!(rows[1].contains("Ida"));
    // Neither opens or finishes anything it no longer shows.
    o.press("enter");
    assert_eq!(o.asks(), [ActivityEvent::Say(GONE)]);

    o.tree().labelled("Show what's new, 1 new");
    o.click("activity-fresh");
    let rows = o.rows();
    assert!(
        rows[0].contains("Tom") && rows[1].contains("Ida"),
        "{rows:?}"
    );
    assert!(o.on().unwrap().contains("Tom"));
    assert!(o.cx.debug_bounds("activity-fresh").is_none());
}

#[gpui::test]
fn up_from_the_top_brings_in_whats_new(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    o.comes(inbox(&[&b, &a], &[], &[]));
    assert_eq!(o.rows().len(), 1);
    o.press("up");
    assert_eq!(o.rows().len(), 2);
    assert!(o.on().unwrap().contains("Ida"));
}

#[gpui::test]
fn a_row_read_meanwhile_moves_to_seen_when_you_tidy_up(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    assert!(o.cx.debug_bounds("activity-fresh").is_none());
    o.comes(inbox(&[&b], &[&a], &[]));
    assert!(
        o.rows()[0].starts_with("Mira mentioned you"),
        "read, in its place"
    );
    o.click("activity-fresh");
    let rows = o.rows();
    assert!(
        rows[0].contains("Ida") && rows[1].contains("Mira"),
        "{rows:?}"
    );
    o.tree().labelled("Seen, not done");
    assert!(o.cx.debug_bounds("activity-fresh").is_none());
}

#[gpui::test]
fn done_on_a_row_that_went_only_takes_its_place_away(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    o.comes(inbox(&[&b], &[], &[]));
    o.tree().labelled("Tidy up: put every row where it belongs");
    o.press("e");
    assert_eq!(o.asks(), []);
    assert_eq!(o.rows().len(), 1);
    assert!(o.on().unwrap().contains("Ida"));
    // It may need you again.
    o.comes(inbox(&[&a, &b], &[], &[]));
    o.tree().labelled("Show what's new, 1 new");
}

#[gpui::test]
fn clearing_a_reminder_offline_says_why_not_and_leaves_it(cx: &mut TestAppContext) {
    let (a, b) = (reminder("Mira", "notes"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    o.press("e");
    let [ActivityEvent::Say(words)] = o.asks()[..] else {
        panic!("only said so");
    };
    assert!(words.contains("needs a connection"), "{words}");
    assert_eq!(o.rows().len(), 2);
}

#[gpui::test]
fn a_request_is_answered_not_done(cx: &mut TestAppContext) {
    let a = friend_request("Ola");
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    assert!(
        o.cx.debug_bounds("activity-done-1").is_none(),
        "no button for it"
    );
    o.press("e");
    let [ActivityEvent::Say(words)] = o.asks()[..] else {
        panic!("only said so");
    };
    assert_eq!(words, "Accept or decline it on the Requests page.");
    assert_eq!(o.rows().len(), 1);
}

#[gpui::test]
fn before_the_list_is_there_it_says_loading(cx: &mut TestAppContext) {
    let mut o = open(cx, inbox(&[], &[], &[]));
    let page = o.page.clone();
    o.cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.ready = false;
            cx.notify()
        })
    });
    o.cx.run_until_parked();
    assert!(!o.tree().has("Status", "Loading…"), "too soon");
    o.cx.executor().advance_clock(crate::ui::waiting::SLOW);
    o.cx.run_until_parked();
    assert_eq!(o.tree().labelled("Loading…").role, "Status");
}

#[gpui::test]
fn of_five_hundred_rows_only_those_in_view_are_drawn(cx: &mut TestAppContext) {
    let rows: Vec<InboxRow> = (0..500)
        .map(|n| mention("Mira", &format!("n{n}")))
        .collect();
    let mut o = open(cx, inbox(&rows.iter().collect::<Vec<_>>(), &[], &[]));
    let drawn = o.rows().len();
    assert!((5..60).contains(&drawn), "{drawn}");
    o.press("end");
    assert!(o.on().unwrap().ends_with("n499"));
    // Arrivals and finishing don't move what's in view.
    let before = o.at("activity-row-499");
    let mut now: Vec<&InboxRow> = rows.iter().collect();
    let new = mention("Ida", "new");
    now.insert(0, &new);
    o.comes(inbox(&now, &[], &[]));
    assert_eq!(o.at("activity-row-499"), before);
    o.press("e");
    assert!(o.on().unwrap().ends_with("n498"));
}

#[gpui::test]
fn a_settled_list_keeps_the_row_at_the_top_of_the_view(cx: &mut TestAppContext) {
    let rows: Vec<InboxRow> = (0..100)
        .map(|n| mention("Mira", &format!("n{n}")))
        .collect();
    let all: Vec<&InboxRow> = rows.iter().collect();
    let mut o = open(cx, inbox(&all, &[], &[]));
    o.press("end");
    let before = o.at("activity-row-100");
    let new = mention("Ida", "new");
    let mut now = all.clone();
    now.insert(0, &new);
    // The window isn't in front, so it's simply fresh.
    let (page, fresh) = (o.page.clone(), inbox(&now, &[], &[]));
    o.cx.update(|_, cx| page.update(cx, |p, cx| p.show(fresh, false, cx)));
    o.cx.run_until_parked();
    assert_eq!(o.at("activity-row-101"), before);
    assert!(
        o.on().unwrap().ends_with("n99"),
        "the keys stay on their row"
    );
}

#[gpui::test]
fn in_a_narrow_window_every_part_of_a_row_is_inside_it(cx: &mut TestAppContext) {
    let long = "a very long message that can't possibly fit on one line of a narrow window";
    let a = mention("Someone With An Unusually Long Name", long);
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    o.cx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(400.0)));
    o.cx.run_until_parked();
    let (row, done) = (o.at("activity-row-1"), o.at("activity-done-1"));
    assert!(row.right() <= gpui::px(360.0), "{row:?}");
    assert!(done.right() <= row.right(), "{done:?} in {row:?}");
}

#[gpui::test]
fn in_a_narrow_list_the_place_has_its_own_line(cx: &mut TestAppContext) {
    let rows: Vec<InboxRow> = (0..60).map(|n| mention("Mira", &format!("n{n}"))).collect();
    let mut o = open(cx, inbox(&rows.iter().collect::<Vec<_>>(), &[], &[]));
    let low = o.at("activity-row-1").size.height;
    assert!(o.cx.debug_bounds("activity-place-1").is_none());
    let page = o.page.clone();
    let is_wide = |o: &mut Opened<'_>, width| {
        (o.cx).update(|_, cx| {
            page.update(cx, |p, cx| {
                p.is_as_wide_as(width);
                cx.notify();
            })
        });
        o.cx.run_until_parked();
    };
    is_wide(&mut o, 420.0);
    let row = o.at("activity-row-1");
    let place = o.at("activity-place-1");
    assert!(row.size.height > low);
    assert!(
        place.top() >= row.top() && place.bottom() <= row.bottom(),
        "{place:?} in {row:?}"
    );
    // The keys still get to the last, and it's in view.
    o.press("end");
    assert!(o.on().unwrap().ends_with("n59"));
    let last = o.at("activity-row-60");
    let list = o.at("activity-list");
    assert!(last.bottom() <= list.bottom(), "{last:?} in {list:?}");
    is_wide(&mut o, 800.0);
    assert_eq!(o.at("activity-row-60").size.height, low);
}

#[gpui::test]
fn what_comes_later_says_when_and_cant_be_done_yet(cx: &mut TestAppContext) {
    let soon = waits("call the bank", 5);
    let mut o = open(cx, with_later(inbox(&[], &[], &[]), &[&soon]));
    let row = o.on().expect("the keys are on it");
    assert!(!row.starts_with("New") && row.contains(", at "), "{row}");
    assert!(o.cx.debug_bounds("activity-done-1").is_none());
    o.press("e");
    assert!(matches!(o.asks()[..], [ActivityEvent::Say(_)]));
    o.press("enter");
    assert!(matches!(o.asks()[..], [ActivityEvent::Open(_)]));
}

#[gpui::test]
fn the_keys_are_on_nothing_that_just_came_in(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    o.comes(inbox(&[&b, &a], &[], &[]));
    // The last one listed: what waited comes in where it was.
    o.press("e");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![a])]);
    assert_eq!(o.rows().len(), 1);
    assert_eq!(o.on(), None);
    o.press("e enter");
    assert_eq!(o.asks(), []);
    // Still so when more comes, until you go to a row.
    o.comes(inbox(&[&b], &[], &[]));
    assert_eq!(o.on(), None);
    o.press("down");
    assert!(o.on().unwrap().contains("Ida"));
    o.press("e");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![b])]);
}

#[gpui::test]
fn nor_when_the_last_one_was_finished_elsewhere(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a], &[], &[]));
    o.comes(inbox(&[&b], &[], &[]));
    assert!(o.rows()[0].contains("Ida"), "nothing left to hold still");
    assert_eq!(o.on(), None);
    o.press("e enter");
    assert_eq!(o.asks(), []);
    o.press("up");
    assert!(o.on().unwrap().contains("Ida"));
}

#[gpui::test]
fn holding_e_finishes_one(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a, &b], &[], &[]));
    o.press("e");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![a])]);
    o.holds("e");
    assert_eq!(o.asks(), []);
    assert!(o.on().unwrap().contains("Ida"));
}

#[gpui::test]
fn e_and_enter_act_only_on_a_row_drawn_as_chosen(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a], &[&b], &[]));
    crate::form::testing::step(o.cx);
    let tree = o.tree();
    let button = tree.labelled("Done with all seen").key.clone();
    assert_eq!(tree.focus, Some(button));
    assert_eq!(o.on(), None, "no row is drawn as chosen");
    o.press("e enter");
    assert!(
        !o.asks()
            .iter()
            .any(|ask| *ask == ActivityEvent::Open(a.clone())
                || *ask == ActivityEvent::Finish(vec![a.clone()])),
        "neither is for the row the keys were on"
    );
}

#[gpui::test]
fn done_with_all_seen_leaves_what_you_marked_unread(cx: &mut TestAppContext) {
    let (a, b, c) = (
        mention("Mira", "a"),
        mention("Ida", "b"),
        mention("Tom", "c"),
    );
    let mut o = open(cx, inbox(&[], &[&a, &b, &c], &[]));
    // Mira's is marked unread, Tom's finished elsewhere: both in their places.
    o.comes(inbox(&[&a], &[&b], &[]));
    assert_eq!(o.rows().len(), 3);
    o.click("activity-finish-seen");
    assert_eq!(o.asks(), [ActivityEvent::Finish(vec![b])]);
    let rows = o.rows();
    assert_eq!(rows.len(), 1, "Tom's place went along: {rows:?}");
    assert!(rows[0].starts_with("New: Mira"));
    assert!(o.cx.debug_bounds("activity-finish-seen").is_none());
}

#[gpui::test]
fn done_with_all_seen_isnt_offered_with_nothing_to_finish(cx: &mut TestAppContext) {
    let (a, b) = (mention("Mira", "a"), mention("Ida", "b"));
    let mut o = open(cx, inbox(&[&a], &[&b], &[]));
    assert!(o.cx.debug_bounds("activity-finish-seen").is_some());
    o.comes(inbox(&[&a], &[], &[]));
    assert_eq!(o.rows()[1], GONE);
    assert!(o.cx.debug_bounds("activity-finish-seen").is_none());
}
