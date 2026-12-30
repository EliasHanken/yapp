//! Mentions in docs, in Activity: asked for, seen, finished and put back, with a server that
//! answers as told.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use yapp_domain::{DocCommentId, DocMentionId};
use yapp_protocol::docs_comments::{DocMentionDto, DocMentionsResponse};

use super::super::testing::{Asked, doc_mention};
use super::*;

const MENTIONS: &str = "GET /v1/account/doc-mentions";
const TOLD: &str = "PUT /v1/account/doc-mentions";

/// A server with Activity, nothing in it, and these mentions in docs.
#[derive(Default)]
struct Docs {
    mentions: Mutex<Vec<DocMentionDto>>,
    /// What it answers to one that's finished or put back, if not that it's done.
    refuses: Mutex<Option<u16>>,
    broken: AtomicBool,
}

impl Docs {
    fn answer(&self, asked: &Asked) -> (u16, String) {
        if asked.what.starts_with(LIST) {
            return (200, listing(&[]));
        }
        if asked.what == "GET /v1/account/blocks" {
            return (200, r#"{"users":[]}"#.into());
        }
        let mut mentions = self.mentions.lock().unwrap();
        if asked.what == MENTIONS {
            if self.broken.load(Ordering::SeqCst) {
                return (503, "{}".into());
            }
            let mentions = mentions.clone();
            let answer = serde_json::to_string(&DocMentionsResponse { mentions });
            return (200, answer.unwrap());
        }
        if let Some(status) = *self.refuses.lock().unwrap() {
            return (status, "{}".into());
        }
        let id = asked.what.strip_prefix(TOLD).unwrap();
        let id: DocMentionId = id.trim_start_matches('/').parse().unwrap();
        let told = mentions.iter_mut().find(|m| m.id == id).unwrap();
        told.done = asked.body.contains("true");
        (204, String::new())
    }
}

struct InDocs {
    f: Fx,
    docs: Arc<Docs>,
    server: FakeServer,
}

/// Bob mentioned you twice in docs of Acme; the later one is in a comment.
async fn mentioned() -> InDocs {
    let ws = workspace("Acme", 1);
    let bob = user("bob");
    let docs = Arc::new(Docs::default());
    let (one, mut two) = (doc_mention(ws.id, &bob, 1), doc_mention(ws.id, &bob, 2));
    (two.doc_id, two.thread) = (one.doc_id, Some(DocCommentId::new()));
    *docs.mentions.lock().unwrap() = vec![two, one];
    let answers = docs.clone();
    let server = FakeServer::start(move |asked| answers.answer(asked)).await;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    InDocs { f, docs, server }
}

impl InDocs {
    fn client(&self) -> &ClientHandle {
        &self.f.client
    }

    /// Connect, to a server that has comments in docs or not, with what listens and asks.
    fn connect(&self, has: bool) {
        let sh = &self.client().shared;
        sh.server_doc_comments.store(has, Ordering::Relaxed);
        tokio::spawn(watch(sh.clone(), sh.events.subscribe()));
        connect(self.client(), true);
    }

    /// The later one, then the first.
    fn keys(&self) -> [InboxKey; 2] {
        let mentions = self.docs.mentions.lock().unwrap();
        [&mentions[0], &mentions[1]].map(|m| InboxKey::DocMention(m.id))
    }

    fn new_rows(&self) -> Vec<InboxKey> {
        self.client()
            .inbox()
            .new
            .iter()
            .map(InboxRow::key)
            .collect()
    }

    fn seen(&self) -> Vec<InboxKey> {
        (self.client().inbox().seen.iter().map(InboxRow::key)).collect()
    }

    fn asked(&self) -> usize {
        self.server.bodies(MENTIONS).len()
    }

    /// Whether both are there.
    async fn come(&self) {
        let keys = self.keys();
        assert!(
            eventually(|| self.new_rows() == keys).await,
            "{:?}",
            self.new_rows()
        );
    }
}

#[tokio::test]
async fn mentions_in_docs_come_with_the_connection_and_with_each_new_one() {
    let d = mentioned().await;
    let [two, one] = d.keys();
    let later = d.docs.mentions.lock().unwrap().remove(0);
    d.connect(true);
    assert!(eventually(|| d.new_rows() == [one]).await);
    assert_eq!(d.client().inbox().number(), 1);
    d.docs.mentions.lock().unwrap().insert(0, later);
    crate::live_docs::comments::mentions_changed(&d.client().shared);
    assert!(eventually(|| d.new_rows() == [two, one]).await);
}

#[tokio::test]
async fn an_older_server_isnt_asked_and_whats_held_of_docs_goes() {
    let d = mentioned().await;
    let sh = &d.client().shared;
    // It had them when last heard from.
    let mentions = d.docs.mentions.lock().unwrap().clone();
    sh.inbox.on.store(true, Ordering::Relaxed);
    sh.hold_doc_mentions(mentions);
    assert_eq!(d.new_rows(), d.keys());
    d.connect(false);
    assert!(eventually(|| d.new_rows().is_empty()).await);
    crate::live_docs::comments::mentions_changed(sh);
    let _ = sh.events.send(ClientEvent::BlocksChanged);
    assert!(eventually(|| !d.server.bodies(LIST).is_empty()).await);
    d.client().refresh_doc_mentions().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.asked(), 0);
    assert!(sh.cache.pref("doc_mentions").unwrap().is_none(), "nor kept");
}

#[tokio::test]
async fn while_mentions_in_docs_cant_be_fetched_the_rest_works_and_theyre_asked_for_again() {
    let d = mentioned().await;
    d.docs.broken.store(true, Ordering::SeqCst);
    let c = d.client();
    let held = item(message(d.f.channel, &d.f.bob, 5));
    let id = held.message.id;
    was_listed(c, held).await;
    assert_eq!(new_ids(c), [id]);
    d.connect(true);
    assert!(eventually(|| d.asked() >= 2).await, "again after a while");
    assert!(new_ids(c).is_empty(), "the server's own list was read");
    c.refresh_inbox().await.expect("the rest was read");
    d.docs.broken.store(false, Ordering::SeqCst);
    d.come().await;
}

#[tokio::test]
async fn one_you_looked_at_is_seen_and_stays_so() {
    let d = mentioned().await;
    let c = d.client();
    d.connect(true);
    d.come().await;
    let [two, one] = d.keys();
    let doc = d.docs.mentions.lock().unwrap()[0].clone();
    c.saw_doc_mentions(doc.doc_id, None);
    assert_eq!(
        (d.new_rows(), d.seen()),
        (vec![two], vec![one]),
        "the page's"
    );
    assert_eq!(c.inbox().number(), 1);
    c.saw_doc_mentions(doc.doc_id, doc.thread);
    assert_eq!((d.new_rows(), d.seen()), (vec![], vec![two, one]));

    // Also once it's read again, and after a restart.
    let before = d.asked();
    c.shared.inbox.want_doc_mentions();
    assert!(eventually(|| d.asked() > before).await);
    assert_eq!(d.seen(), [two, one]);
    c.shared.cache.set_pref("after", "it").await.unwrap();
    let again = InboxState::restored(&c.shared.cache);
    let rows: Vec<bool> = again.docs().open().map(|(_, seen)| seen).collect();
    assert_eq!(rows, [true, true]);
}

#[tokio::test]
async fn done_and_undo_reach_the_server_one_after_the_other() {
    let d = mentioned().await;
    let c = d.client();
    d.connect(true);
    d.come().await;
    let [two, one] = d.keys();
    let undo = c.finish_inbox_row(two).await.unwrap();
    assert_eq!(d.new_rows(), [one], "at once here");
    assert_eq!(undo, Some(InboxUndo::Items(vec![two])));
    let done = |ix: usize| d.docs.mentions.lock().unwrap()[ix].done;
    assert!(eventually(|| done(0)).await);
    c.undo_inbox_done(undo.unwrap()).await.unwrap();
    assert_eq!(d.new_rows(), [two, one]);
    assert!(eventually(|| !done(0)).await);
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    assert_eq!(d.new_rows(), [two, one]);
}

#[tokio::test]
async fn whats_finished_without_a_connection_is_kept_and_sent_later() {
    let d = mentioned().await;
    let c = d.client();
    let mentions = d.docs.mentions.lock().unwrap().clone();
    let keys = d.keys();
    c.shared.inbox.on.store(true, Ordering::Relaxed);
    c.shared.hold_doc_mentions(mentions);
    c.set_inbox_rows_done(&keys, true).await.unwrap();
    assert!(d.new_rows().is_empty());
    assert_eq!(c.inbox_changes_waiting().unwrap(), 2);
    // Your last word on one is what counts.
    c.set_inbox_rows_done(&keys[..1], false).await.unwrap();
    assert_eq!(c.inbox_changes_waiting().unwrap(), 2);
    c.shared.cache.set_pref("after", "it").await.unwrap();
    let again = InboxState::restored(&c.shared.cache);
    assert_eq!(again.docs().open().count(), 1, "also after a restart");

    d.connect(true);
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    let done = d
        .docs
        .mentions
        .lock()
        .unwrap()
        .iter()
        .map(|m| m.done)
        .collect::<Vec<_>>();
    assert_eq!(done, [false, true]);
    assert_eq!(d.new_rows(), keys[..1]);
}

/// What couldn't be written is told as not done, so none of it may be.
#[tokio::test]
async fn what_the_disk_refuses_leaves_the_mentions_in_docs_as_they_were() {
    let d = mentioned().await;
    let (c, sh) = (d.client(), &d.client().shared);
    sh.inbox.on.store(true, Ordering::Relaxed);
    let held = item(message(d.f.channel, &d.f.bob, 3));
    let said = InboxKey::Message(held.message.id);
    (sh.cache.replace_inbox(vec![held], Default::default(), 0))
        .await
        .unwrap();
    sh.hold_doc_mentions(d.docs.mentions.lock().unwrap().clone());
    let [two, one] = d.keys();
    let both = [said, two];
    let disk = rusqlite::Connection::open(d.f._dir.path().join("c.sqlite3")).unwrap();
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON inbox_changes
                  BEGIN SELECT raise(ABORT, 'full'); END";

    disk.execute_batch(refuse).unwrap();
    assert!(c.set_inbox_rows_done(&both, true).await.is_err());
    assert_eq!(d.new_rows(), [said, two, one]);

    disk.execute_batch("DROP TRIGGER refuse").unwrap();
    c.set_inbox_rows_done(&both, true).await.unwrap();
    assert_eq!(d.new_rows(), [one]);

    disk.execute_batch(refuse).unwrap();
    assert!(c.set_inbox_rows_done(&both, false).await.is_err());
    assert_eq!(d.new_rows(), [one], "Undo too is all or nothing");
}

#[tokio::test]
async fn a_mention_in_a_doc_the_server_wont_finish_is_back_and_said() {
    let d = mentioned().await;
    let c = d.client();
    d.connect(true);
    d.come().await;
    let keys = d.keys();
    *d.docs.refuses.lock().unwrap() = Some(400);
    let mut events = c.events();
    c.finish_inbox_row(keys[0]).await.unwrap();
    assert_eq!(d.new_rows(), keys[1..]);
    d.come().await;
    assert_eq!(c.inbox_changes_waiting().unwrap(), 0);
    let refused = async {
        loop {
            if let ClientEvent::InboxChangeRefused { rows, done } = events.recv().await.unwrap() {
                return (rows, done);
            }
        }
    };
    let refused = tokio::time::timeout(Duration::from_secs(5), refused).await;
    assert_eq!(refused.unwrap(), (vec![keys[0]], true));
}

#[tokio::test]
async fn finishing_one_thats_gone_meanwhile_is_no_refusal() {
    let d = mentioned().await;
    let c = d.client();
    d.connect(true);
    d.come().await;
    let keys = d.keys();
    let mut events = c.events();
    d.docs.mentions.lock().unwrap().remove(0);
    *d.docs.refuses.lock().unwrap() = Some(404);
    c.finish_inbox_row(keys[0]).await.unwrap();
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    assert_eq!(d.new_rows(), keys[1..]);
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, ClientEvent::InboxChangeRefused { .. }));
    }
}

#[tokio::test]
async fn a_page_you_lost_takes_its_row_away_and_brings_it_back() {
    let d = mentioned().await;
    let sh = &d.client().shared;
    d.connect(true);
    d.come().await;
    let ws = d.docs.mentions.lock().unwrap()[0].workspace_id;
    // The server says only that the workspace has other docs for you now.
    let had = std::mem::take(&mut *d.docs.mentions.lock().unwrap());
    let _ = sh.events.send(ClientEvent::DocsChanged(ws));
    assert!(eventually(|| d.new_rows().is_empty()).await);
    *d.docs.mentions.lock().unwrap() = had;
    let _ = sh.events.send(ClientEvent::DocsChanged(ws));
    d.come().await;
    // Docs of a workspace nobody mentioned you in say nothing.
    let before = d.asked();
    let _ = sh.events.send(ClientEvent::DocsChanged(WorkspaceId::new()));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(d.asked(), before);

    // Nor does it say anything to someone who doesn't show the docs: that's asked for.
    d.docs.mentions.lock().unwrap().remove(0);
    d.client().refresh_doc_mentions().await.unwrap();
    assert_eq!(d.new_rows().len(), 1);

    // And the whole workspace.
    sh.cache.upsert_directory(vec![], vec![]).await.unwrap();
    let _ = sh.events.send(ClientEvent::ChannelsChanged);
    assert!(eventually(|| d.new_rows().is_empty()).await);
}

#[tokio::test]
async fn a_new_name_shows_in_what_they_wrote_in_docs() {
    let d = mentioned().await;
    let sh = &d.client().shared;
    let mentions = d.docs.mentions.lock().unwrap().clone();
    let mut bob = mentions[0].by.clone().unwrap();
    sh.inbox.on.store(true, Ordering::Relaxed);
    sh.hold_doc_mentions(mentions);
    bob.display_name = "Robert".into();
    sh.cache.store_user(bob.clone()).await.unwrap();
    let mut look = Look::default();
    look.note(&ClientEvent::UserChanged { user_id: bob.id });
    sh.look_at_inbox(look);
    let shown = lock(&sh.inbox.shown).new.clone();
    let by = shown.iter().map(|row| match &row.about {
        InboxAbout::DocMention { mention, .. } => mention.by.clone().unwrap().display_name,
        other => panic!("{other:?}"),
    });
    assert_eq!(by.collect::<Vec<_>>(), ["Robert", "Robert"]);
}
