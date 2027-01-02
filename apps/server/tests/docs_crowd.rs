//! Many who have docs open at once (`docs.live.v1`, docs/plans/2026-12-27-docs.md): what a device
//! is told fits in a frame, or its app would end the connection, and nobody's left uncounted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashSet;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{self, Receiver, UnboundedReceiver};
use yapp_domain::{DocEdit, DocEditId, DocId, Presence, SessionId, UserId, WorkspaceId};
use yapp_protocol::docs_live::{DocEditedDto, DocSelection};
use yapp_protocol::gateway::{MAX_FRAME_BYTES, ServerFrame};
use yapp_server::hub::{
    Blocks, DocCompany, DocsDue, EncodedFrame, Hub, KillSwitch, Opening, Registration,
};

/// Most that are named.
const NAMED: usize = 50;

struct Crowd {
    hub: Hub,
    due: UnboundedReceiver<DocsDue>,
    workspace: WorkspaceId,
}

impl Crowd {
    fn new() -> Crowd {
        let hub = Hub::new(256);
        let (tx, due) = mpsc::unbounded_channel();
        hub.on_docs_due(tx);
        Crowd {
            hub,
            due,
            workspace: WorkspaceId::new(),
        }
    }

    /// `user`'s device `session` is connected, with an app that types together.
    fn connect(&self, user: UserId, session: SessionId, blocks: Blocks) -> Receiver<EncodedFrame> {
        let (tx, rx) = mpsc::channel(256);
        let conn = self.hub.next_conn_id();
        self.hub.register(Registration {
            conn,
            user,
            session,
            channels: vec![],
            channels_as_of: Instant::now(),
            tx,
            kill: KillSwitch::new(),
            chosen: Presence::Online.into(),
            presence_rev: 0,
            blocks,
            wants_presence: false,
            wants_voice: false,
            wants_typing: false,
            wants_directory: false,
            wants_calls: false,
            wants_threads: false,
            wants_thread_follows: false,
            wants_forums: false,
            wants_moderation: false,
            wants_reminders: false,
            wants_account: false,
            wants_profile_extras: false,
            wants_dm_requests: false,
            wants_voice_pings: false,
            wants_friends: false,
            wants_direct_calls: false,
            wants_inbox: false,
            wants_voice_host: false,
            wants_soundboard: false,
            wants_thrown: false,
            wants_terminals: false,
            wants_company: false,
            wants_asides: false,
            wants_passkeys: false,
            wants_events: false,
            wants_panels: false,
            wants_later: false,
            wants_games_together: false,
            wants_games_score: false,
            wants_live_lines: false,
        });
        self.hub.speaks_docs(conn);
        rx
    }

    fn open(&self, doc: DocId, user: UserId, session: SessionId, may_change: bool) -> DocCompany {
        let opening = Opening {
            user,
            session,
            workspace: self.workspace,
            doc,
            may_change,
            asked: Instant::now(),
        };
        self.hub.open_doc(opening, 0).unwrap()
    }

    /// Somebody new has `doc` open and shows there, as they wrote, with a cursor.
    fn comes(&self, doc: DocId, may_change: bool, number: u64) -> UserId {
        let user = UserId::new();
        self.comes_as(doc, user, SessionId::new(), may_change, number);
        user
    }

    /// The same for `user`, on their device `session`.
    fn comes_as(
        &self,
        doc: DocId,
        user: UserId,
        session: SessionId,
        may_change: bool,
        number: u64,
    ) {
        self.open(doc, user, session, may_change);
        let edit = DocEditedDto {
            number,
            id: DocEditId::new(),
            user_id: Some(user),
            edit: DocEdit::replacing(0, 0, "a"),
        };
        let at = DocSelection { from: 1, to: 1 };
        self.hub.doc_edited(doc, edit, Some((session, Some(at))));
    }

    /// Everything that waits is told, but for who has been away for long.
    fn time_goes_by(&mut self) {
        while let Ok(due) = self.due.try_recv() {
            if due.after < Duration::from_secs(5) {
                self.hub.doc_due(due);
            }
        }
    }
}

fn told(rx: &mut Receiver<EncodedFrame>) -> Vec<ServerFrame> {
    let mut frames = Vec::new();
    while let Ok(text) = rx.try_recv() {
        assert!(text.len() <= MAX_FRAME_BYTES, "{} bytes", text.len());
        frames.extend(ServerFrame::decode(&text).unwrap());
    }
    frames
}

#[test]
fn a_page_a_thousand_have_open_is_told_in_frames_that_fit() {
    let mut crowd = Crowd::new();
    let doc = DocId::new();
    let (you, session) = (UserId::new(), SessionId::new());
    let (readers, writers) = (100, 1_100);
    let blocked = crowd.comes(doc, true, 1);
    // One who shows as offline: `open` alone doesn't show them, without a connection.
    let hides = UserId::new();
    crowd.open(doc, hides, SessionId::new(), true);
    let blocks = Blocks {
        made: HashSet::from([blocked]),
        against: HashSet::new(),
    };
    let mut yours = crowd.connect(you, session, blocks);
    for n in 0..readers {
        crowd.comes(doc, false, n + 2);
    }
    let first = crowd.open(doc, you, session, false).people;
    assert_eq!(first.people.len(), NAMED);
    assert_eq!(first.more as usize, readers as usize + 1 - NAMED);
    assert!(first.people.iter().any(|p| p.user_id == you));
    let writing: Vec<UserId> = (0..writers)
        .map(|n| crowd.comes(doc, true, readers + n + 2))
        .collect();
    let began = Instant::now();
    crowd.time_goes_by();
    // Only against work that grows out of hand, such as frames written for each person anew. In
    // a release build, one edit told to 1,200 connected readers took 18 ms while every two of
    // them were compared, and 0.5 ms since those with a block are looked up once.
    assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());

    let (mut people, mut cursors) = (None, HashSet::new());
    for frame in told(&mut yours) {
        match frame {
            ServerFrame::DocPeople(now) => people = Some(now.people),
            ServerFrame::DocCursors(now) => {
                cursors.extend(now.cursors.into_iter().map(|c| c.user_id));
            }
            _ => {}
        }
    }
    let people = people.expect("doc.people");
    let named: Vec<UserId> = people.people.iter().map(|p| p.user_id).collect();
    assert_eq!(named[..NAMED - 1], writing[..NAMED - 1], "who writes first");
    assert_eq!(named[NAMED - 1], you, "and always you");
    assert_eq!(
        people.more as usize,
        readers as usize + writing.len() + 1 - NAMED,
        "not whom you blocked, nor who hides"
    );
    let all: HashSet<UserId> = writing.into_iter().collect();
    assert_eq!(cursors, all, "every cursor is told");
}

/// What's told of edits and of cursors, as it was written.
fn news(rx: &mut Receiver<EncodedFrame>) -> Vec<EncodedFrame> {
    let frames = std::iter::from_fn(|| rx.try_recv().ok());
    let is_news = |text: &EncodedFrame| {
        let frame = ServerFrame::decode(text).unwrap();
        matches!(
            frame,
            Some(ServerFrame::DocEdited(_) | ServerFrame::DocCursors(_))
        )
    };
    frames.filter(is_news).collect()
}

#[test]
fn news_is_written_once_for_all_who_block_nobody_there() {
    let mut crowd = Crowd::new();
    let doc = DocId::new();
    let elsewhere = Blocks {
        made: HashSet::from([UserId::new()]),
        against: HashSet::from([UserId::new()]),
    };
    let readers = [Blocks::default(), Blocks::default(), elsewhere].map(|blocks| {
        let (user, session) = (UserId::new(), SessionId::new());
        let rx = crowd.connect(user, session, blocks);
        crowd.open(doc, user, session, false);
        rx
    });
    crowd.time_goes_by();
    crowd.comes(doc, true, 1);
    crowd.time_goes_by();
    let [first, others @ ..] = readers.map(|mut rx| news(&mut rx));
    assert_eq!(first.len(), 2, "the edit and the cursor");
    for other in others {
        let places = |frames: &[EncodedFrame]| -> Vec<*const u8> {
            frames.iter().map(|text| text.as_str().as_ptr()).collect()
        };
        assert_eq!(places(&other), places(&first), "the very same memory");
    }
}

#[test]
fn a_block_hides_both_ways_when_only_one_of_the_two_is_connected() {
    for you_blocked in [true, false] {
        let mut crowd = Crowd::new();
        let doc = DocId::new();
        let (you, session) = (UserId::new(), SessionId::new());
        let them = crowd.comes(doc, true, 1);
        let one = HashSet::from([them]);
        let (made, against) = match you_blocked {
            true => (one, HashSet::new()),
            false => (HashSet::new(), one),
        };
        let mut yours = crowd.connect(you, session, Blocks { made, against });
        crowd.open(doc, you, session, false);
        let other = crowd.comes(doc, true, 2);
        crowd.time_goes_by();
        let (mut authors, mut cursors) = (Vec::new(), Vec::new());
        for frame in told(&mut yours) {
            match frame {
                ServerFrame::DocEdited(now) => {
                    authors.extend(now.edits.into_iter().map(|e| e.user_id));
                }
                ServerFrame::DocCursors(now) => {
                    cursors.extend(now.cursors.into_iter().map(|c| c.user_id));
                }
                ServerFrame::DocPeople(now) => {
                    assert!(now.people.people.iter().all(|p| p.user_id != them));
                }
                _ => {}
            }
        }
        assert!(!authors.contains(&Some(them)), "{authors:?}");
        assert!(authors.contains(&Some(other)), "{authors:?}");
        assert_eq!(cursors, [other]);
    }
}

#[test]
fn a_list_with_many_docs_open_by_many_fits() {
    let mut crowd = Crowd::new();
    let (you, session) = (UserId::new(), SessionId::new());
    let mut yours = crowd.connect(you, session, Blocks::default());
    let docs: Vec<DocId> = (0..400).map(|_| DocId::new()).collect();
    for (doc, n) in docs.iter().flat_map(|doc| (1..=30).map(move |n| (*doc, n))) {
        crowd.comes(doc, true, n);
    }
    let watch = |sees: &[DocId]| {
        let (sees, asked) = (sees.iter().copied().collect(), Instant::now());
        let who = (you, session);
        assert!(crowd.hub.watch_docs(who, crowd.workspace, sees, asked));
    };
    let open = |rx: &mut Receiver<EncodedFrame>| {
        let lists = told(rx).into_iter().filter_map(|frame| match frame {
            ServerFrame::DocsOpen(now) => Some(now.docs),
            _ => None,
        });
        lists.collect::<Vec<_>>().pop().expect("docs.open")
    };
    watch(&docs);
    crowd.time_goes_by();
    let all = open(&mut yours);
    assert!(all.len() >= 200, "as many as a workspace shows one person");
    for doc in &all {
        assert_eq!(doc.people.len() + doc.more as usize, 30);
        assert!(!doc.people.is_empty());
    }
    // With few, everyone is named.
    let watch_few = (docs[..3].iter().copied().collect(), Instant::now());
    let who = (you, session);
    assert!((crowd.hub).watch_docs(who, crowd.workspace, watch_few.0, watch_few.1));
    crowd.time_goes_by();
    let few = open(&mut yours);
    assert_eq!(few.len(), 3);
    assert!(
        few.iter()
            .all(|doc| (doc.people.len(), doc.more) == (30, 0))
    );
}

#[test]
fn a_list_leaves_out_whom_you_have_a_block_with_and_counts_nobody_twice() {
    for you_blocked in [true, false] {
        let mut crowd = Crowd::new();
        let [theirs, shared, others] = std::array::from_fn(|_| DocId::new());
        let (you, session) = (UserId::new(), SessionId::new());
        let (them, their_session) = (UserId::new(), SessionId::new());
        // Only your side is connected, and someone you have a block with isn't there at all.
        let both = HashSet::from([them, UserId::new()]);
        let (made, against) = match you_blocked {
            true => (both, HashSet::new()),
            false => (HashSet::new(), both),
        };
        let mut yours = crowd.connect(you, session, Blocks { made, against });
        for doc in [theirs, shared] {
            crowd.comes_as(doc, them, their_session, true, 1);
        }
        for n in 0..60 {
            crowd.comes(shared, true, n + 2);
            crowd.comes(others, true, n + 2);
        }
        let all = HashSet::from([theirs, shared, others]);
        let who = (you, session);
        assert!((crowd.hub).watch_docs(who, crowd.workspace, all, Instant::now()));
        crowd.time_goes_by();
        let mut lists = told(&mut yours)
            .into_iter()
            .filter_map(|frame| match frame {
                ServerFrame::DocsOpen(now) => Some(now.docs),
                _ => None,
            });
        let list = lists.next_back().expect("docs.open");
        let ids: HashSet<DocId> = list.iter().map(|doc| doc.doc_id).collect();
        assert_eq!(
            ids,
            HashSet::from([shared, others]),
            "not where only they are"
        );
        for doc in list {
            assert!(!doc.people.contains(&them));
            assert_eq!(doc.people.len() + doc.more as usize, 60);
        }
    }
}
