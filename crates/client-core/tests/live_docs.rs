//! Typing together from real clients to a real server (`docs.live.v1`): all end with the same
//! text whatever gets lost, and nothing that was written is gone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, back_online, cut_off, eventually};
use yapp_client_core::ClientHandle;
use yapp_client_core::live_docs::{CantWrite, LiveDoc, LiveState, WhyCopied};
use yapp_domain::{DocEdit, DocId, UserId};
use yapp_protocol::docs_live::DocSelection;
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
        assert!(shows.await, "{text:?} and not {:?}", self.shows.borrow());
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

    async fn text(&self) -> String {
        let screen = Screen::of(&self.alice, self.doc).await;
        screen.shows.take()
    }
}

/// `user`'s device, started again.
async fn again(env: &Env, proxy: &FaultProxy, user: &str) -> ClientHandle {
    let origin = format!("http://{}", proxy.addr()).parse().unwrap();
    let client = ClientHandle::restore(env.config(origin, user)).await;
    client.unwrap().expect("still signed in")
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
    // It moves with what Bob writes, before the server says a word.
    bobs.write(0, 0, "x");
    assert!(sees(&bobs, t.env.s.alice, 6));

    let list = t.alice.watch_docs(t.env.s.ws_a);
    let open = || async { list.now().get(&t.doc).is_some_and(|there| there == &both) };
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
    assert!(t.alice.doc_copies().unwrap().is_empty());
    assert!(bob.doc_copies().unwrap().is_empty() && dan.doc_copies().unwrap().is_empty());
    drop(screens);
    for client in [bob, dan, t.alice] {
        client.shutdown().await;
    }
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
