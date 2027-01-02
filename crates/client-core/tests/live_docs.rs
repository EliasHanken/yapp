//! Typing together from real clients to a real server (`docs.live.v1`): all end with the same
//! text whatever gets lost, and nothing that was written is gone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, back_online, cut_off, eventually};
use yapp_client_core::live_docs::{CantWrite, LiveDoc, LiveState, WhyCopied};
use yapp_client_core::paths::cache_path;
use yapp_client_core::{ClientEvent, ClientHandle, InboxAbout, InboxUndo};
use yapp_domain::{DocChangers, DocEdit, DocId, RoleId, UserId};
use yapp_protocol::docs::SetDocAccessRequest;
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::roles::CreateRoleRequest;
use yapp_server::app::Config;
use yapp_server::testing::add_member;

const T: Duration = support::PATIENCE;

/// A page on someone's screen, with an editor of its own.
struct Screen {
    doc: LiveDoc,
    shows: RefCell<String>,
}

impl Screen {
    async fn of(client: &ClientHandle, doc: DocId) -> Screen {
        let screen = Screen::on(client, doc);
        screen.is(LiveState::Live).await;
        screen.take();
        screen
    }

    fn on(client: &ClientHandle, doc: DocId) -> Screen {
        let doc = client.open_doc(doc);
        let shows = RefCell::new(doc.text());
        Screen { doc, shows }
    }

    async fn is(&self, state: LiveState) {
        let is = eventually(T, || async { self.doc.now().state == state });
        assert!(is.await, "{state:?}: {:?}", self.doc.now().state);
    }

    fn take(&self) {
        let theirs = self.doc.take();
        let new = theirs.apply(&self.shows.borrow()).unwrap();
        *self.shows.borrow_mut() = new;
    }

    fn write(&self, at: usize, removed: usize, text: &str) {
        let edit = DocEdit::replacing(at, removed, text);
        self.doc.write(&edit).unwrap();
        let new = edit.apply(&self.shows.borrow()).unwrap();
        *self.shows.borrow_mut() = new;
    }

    fn len(&self) -> usize {
        self.shows.borrow().chars().count()
    }

    async fn shows(&self, text: &str) {
        let shows = eventually(T, || async {
            self.take();
            *self.shows.borrow() == text
        });
        let shows = shows.await;
        let now = self.doc.now();
        assert!(shows, "{text:?} and not {:?}: {now:?}", self.shows.borrow());
    }

    async fn all_sent(&self) {
        let sent = eventually(T, || async { !self.doc.now().unsent });
        assert!(sent.await, "everything is sent");
    }
}

/// Alice and Bob may both write.
struct Two {
    env: Env,
    alice: ClientHandle,
    doc: DocId,
}

impl Two {
    async fn new(pool: PgPool, text: &str) -> Two {
        let env = Env::new(pool).await;
        sqlx::query(
            "UPDATE memberships SET role = 'admin' WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(env.s.ws_a.as_uuid())
        .bind(env.s.bob.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
        let alice = env.client("alice").await;
        back_online(&[&alice]).await;
        let doc = alice.new_doc(env.s.ws_a, None, "Plan", text).await.unwrap();
        let doc = doc.summary.id;
        Two { env, alice, doc }
    }

    /// What the page says, as the server has it stored.
    async fn text(&self) -> String {
        let id = self.doc.as_uuid();
        let (mut text, number): (String, i64) = sqlx::query_as(
            "SELECT coalesce(t.body, v.body), coalesce(t.number, 0) FROM workspace_docs d \
             JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
             LEFT JOIN workspace_doc_texts t ON t.doc_id = d.id WHERE d.id = $1",
        )
        .bind(id)
        .fetch_one(&self.env.pool)
        .await
        .unwrap();
        let edits: Vec<String> = sqlx::query_scalar(
            "SELECT edit::text FROM workspace_doc_edits \
             WHERE doc_id = $1 AND number > $2 ORDER BY number",
        )
        .bind(id)
        .bind(number)
        .fetch_all(&self.env.pool)
        .await
        .unwrap();
        for edit in edits {
            let edit: DocEdit = serde_json::from_str(&edit).unwrap();
            text = edit.apply(&text).unwrap();
        }
        text
    }
}

/// `user`'s device, started again.
async fn again(env: &Env, proxy: &FaultProxy, user: &str) -> ClientHandle {
    let origin = format!("http://{}", proxy.addr()).parse().unwrap();
    let client = ClientHandle::restore(env.config(origin, user)).await;
    client.unwrap().expect("still signed in")
}

/// `user`'s cache on disk, through `proxy`.
fn cache_of(env: &Env, proxy: &FaultProxy, user: &str, id: UserId) -> PathBuf {
    let origin: url::Url = format!("http://{}", proxy.addr()).parse().unwrap();
    cache_path(&env.config(origin.clone(), user).data_dir, &origin, id)
}

fn at(place: usize) -> DocSelection {
    DocSelection {
        from: place,
        to: place,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_see_each_others_letters_and_cursors(pool: PgPool) {
    let t = Two::new(pool, "Bring bread").await;
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let (alices, bobs) = (
        Screen::of(&t.alice, t.doc).await,
        Screen::of(&bob, t.doc).await,
    );
    assert_eq!(*alices.shows.borrow(), "Bring bread");
    alices.write(6, 0, "good ");
    bobs.write(11, 0, " and jam");
    alices.shows("Bring good bread and jam").await;
    bobs.shows("Bring good bread and jam").await;
    let here = |screen: &Screen| -> Vec<UserId> {
        let people = screen.doc.now().people;
        people.iter().map(|person| person.user_id).collect()
    };
    let both = [t.env.s.alice, t.env.s.bob];
    assert!(eventually(T, || async { here(&alices) == both }).await);
    assert!(eventually(T, || async { here(&bobs) == both }).await);
    alices.all_sent().await;
    alices.doc.point(at(5));
    let sees = |screen: &Screen, who: UserId, place: usize| {
        let cursors = screen.doc.now().cursors;
        cursors
            .iter()
            .any(|c| c.user_id == who && c.at == at(place))
    };
    assert!(eventually(T, || async { sees(&bobs, t.env.s.alice, 5) }).await);
    bobs.doc.point(at(7));
    assert!(eventually(T, || async { sees(&alices, t.env.s.bob, 7) }).await);
    for (screen, you) in [(&alices, t.env.s.alice), (&bobs, t.env.s.bob)] {
        let cursors = screen.doc.now().cursors;
        assert!(cursors.iter().all(|c| c.user_id != you), "not your own");
    }
    // It moves with what Bob writes, before the server says a word.
    bobs.write(0, 0, "x");
    assert!(sees(&bobs, t.env.s.alice, 6));

    let list = t.alice.watch_docs(t.env.s.ws_a);
    let open = || async {
        list.now()
            .get(&t.doc)
            .is_some_and(|there| there.people == both && there.more == 0)
    };
    assert!(eventually(T, open).await);
    drop(alices);
    assert!(eventually(T, || async { here(&bobs) == [t.env.s.bob] }).await);
    t.alice.rename_doc(t.doc, "Shopping").await.unwrap();
    let title = || async { bobs.doc.now().doc.unwrap().title == "Shopping" };
    assert!(eventually(T, title).await);
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn three_who_type_while_answers_get_lost_end_with_the_same_text(pool: PgPool) {
    let t = Two::new(pool, "start\n\nmiddle\n\nend").await;
    let dan = yapp_server::testing::insert_user(
        &t.env.pool,
        "dan",
        &yapp_server::auth::hash_password(support::PW).unwrap(),
    )
    .await;
    add_member(&t.env.pool, t.env.s.ws_a, dan, "admin").await;
    let (to_bob, to_dan) = (
        FaultProxy::start(t.env.addr).await,
        FaultProxy::start(t.env.addr).await,
    );
    let bob = t.env.client_via(&to_bob, "bob").await;
    let dan = t.env.client_via(&to_dan, "dan").await;
    back_online(&[&bob, &dan]).await;
    let screens = [
        Screen::of(&t.alice, t.doc).await,
        Screen::of(&bob, t.doc).await,
        Screen::of(&dan, t.doc).await,
    ];
    let mut rng = fastrand::Rng::with_seed(12);
    let mut lost = 0;
    for turn in 0..120 {
        for screen in &screens {
            screen.take();
            let len = screen.len();
            let place = rng.usize(0..=len);
            let removed = match rng.u8(0..4) {
                0 => (len - place).min(3),
                _ => 0,
            };
            screen.write(place, removed, ["a", "bc", "\n", "é "][rng.usize(0..4)]);
        }
        // Every so often an edit reaches the server and its answer doesn't come back, and with
        // it every other connection goes.
        if turn % 30 == 10 {
            to_bob.hold_answers(Some("/edits"));
            screens[1].write(0, 0, "!");
            assert!(eventually(T, || to_bob.holds_answer("/edits")).await);
            lost += usize::from(to_bob.cut_unanswered("/edits").await);
            to_bob.hold_answers(None);
            to_bob.cut_all().await;
        }
        if turn % 40 == 20 {
            to_dan.cut_all().await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(lost > 0, "an answer got lost");
    let same = || async {
        for screen in &screens {
            screen.take();
        }
        let text = |n: usize| screens[n].shows.borrow().clone();
        let done = screens.iter().all(|s| {
            let now = s.doc.now();
            !now.unsent && now.state == LiveState::Live
        });
        done && text(0) == text(1) && text(1) == text(2)
    };
    assert!(eventually(T * 2, same).await, "all the same in the end");
    let theirs = t.text().await;
    assert_eq!(*screens[0].shows.borrow(), theirs, "as the server has it");
    assert!(theirs.matches('!').count() <= lost, "each done once");
    for client in [&t.alice, &bob, &dan] {
        assert_eq!(client.doc_copies().unwrap(), [], "everything was joined");
    }
    drop(screens);
    for client in [bob, dan, t.alice] {
        client.shutdown().await;
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_list_thats_shown_ends_up_right_when_changes_come_close_together(pool: PgPool) {
    let t = Two::new(pool, "").await;
    let ws = t.env.s.ws_a;
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let mut told = t.alice.events();
    let list = t.alice.watch_docs(ws);
    let doc = t.alice.open_doc(t.doc);
    let is_heard = || async { list.now().contains_key(&t.doc) };
    assert!(eventually(T, is_heard).await, "the server knows it's shown");

    let first = bob.new_doc(ws, None, "First", "").await.unwrap();
    // The app fetches the list each time it's told, and at no other time.
    let mut shown = Vec::new();
    let ends_right = async {
        let mut second = None;
        loop {
            if told.recv().await.unwrap() != ClientEvent::DocsChanged(ws) {
                continue;
            }
            shown = t.alice.docs(ws).await.unwrap().docs;
            let has = |id: DocId| shown.iter().any(|d| d.id == id);
            match second {
                None if has(first.summary.id) => {
                    // Before the server was told that it's still shown.
                    let new = bob.new_doc(ws, None, "Second", "").await.unwrap();
                    second = Some(new.summary.id);
                }
                Some(id) if has(id) => return,
                _ => {}
            }
        }
    };
    let ended = tokio::time::timeout(T, ends_right).await;
    let titles: Vec<&str> = shown.iter().map(|d| d.title.as_str()).collect();
    assert!(ended.is_ok(), "{titles:?}");
    drop((doc, list));
    bob.shutdown().await;
    t.alice.shutdown().await;
}

/// Each time the app fetches the whole list.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_to_a_list_thats_shown_is_told_once(pool: PgPool) {
    let t = Two::new(pool, "").await;
    let ws = t.env.s.ws_a;
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let mut told = t.alice.events();
    let list = t.alice.watch_docs(ws);
    // That it's shown is heard, and so it's fetched.
    let mut times = async |least: usize| {
        let mut heard = 0;
        let (from, quiet) = (Instant::now(), Duration::from_secs(2));
        loop {
            match tokio::time::timeout(quiet, told.recv()).await {
                Ok(event) => heard += usize::from(event.unwrap() == ClientEvent::DocsChanged(ws)),
                Err(_) if heard >= least || from.elapsed() > T => return heard,
                Err(_) => {}
            }
        }
    };
    assert_eq!(times(1).await, 1);
    let new = bob.new_doc(ws, None, "New", "").await.unwrap();
    assert_eq!(times(1).await, 1, "a new page");
    bob.delete_doc(new.summary.id, 0).await.unwrap();
    assert_eq!(times(1).await, 1, "and one that's gone");

    // Who may no longer see it isn't told more, and hears of that all the same.
    let mut told = bob.events();
    let bobs = bob.watch_docs(ws);
    let changed = async || while told.recv().await.unwrap() != ClientEvent::DocsChanged(ws) {};
    let mut changed = changed;
    tokio::time::timeout(T, changed())
        .await
        .expect("it's shown");
    t.alice.remove_member(ws, t.env.s.bob).await.unwrap();
    tokio::time::timeout(T, changed()).await.expect("he's out");
    drop((list, bobs));
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_write_offline_waits_through_a_restart_and_joins(pool: PgPool) {
    let t = Two::new(pool, "one\ntwo").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let alices = Screen::of(&t.alice, t.doc).await;
    let bobs = Screen::of(&bob, t.doc).await;
    cut_off(&proxy, &bob).await;
    bobs.is(LiveState::Offline).await;
    bobs.write(3, 0, " from bob");
    alices.write(7, 0, " from alice");
    alices.all_sent().await;
    assert!(bobs.doc.now().unsent);
    let closed = bobs.doc.id();
    drop(bobs);
    bob.shutdown().await;
    proxy.set_accepting(true);

    // The next start sends it, though nobody opens the page.
    let bob = again(&t.env, &proxy, "bob").await;
    alices.shows("one from bob\ntwo from alice").await;
    let bobs = Screen::of(&bob, closed).await;
    bobs.shows("one from bob\ntwo from alice").await;
    bobs.all_sent().await;
    let left = || async { bob.keeps_unsent_docs() == 0 };
    assert!(eventually(T, left).await, "nothing is left on disk");
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_cant_be_joined_is_your_copy(pool: PgPool) {
    let mut t = Two::new(pool, "text").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let alices = Screen::of(&t.alice, t.doc).await;
    let bobs = Screen::of(&bob, t.doc).await;

    // Too long ago: the edits since are gone.
    cut_off(&proxy, &bob).await;
    bobs.write(4, 0, " from bob");
    alices.write(0, 0, "new ");
    alices.all_sent().await;
    drop(alices);
    t.alice.shutdown().await;
    t.env.stop_server().await;
    for sql in [
        "UPDATE workspace_doc_texts SET number = 1, body = 'new text', in_version = 1",
        "DELETE FROM workspace_doc_edits",
    ] {
        sqlx::query(sql).execute(&t.env.pool).await.unwrap();
    }
    let copies = || async { bob.doc_copies().unwrap().len() == 1 };
    t.env.start_server().await;
    proxy.set_accepting(true);
    bobs.shows("new text").await;
    assert!(eventually(T, copies).await);
    let copy = bob.doc_copies().unwrap().remove(0);
    assert_eq!(
        (copy.text.as_str(), copy.why),
        ("text from bob", WhyCopied::TooLate)
    );
    assert_eq!((copy.doc, copy.title.as_str()), (t.doc, "Plan"));
    bob.forget_doc_copy(copy.id).await.unwrap();
    assert!(bob.doc_copies().unwrap().is_empty());

    // Bob loses the page while he writes: it goes, and what he had stays his.
    let alice = t.env.client("alice").await;
    back_online(&[&alice]).await;
    alice.delete_doc(t.doc, 0).await.unwrap();
    bobs.is(LiveState::Gone).await;
    bobs.shows("").await;
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::Gone));
    bob.shutdown().await;
    alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_you_may_only_read_by_now_keeps_what_you_wrote_as_a_copy(pool: PgPool) {
    let mut t = Two::new(pool, "text").await;
    t.env.for_managers(t.doc).await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::of(&bob, t.doc).await;
    bobs.write(4, 0, "!");
    bobs.all_sent().await;
    // The server starts again: the page is opened anew, and goes on.
    t.env.stop_server().await;
    support::gone_offline(&[&bob]).await;
    bobs.write(5, 0, "?");
    t.env.start_server().await;
    back_online(&[&bob, &t.alice]).await;
    bobs.all_sent().await;
    assert_eq!(t.text().await, "text!?");

    cut_off(&proxy, &bob).await;
    bobs.write(6, 0, " mine");
    sqlx::query("UPDATE memberships SET role = 'member' WHERE workspace_id = $1 AND user_id = $2")
        .bind(t.env.s.ws_a.as_uuid())
        .bind(t.env.s.bob.as_uuid())
        .execute(&t.env.pool)
        .await
        .unwrap();
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    bobs.shows("text!?").await;
    let copies = || async { bob.doc_copies().unwrap().len() == 1 };
    assert!(eventually(T, copies).await);
    let copy = bob.doc_copies().unwrap().remove(0);
    assert_eq!(
        (copy.text.as_str(), copy.why),
        ("text!? mine", WhyCopied::ReadsOnly)
    );
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::ReadsOnly));
    assert_eq!(bobs.doc.now().state, LiveState::Live, "and reads on");
    bob.shutdown().await;
    t.alice.shutdown().await;
}

/// Everyone sees the page, and `changers` change it.
async fn is_changed_by(t: &Two, changers: DocChangers) {
    let from = t.alice.doc_access(t.doc).await.unwrap().version;
    let to = SetDocAccessRequest {
        from,
        everyone: true,
        roles: Vec::new(),
        people: Vec::new(),
        changers,
        change_roles: Vec::new(),
        change_people: Vec::new(),
    };
    t.alice.set_doc_access(t.doc, &to).await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_open_page_follows_who_may_change_it_both_ways(pool: PgPool) {
    let t = Two::new(pool, "text").await;
    t.env.for_managers(t.doc).await;
    sqlx::query("UPDATE memberships SET role = 'member' WHERE workspace_id = $1 AND user_id = $2")
        .bind(t.env.s.ws_a.as_uuid())
        .bind(t.env.s.bob.as_uuid())
        .execute(&t.env.pool)
        .await
        .unwrap();
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::of(&bob, t.doc).await;
    let alices = Screen::of(&t.alice, t.doc).await;
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::ReadsOnly));
    let may = |may: bool| {
        eventually(T, {
            let bobs = &bobs;
            move || async move { bobs.doc.now().doc.unwrap().may_change == Some(may) }
        })
    };

    is_changed_by(&t, DocChangers::Everyone).await;
    assert!(
        may(true).await,
        "without opening it again: {:?}",
        bobs.doc.now()
    );
    bobs.write(4, 0, "!");
    alices.shows("text!").await;
    bobs.all_sent().await;

    // What Bob writes as it's closed to them is in the page or in their copy, and not in both.
    let closing = is_changed_by(&t, DocChangers::Managers);
    let writing = async {
        let mut wrote = 0;
        while bobs.doc.now().doc.unwrap().may_change == Some(true) {
            bobs.take();
            if bobs
                .doc
                .write(&DocEdit::replacing(bobs.len(), 0, "?"))
                .is_ok()
            {
                wrote += 1;
                bobs.shows.borrow_mut().push('?');
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        wrote
    };
    let ((), wrote) = tokio::join!(closing, writing);
    assert!(may(false).await);
    bobs.is(LiveState::Live).await;
    bobs.all_sent().await;
    let page = t.text().await;
    bobs.shows(&page).await;
    alices.shows(&page).await;
    let all = format!("text!{}", "?".repeat(wrote));
    let is_kept = eventually(T, || async {
        let copies = bob.doc_copies().unwrap();
        let copy = copies.first().map(|copy| copy.text.clone());
        copy.as_deref().unwrap_or(&page) == all
    });
    assert!(is_kept.await, "{all:?}, {page:?}: {:?}", bob.doc_copies());
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::ReadsOnly));

    is_changed_by(&t, DocChangers::Everyone).await;
    assert!(may(true).await, "and again");
    bobs.write(0, 0, "New ");
    alices.shows(&format!("New {page}")).await;
    bob.shutdown().await;
    t.alice.shutdown().await;
}

/// What an app that ended just now would find on disk at its next start.
fn as_it_is(cache: &Path) -> PathBuf {
    let copy = cache.with_extension("as_it_was");
    let _ = std::fs::remove_file(&copy);
    let conn = rusqlite::Connection::open(cache).unwrap();
    let to = copy.to_str().unwrap();
    conn.execute("VACUUM INTO ?1", [to]).unwrap();
    copy
}

/// What's written in docs that `cache` keeps as unsent.
fn unsent_in(cache: &Path) -> String {
    let conn = rusqlite::Connection::open(cache).unwrap();
    let mut stmt = conn.prepare("SELECT unsent FROM doc_unsent").unwrap();
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// `client` ended when its disk was `as_it_was`: with nothing it did after that.
async fn ended(client: ClientHandle, cache: &Path, as_it_was: &Path) {
    client.shutdown().await;
    for end in ["-wal", "-shm"] {
        let mut beside = cache.as_os_str().to_owned();
        beside.push(end);
        let _ = std::fs::remove_file(PathBuf::from(beside));
    }
    std::fs::copy(as_it_was, cache).unwrap();
}

/// Where the app ends.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ends {
    BeforeSending,
    ServerHasIt,
    Answered,
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_that_ends_at_any_moment_sent_everything_once(pool: PgPool) {
    let t = Two::new(pool, "start").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let mut bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let cache = cache_of(&t.env, &proxy, "bob", t.env.s.bob);
    let alices = Screen::of(&t.alice, t.doc).await;
    let mut expected = "start".to_owned();
    let ways = [
        // On disk already when it's sent, since it was written without a connection.
        (true, Ends::BeforeSending),
        (true, Ends::ServerHasIt),
        (true, Ends::Answered),
        // Sent as it was written.
        (false, Ends::ServerHasIt),
        (false, Ends::Answered),
    ];
    for (n, (offline, ends)) in ways.into_iter().enumerate() {
        let what = format!("{ends:?}, offline: {offline}");
        let bobs = Screen::of(&bob, t.doc).await;
        bobs.shows(&expected).await;
        if ends == Ends::ServerHasIt {
            proxy.hold_answers(Some("/edits"));
        }
        if offline {
            cut_off(&proxy, &bob).await;
        }
        let new = format!(" new{n}");
        bobs.write(bobs.len(), 0, &new);
        expected.push_str(&new);
        let kept = async |text: &str| {
            let kept = eventually(T, || async { unsent_in(&cache).contains(text) }).await;
            assert!(kept, "{what}: {text:?} is on disk");
        };
        if offline {
            kept(&new).await;
        }
        let mut disk = as_it_is(&cache);
        proxy.set_accepting(ends != Ends::BeforeSending);
        match ends {
            Ends::BeforeSending => {}
            Ends::ServerHasIt => {
                let has = eventually(T, || proxy.holds_answer("/edits")).await;
                assert!(has, "{what}");
                disk = as_it_is(&cache);
            }
            Ends::Answered => {
                bobs.all_sent().await;
                disk = as_it_is(&cache);
            }
        }
        drop(bobs);
        ended(bob, &cache, &disk).await;
        proxy.cut_all().await;
        proxy.hold_answers(None);
        proxy.set_accepting(true);

        bob = again(&t.env, &proxy, "bob").await;
        back_online(&[&bob]).await;
        let left = || async { bob.keeps_unsent_docs() == 0 };
        assert!(eventually(T, left).await, "{what}: the next start sends it");
        alices.take();
        assert_eq!(t.text().await, expected, "{what}: once");
        assert_eq!(bob.doc_copies().unwrap(), [], "{what}");
    }
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whats_written_while_the_server_is_silent_is_kept(pool: PgPool) {
    let t = Two::new(pool, "text").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let cache = cache_of(&t.env, &proxy, "bob", t.env.s.bob);
    let bobs = Screen::of(&bob, t.doc).await;
    proxy.hold_answers(Some("/edits"));
    bobs.write(4, 0, " one");
    assert!(eventually(T, || proxy.holds_answer("/edits")).await);
    bobs.write(8, 0, " two");
    let kept = eventually(T, || async { unsent_in(&cache).contains(" two") }).await;
    assert!(kept, "on disk while the request is under way");

    // Closing waits for no answer, and keeps what was written just now.
    bobs.write(12, 0, " three");
    let began = Instant::now();
    bob.shutdown().await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(5), "closing took {took:?}");
    assert!(unsent_in(&cache).contains(" three"));
    drop(bobs);
    proxy.cut_all().await;
    proxy.hold_answers(None);
    let bob = again(&t.env, &proxy, "bob").await;
    let bobs = Screen::of(&bob, t.doc).await;
    bobs.shows("text one two three").await;
    bobs.all_sent().await;
    assert_eq!(t.text().await, "text one two three");
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_sends_whats_written_first_and_doesnt_wait_forever(pool: PgPool) {
    let t = Two::new(pool, "text").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::of(&bob, t.doc).await;
    assert_eq!(bob.unsent_docs(), 0);
    bobs.write(4, 0, " one");
    assert_eq!(bob.unsent_docs(), 1);
    drop(bobs);
    bob.logout().await.unwrap();
    assert_eq!(t.text().await, "text one");

    // Not opened since the start, it counts too.
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::of(&bob, t.doc).await;
    cut_off(&proxy, &bob).await;
    bobs.write(8, 0, " two");
    drop(bobs);
    bob.shutdown().await;
    let bob = again(&t.env, &proxy, "bob").await;
    assert_eq!(bob.unsent_docs(), 1);

    proxy.hold_answers(Some("/edits"));
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(eventually(T, || proxy.holds_answer("/edits")).await);
    let began = Instant::now();
    bob.logout().await.unwrap();
    let took = began.elapsed();
    assert!(took < Duration::from_secs(10), "signing out took {took:?}");
    assert_eq!(t.text().await, "text one two");
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_takes_too_long_is_asked_again_and_nothing_is_a_copy(pool: PgPool) {
    let t = Two::new(pool, "text").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::of(&bob, t.doc).await;
    // Nothing gets into the database about this doc, so the server gives up on the request
    // (408), and does what it said once it can.
    let mut held = t.env.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM workspace_docs WHERE id = $1 FOR UPDATE")
        .bind(t.doc.as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();
    bobs.write(4, 0, " mine");
    let sent = format!("POST /v1/docs/{}/edits", t.doc);
    let again = eventually(T, || async { proxy.asked_for(&sent) > 1 }).await;
    assert_eq!(bob.doc_copies().unwrap(), [], "it isn't refused");
    assert!(again, "it's sent again");
    held.rollback().await.unwrap();
    bobs.all_sent().await;
    bobs.shows("text mine").await;
    assert_eq!(t.text().await, "text mine");
    assert_eq!(bob.doc_copies().unwrap(), []);
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mention_in_a_doc_is_in_activity_while_you_see_the_doc(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let doc = alice.new_doc(env.s.ws_a, None, "Plan", "Bring bread").await;
    let doc = doc.unwrap().summary.id;
    let alices = Screen::of(&alice, doc).await;
    alices.write(0, 0, "@bob ");
    let told = |c: &ClientHandle| -> Vec<(String, bool)> {
        let inbox = c.inbox();
        let told = inbox.new.iter().filter_map(|row| match &row.about {
            InboxAbout::DocMention { mention, .. } => {
                Some((mention.line.clone(), mention.thread.is_some()))
            }
            _ => None,
        });
        told.collect()
    };
    let in_page = || ("@bob Bring bread".to_owned(), false);
    let in_comment = || ("@bob which one?".to_owned(), true);
    assert!(eventually(T, || async { told(&bob) == [in_page()] }).await);
    alices.doc.comment(None, "@bob which one?").await.unwrap();
    let both = || vec![in_comment(), in_page()];
    assert!(eventually(T, || async { told(&bob) == both() }).await);

    // Done here is done on another device of his, and so is putting it back.
    let config = env.config(env.origin(), "bob-laptop");
    let laptop = ClientHandle::login(config, "bob", support::PW, None);
    let laptop = laptop.await.unwrap();
    assert!(eventually(T, || async { told(&laptop) == both() }).await);
    let row = bob.inbox().new[0].key();
    let undo = bob.finish_inbox_row(row).await.unwrap().unwrap();
    assert_eq!(undo, InboxUndo::Items(vec![row]));
    assert!(eventually(T, || async { told(&laptop) == [in_page()] }).await);
    bob.undo_inbox_done(undo).await.unwrap();
    assert!(eventually(T, || async { told(&laptop) == both() }).await);

    // He loses the page, and sees it again.
    for (everyone, sees) in [(false, vec![]), (true, both())] {
        let to = SetDocAccessRequest {
            from: alice.doc_access(doc).await.unwrap().version,
            everyone,
            roles: Vec::new(),
            people: Vec::new(),
            changers: DocChangers::AsAbove,
            change_roles: Vec::new(),
            change_people: Vec::new(),
        };
        alice.set_doc_access(doc, &to).await.unwrap();
        for device in [&bob, &laptop] {
            assert!(eventually(T, || async { told(device) == sees }).await);
        }
    }
    for client in [alice, bob, laptop] {
        client.shutdown().await;
    }
}

/// Bob's number in Activity goes with a page that mentions him, and is back with it, without
/// Activity being opened, however he loses it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_number_in_activity_is_right_at_once_when_you_lose_a_page(pool: PgPool) {
    let env = Env::new(pool).await;
    let ws = env.s.ws_a;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, bob) = (
        env.client("alice").await,
        env.client_via(&proxy, "bob").await,
    );
    back_online(&[&alice, &bob]).await;
    let raiders = CreateRoleRequest {
        name: "Raiders".into(),
        icon: Default::default(),
        colour: None,
        mentionable: false,
        switches: Vec::new(),
    };
    let raiders = alice.create_role(ws, &raiders).await.unwrap().id;
    let hold = async |held| {
        let user = env.s.bob;
        alice.set_role_held(ws, user, raiders, held).await.unwrap();
    };
    let open_to = async |doc: DocId, roles: Vec<RoleId>, people: Vec<UserId>| {
        let to = SetDocAccessRequest {
            from: alice.doc_access(doc).await.unwrap().version,
            everyone: roles.is_empty() && people.is_empty(),
            roles,
            people,
            changers: DocChangers::AsAbove,
            change_roles: Vec::new(),
            change_people: Vec::new(),
        };
        alice.set_doc_access(doc, &to).await.unwrap();
    };
    let folder = alice.new_doc_folder(ws, None, "Officers").await.unwrap();
    let folder = folder.summary.id;
    open_to(folder, Vec::new(), vec![env.s.alice]).await;
    let doc = alice.new_doc(ws, None, "Plan", "@bob bring bread").await;
    let doc = doc.unwrap().summary.id;
    let is = async |number: u32, after: &str| {
        let is = eventually(T, || async { bob.inbox().number() == number });
        assert!(is.await, "{after}: {}", bob.inbox().number());
    };
    is(1, "named once").await;
    let alices = Screen::of(&alice, doc).await;
    alices.doc.comment(None, "@bob which one?").await.unwrap();
    is(2, "named twice").await;

    // With the page in front of him, and without it.
    for has_it_open in [true, false] {
        let bobs = match has_it_open {
            true => Some(Screen::of(&bob, doc).await),
            false => None,
        };
        open_to(doc, Vec::new(), vec![env.s.alice]).await;
        is(0, "closed").await;
        open_to(doc, vec![raiders], Vec::new()).await;
        hold(true).await;
        is(2, "given the role that opens it").await;
        hold(false).await;
        is(0, "lost that").await;
        open_to(doc, Vec::new(), Vec::new()).await;
        is(2, "open to everyone").await;
        alice.move_doc(doc, Some(folder)).await.unwrap();
        is(0, "in a folder that's closed to him").await;
        alice.move_doc(doc, None).await.unwrap();
        is(2, "out of it").await;
        alice.delete_doc(doc, 0).await.unwrap();
        is(0, "deleted").await;
        alice.take_out_of_bin(doc).await.unwrap();
        is(2, "restored").await;
        drop(bobs);
    }

    // Lost while he's away: he hears of it when he's back.
    cut_off(&proxy, &bob).await;
    open_to(doc, Vec::new(), vec![env.s.alice]).await;
    assert_eq!(bob.inbox().number(), 2, "it isn't known yet");
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    is(0, "back").await;
    for client in [alice, bob] {
        client.shutdown().await;
    }
}

/// Wait until it's told that there's another copy, or one less.
async fn copies_change(events: &mut tokio::sync::broadcast::Receiver<ClientEvent>) {
    let told =
        async { while !matches!(events.recv().await, Ok(ClientEvent::DocCopiesChanged(_))) {} };
    let told = tokio::time::timeout(T, told).await;
    assert!(told.is_ok(), "it's told");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whats_kept_and_cant_be_read_isnt_lost(pool: PgPool) {
    let t = Two::new(pool, "text").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let bob = t.env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let cache = cache_of(&t.env, &proxy, "bob", t.env.s.bob);
    let bobs = Screen::of(&bob, t.doc).await;
    cut_off(&proxy, &bob).await;
    bobs.write(4, 0, " mine");
    drop(bobs);
    bob.shutdown().await;
    assert!(unsent_in(&cache).contains(" mine"));

    // The disk doesn't answer for now: nothing is taken for "nothing unsent".
    let change = |sql: &str| {
        let conn = rusqlite::Connection::open(&cache).unwrap();
        conn.execute_batch(sql).unwrap();
    };
    change("ALTER TABLE doc_unsent RENAME TO elsewhere");
    proxy.set_accepting(true);
    let bob = again(&t.env, &proxy, "bob").await;
    back_online(&[&bob]).await;
    let bobs = Screen::on(&bob, t.doc);
    assert_eq!(bob.unsent_docs(), 1, "it may have something");
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::NotYet));
    change("ALTER TABLE elsewhere RENAME TO doc_unsent");
    bobs.shows("text mine").await;
    bobs.all_sent().await;
    assert_eq!(t.text().await, "text mine");
    assert_eq!(bob.doc_copies().unwrap(), []);

    // What's there can't be read: it becomes a copy, and that's told with no page open.
    cut_off(&proxy, &bob).await;
    bobs.write(9, 0, " more");
    drop(bobs);
    bob.shutdown().await;
    assert!(unsent_in(&cache).contains(" more"));
    change("UPDATE doc_unsent SET unsent = json_remove(unsent, '$.number')");
    let bob = again(&t.env, &proxy, "bob").await;
    let mut events = bob.events();
    proxy.set_accepting(true);
    copies_change(&mut events).await;
    let copy = bob.doc_copies().unwrap().remove(0);
    assert_eq!(
        (copy.title.as_str(), copy.why),
        ("Plan", WhyCopied::Unreadable)
    );
    assert_eq!(copy.text, "text mine\n more");
    assert_eq!(bob.keeps_unsent_docs(), 0);
    bob.forget_doc_copy(copy.id).await.unwrap();
    copies_change(&mut events).await;
    assert_eq!(bob.doc_copies().unwrap(), []);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_comment_stays_on_its_words_on_everyones_screen(pool: PgPool) {
    let t = Two::new(pool, "Bring bread").await;
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let alices = Screen::of(&t.alice, t.doc).await;
    let bobs = Screen::of(&bob, t.doc).await;
    let mut news = bob.events();
    // About words the server hasn't heard of yet.
    alices.write(11, 0, " and jam");
    let jam = DocSelection { from: 16, to: 19 };
    let cant_see = alices.doc.comment(Some(jam), "@bob which one?").await;
    assert!(cant_see.unwrap().is_empty());
    let on = |screen: &Screen| -> Vec<Option<String>> {
        screen.take();
        let text: Vec<char> = screen.shows.borrow().chars().collect();
        let words = |at: DocSelection| text[at.from..at.to].iter().collect();
        let threads = screen.doc.threads();
        threads.into_iter().map(|t| t.at.map(words)).collect()
    };
    let jam = || vec![Some("jam".to_owned())];
    assert!(eventually(T, || async { on(&bobs) == jam() }).await);
    bobs.write(0, 0, "Please ");
    assert_eq!(on(&bobs), jam(), "before the server says a word");
    // She hears of her own as he does.
    assert!(eventually(T, || async { on(&alices) == jam() }).await);
    // Bob's "Please " may be there by now, and may not.
    let and = alices.shows.borrow().find("and").unwrap();
    alices.write(and, 3, "with");
    assert_eq!(on(&alices), jam());
    bobs.all_sent().await;
    alices.all_sent().await;
    alices.shows("Please Bring bread with jam").await;
    assert_eq!(on(&alices), jam());

    // Bob is told, answers, and is done with it.
    let told = async { while !matches!(news.recv().await, Ok(ClientEvent::DocMentionsChanged)) {} };
    tokio::time::timeout(T, told).await.expect("he's told");
    let mention = bob.doc_mentions().await.unwrap().remove(0);
    let thread = bobs.doc.threads().remove(0);
    assert_eq!((mention.doc_id, mention.thread), (t.doc, Some(thread.id)));
    bob.set_doc_mention_done(mention.id, true).await.unwrap();
    assert!(bob.doc_mentions().await.unwrap()[0].done);
    bobs.doc.answer(thread.id, "Apricot").await.unwrap();
    bobs.doc.set_thread_done(thread.id, true).await.unwrap();
    let closed = || async {
        let threads = alices.doc.threads();
        threads.len() == 1 && threads[0].comments.len() == 2 && threads[0].done_at.is_some()
    };
    assert!(eventually(T, closed).await);

    // Its words go, it stays; and then it's deleted.
    let gone = alices.len() - 3;
    alices.write(gone, 3, "");
    assert_eq!(on(&alices), [None]);
    assert!(eventually(T, || async { on(&bobs) == [None] }).await);
    alices.doc.delete_comment(thread.id).await.unwrap();
    assert!(eventually(T, || async { bobs.doc.threads().is_empty() }).await);
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_wrote_waits_while_the_server_has_docs_switched_off(pool: PgPool) {
    let mut t = Two::new(pool, "one").await;
    let bob = t.env.client("bob").await;
    back_online(&[&bob]).await;
    let other = t.alice.new_doc(t.env.s.ws_a, None, "Other", "two").await;
    let other = other.unwrap().summary.id;
    let closed = Screen::of(&bob, other).await;
    let bobs = Screen::of(&bob, t.doc).await;
    t.env.stop_server().await;
    bobs.is(LiveState::Offline).await;
    bobs.write(3, 0, " more");
    closed.write(3, 0, " more");
    drop(closed);

    let off = Config {
        docs: false,
        ..support::server_config()
    };
    t.env.start_server_with(off).await;
    back_online(&[&bob]).await;
    assert!(!bob.server_has_docs() && !bob.server_has_live_docs());
    assert!(!bob.server_deletes_comments());
    // Long enough to be asked for, if it were.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(bobs.doc.now().state, LiveState::Offline);
    bobs.write(8, 0, " still");
    let waits = || async { bob.keeps_unsent_docs() == 2 };
    assert!(eventually(T, waits).await, "both wait on disk");
    assert!(
        bob.doc_copies().unwrap().is_empty(),
        "and neither is a copy"
    );

    t.env.stop_server().await;
    support::gone_offline(&[&bob]).await;
    t.env.start_server().await;
    back_online(&[&bob]).await;
    assert!(bob.server_has_docs());
    bobs.is(LiveState::Live).await;
    bobs.shows("one more still").await;
    bobs.all_sent().await;
    assert!(eventually(T, || async { bob.keeps_unsent_docs() == 0 }).await);
    assert_eq!(t.text().await, "one more still");
    let closed = Screen::of(&bob, other).await;
    closed.shows("two more").await;
    assert!(bob.doc_copies().unwrap().is_empty());
    bob.shutdown().await;
    t.alice.shutdown().await;
}

/// Bob opened the page, and a second one, and left them: both are on his disk. He's a member like
/// others.
async fn bob_has_read_two(t: &Two, proxy: &FaultProxy) -> (ClientHandle, DocId) {
    sqlx::query("UPDATE memberships SET role = 'member' WHERE workspace_id = $1 AND user_id = $2")
        .bind(t.env.s.ws_a.as_uuid())
        .bind(t.env.s.bob.as_uuid())
        .execute(&t.env.pool)
        .await
        .unwrap();
    let other = t.alice.new_doc(t.env.s.ws_a, None, "Other", "two").await;
    let other = other.unwrap().summary.id;
    let bob = t.env.client_via(proxy, "bob").await;
    back_online(&[&bob]).await;
    for doc in [t.doc, other] {
        drop(Screen::of(&bob, doc).await);
        let kept = || async { bob.keeps_doc_page(doc).is_some() };
        assert!(eventually(T, kept).await, "{doc} is kept");
    }
    (bob, other)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn pages_opened_lately_are_read_without_a_connection_after_a_restart(pool: PgPool) {
    let t = Two::new(pool, "one").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let (bob, _) = bob_has_read_two(&t, &proxy).await;
    cut_off(&proxy, &bob).await;
    bob.shutdown().await;
    let alices = Screen::of(&t.alice, t.doc).await;
    alices.write(3, 0, " more");
    alices.all_sent().await;

    let bob = again(&t.env, &proxy, "bob").await;
    let bobs = Screen::on(&bob, t.doc);
    bobs.shows("one").await;
    let now = bobs.doc.now();
    assert_eq!(
        (now.state, now.doc.unwrap().title),
        (LiveState::Offline, "Plan".into())
    );
    assert!(now.kept_at.is_some());
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(bobs.doc.write(&edit), Err(CantWrite::NotYet));

    proxy.set_accepting(true);
    bobs.shows("one more").await;
    bobs.is(LiveState::Live).await;
    assert_eq!(bobs.doc.now().kept_at, None);
    bobs.write(0, 0, "Now ");
    alices.shows("Now one more").await;
    bob.shutdown().await;
    t.alice.shutdown().await;
}

/// One way to lose a page while away, and what stays of the two then.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Loses {
    Closed,
    Deleted,
    Workspace,
}

async fn a_page_goes(pool: PgPool, loses: Loses) {
    let t = Two::new(pool, "one").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let (bob, other) = bob_has_read_two(&t, &proxy).await;
    cut_off(&proxy, &bob).await;
    bob.shutdown().await;
    match loses {
        Loses::Closed => {
            let from = t.alice.doc_access(t.doc).await.unwrap().version;
            let to = SetDocAccessRequest {
                from,
                everyone: false,
                roles: Vec::new(),
                people: Vec::new(),
                changers: DocChangers::AsAbove,
                change_roles: Vec::new(),
                change_people: Vec::new(),
            };
            t.alice.set_doc_access(t.doc, &to).await.unwrap();
        }
        Loses::Deleted => t.alice.delete_doc(t.doc, 0).await.unwrap(),
        Loses::Workspace => {
            let removed = t.alice.remove_member(t.env.s.ws_a, t.env.s.bob);
            removed.await.unwrap();
        }
    }
    // Nobody can tell yet.
    let bob = again(&t.env, &proxy, "bob").await;
    assert!(bob.keeps_doc_page(t.doc).is_some());
    proxy.set_accepting(true);
    let gone = || async { bob.keeps_doc_page(t.doc).is_none() };
    assert!(
        eventually(T, gone).await,
        "{loses:?}: though nobody opened it"
    );
    if loses == Loses::Workspace {
        assert_eq!(bob.keeps_doc_page(other), None);
    } else {
        back_online(&[&bob]).await;
        // Long enough for what's asked as it connects.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(bob.keeps_doc_page(other).is_some(), "{loses:?}");
    }
    bob.shutdown().await;
    t.alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_closed_to_you_while_you_were_away_goes(pool: PgPool) {
    a_page_goes(pool, Loses::Closed).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_deleted_while_you_were_away_goes(pool: PgPool) {
    a_page_goes(pool, Loses::Deleted).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_pages_of_a_community_go_as_you_are_removed(pool: PgPool) {
    a_page_goes(pool, Loses::Workspace).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_leaves_no_page_on_the_disk(pool: PgPool) {
    let t = Two::new(pool, "a text that only members read").await;
    let proxy = FaultProxy::start(t.env.addr).await;
    let (bob, _) = bob_has_read_two(&t, &proxy).await;
    // One is open as he signs out.
    let _bobs = Screen::of(&bob, t.doc).await;
    let cache = cache_of(&t.env, &proxy, "bob", t.env.s.bob);
    assert!(cache.exists());
    bob.logout().await.unwrap();
    let beside = std::fs::read_dir(cache.parent().unwrap()).unwrap();
    let words = "a text that only members read".as_bytes();
    for file in beside
        .map(|file| file.unwrap().path())
        .filter(|path| path.is_file())
    {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !bytes.windows(words.len()).any(|at| at == words),
            "{file:?}"
        );
    }
    assert!(!cache.exists());
    t.alice.shutdown().await;
}
