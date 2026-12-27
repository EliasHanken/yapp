//! Terminals shared in calls (`terminal.v1`, T91): who may share one, when the media
//! server lets them send, who is listed as watching, and that all of it ends the moment
//! it may no longer be. The media server is a fake that keeps to what it's told
//! (`support/media.rs`); `crates/media-livekit/tests/terminal.rs` asks a real one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/media.rs"]
mod media;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::StreamExt;
use media::{ALL, Asked, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use voice::{VOICE_APP, state_where};
use yapp_domain::{ChannelId, RoleId, SessionId, TerminalId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::ListSessionsResponse;
use yapp_protocol::terminal::{MAX_TERMINALS, TerminalShareDto};
use yapp_protocol::version::FEATURES_HEADER;
use yapp_server::app::Config;
use yapp_server::authz::MediaRights;
use yapp_server::hub::TerminalRefused;
use yapp_server::media::{Suspects, reconcile};

const APP: &[&str] = &[
    "resume.v1",
    "directory.v1",
    "voice.v1",
    "moderation.v1",
    "voice.host.v1",
    "terminal.v1",
];
/// Rooms aren't checked against the seats during a test that doesn't wait for it.
const NEVER: Duration = Duration::from_secs(3600);
const OFTEN: Duration = Duration::from_millis(50);
/// Long enough for a frame that was coming to have come.
const QUIET: Duration = Duration::from_millis(300);

const TERMINAL: &str = "/v1/voice/terminal";
const WATCHING: &str = "/v1/voice/terminal/watching";
const WATCHERS: &str = "/v1/voice/terminal/watchers";

/// Who watches a share, as its device was told.
#[derive(Debug, PartialEq, Eq)]
struct Listed {
    id: TerminalId,
    watchers: Vec<UserId>,
    fresh: Vec<UserId>,
}

struct Person {
    id: UserId,
    token: String,
    ws: Ws,
}

impl Person {
    async fn new(c: &Ctx, id: UserId, token: String) -> Person {
        let ws = c.gateway_with(&token, APP).await;
        Person { id, token, ws }
    }

    /// The next list of who watches their terminal.
    async fn listed(&mut self) -> Listed {
        self.listed_before_leaves(None).await
    }

    /// The next list, which has to come before word that `who` left the room.
    async fn listed_before_leaves(&mut self, who: Option<UserId>) -> Listed {
        next_matching(&mut self.ws, "who watches", |f| match f {
            ServerFrame::VoiceLeft { user_id, .. } if Some(user_id) == who => {
                panic!("they left, and the list still has them")
            }
            ServerFrame::TerminalWatchers {
                id,
                watchers,
                fresh,
            } => Some(Listed {
                id,
                watchers,
                fresh,
            }),
            _ => None,
        })
        .await
    }
}

/// Alice (the owner), mira (a moderator), bob and kim in a private room of workspace A,
/// all connected to its media room.
struct Call {
    c: Ctx,
    media: Arc<FakeMedia>,
    room: ChannelId,
    other: ChannelId,
    alice: Person,
    mira: Person,
    bob: Person,
    kim: Person,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        Call::checked_every(pool, NEVER).await
    }

    async fn checked_every(pool: PgPool, reconcile: Duration) -> Call {
        Call::with(pool, reconcile, |_| {}).await
    }

    /// With a server set up as `change` says.
    async fn with(pool: PgPool, reconcile: Duration, change: impl FnOnce(&mut Config)) -> Call {
        let media = FakeMedia::new();
        let mut config = Config {
            voice_recheck: NEVER,
            voice_changes_per_user: (1000, Duration::from_secs(10)),
            login_attempts: (1000, Duration::from_secs(60)),
            ..media.config(reconcile)
        };
        change(&mut config);
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let alice = Person::new(&c, c.s.alice, c.login("alice").await).await;
        let room = c.room(&alice.token, ws, "lounge", "private").await;
        let other = c.room(&alice.token, ws, "studio", "public").await;
        let (id, token) = c.joined("mira", ws, "moderator").await;
        let mira = Person::new(&c, id, token).await;
        let bob = Person::new(&c, c.s.bob, c.login("bob").await).await;
        let (id, token) = c.joined("kim", ws, "member").await;
        let kim = Person::new(&c, id, token).await;
        let call = Call {
            c,
            media,
            room,
            other,
            alice,
            mira,
            bob,
            kim,
        };
        for person in [&call.mira, &call.bob, &call.kim] {
            call.let_in(person).await;
        }
        for person in [&call.alice, &call.mira, &call.bob, &call.kim] {
            call.sit(person).await;
        }
        call
    }

    async fn let_in(&self, person: &Person) {
        let path = format!("/v1/channels/{}/members/{}", self.room, person.id);
        let r = self.ask(&self.alice, Method::PUT, &path).await;
        assert!(r.status().is_success(), "{}", r.status());
    }

    async fn sit(&self, person: &Person) {
        let pass = self.c.sit(&person.token, self.room).await.media.unwrap();
        assert!(self.media.enter(&pass));
    }

    async fn ask(&self, who: &Person, method: Method, path: &str) -> Response {
        self.c.ask(&who.token, method, path, &json!({})).await
    }

    /// `person` shares a terminal.
    async fn share(&self, person: &Person) -> TerminalShareDto {
        let r = self.ask(person, Method::PUT, TERMINAL).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// The session `person`'s device signed in with.
    async fn session(&self, person: &Person) -> SessionId {
        let r = self.ask(person, Method::GET, "/v1/sessions").await;
        let sessions = r.json::<ListSessionsResponse>().await.unwrap().sessions;
        sessions.iter().find(|s| s.current).unwrap().id
    }

    async fn rename(&self, table: &str, to: &str) {
        let sql = format!("ALTER TABLE {table} RENAME TO {to}");
        let renamed = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&self.c.pool);
        renamed.await.unwrap();
    }

    async fn stop(&self, person: &Person) {
        let r = self.ask(person, Method::DELETE, TERMINAL).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// The rooms are checked against the seats once.
    async fn check(&self, suspects: &mut Suspects) {
        let hub = &self.c.srv.state().hub;
        reconcile(self.media.as_ref(), hub, suspects).await.unwrap();
    }

    async fn watch(&self, who: &Person, whose: &Person) -> Response {
        let named = json!({ "user_id": whose.id });
        let watching = self.c.ask(&who.token, Method::PUT, WATCHING, &named);
        watching.await
    }

    async fn unwatch(&self, who: &Person, whose: &Person) {
        let named = json!({ "user_id": whose.id });
        let r = self.c.ask(&who.token, Method::DELETE, WATCHING, &named);
        assert_eq!(r.await.status(), StatusCode::NO_CONTENT);
    }

    /// `who` takes `whom` off their terminal.
    async fn take_off(&self, who: &Person, whom: UserId) -> Response {
        let named = json!({ "user_id": whom });
        let off = self.c.ask(&who.token, Method::DELETE, WATCHERS, &named);
        off.await
    }

    /// The share others see `person` have.
    fn shown(&self, person: &Person) -> Option<TerminalId> {
        let seat = self.c.seat(self.room, person.id)?;
        seat.terminal.map(|t| t.id)
    }

    fn may_send_data(&self, person: &Person) -> Option<bool> {
        self.media.may_send_data(person.id, self.room)
    }

    /// The media server takes nothing from `person` now: not there, or no data.
    async fn sends_nothing(&self, person: &Person) -> bool {
        eventually(|| self.may_send_data(person) != Some(true)).await
    }

    /// How often the media server was told what `person` may send.
    fn told(&self, person: &Person) -> usize {
        let asked = self.media.asked_about(person.id, self.room);
        let told = asked.iter().filter(|a| matches!(a, Asked::Restrict(..)));
        told.count()
    }

    /// It was told at least `times`.
    async fn told_about(&self, person: &Person, times: usize) -> bool {
        eventually(|| self.told(person) >= times).await
    }

    async fn block(&self, who: &Person, whom: &Person, on: bool) {
        let path = format!("/v1/account/blocks/{}", whom.id);
        let method = if on { Method::PUT } else { Method::DELETE };
        let r = self.ask(who, method, &path).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
}

/// No frame about a terminal comes for a moment.
async fn nothing_about_terminals(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(text) = frame {
            let frame: Value = serde_json::from_str(&text).unwrap();
            let kind = frame["t"].as_str().unwrap();
            assert!(!kind.starts_with("terminal."), "{why}: got {text}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_sharers_device_alone_hears_who_watches(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let share = call.share(&call.alice).await;
    let id = share.id;
    let seen = state_where(&mut call.bob.ws, call.alice.id, "her terminal", |s| {
        s.terminal.is_some()
    })
    .await;
    assert_eq!((seen.terminal, seen.sharing), (Some(share), None));
    let listed = |watchers: Vec<UserId>, fresh: Vec<UserId>| Listed {
        id,
        watchers,
        fresh,
    };
    assert_eq!(call.alice.listed().await, listed(vec![], vec![]));

    let (bob, kim) = (call.bob.id, call.kim.id);
    let watching = call.watch(&call.bob, &call.alice).await;
    assert_eq!(watching.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.alice.listed().await, listed(vec![bob], vec![bob]));
    call.watch(&call.kim, &call.alice).await;
    let mut both = vec![bob, kim];
    both.sort();
    assert_eq!(
        call.alice.listed().await,
        listed(both, vec![kim]),
        "only whoever just came gets a fresh screen"
    );

    // Shared again (her app connected to the media server anew): the same share.
    assert_eq!(call.share(&call.alice).await, share);
    assert_eq!(call.alice.listed().await.watchers.len(), 2);

    call.unwatch(&call.bob, &call.alice).await;
    assert_eq!(call.alice.listed().await, listed(vec![kim], vec![]));
    nothing_about_terminals(&mut call.bob.ws, "he stopped by himself").await;
    nothing_about_terminals(&mut call.kim.ws, "who watches is alice's to know").await;
}

/// Someone may lose a share without a word reaching their app in time. What it asks then
/// is about the share they said yes to, and can't begin another.
#[sqlx::test(migrations = "./migrations")]
async fn going_on_with_a_share_never_begins_one(pool: PgPool) {
    let call = Call::start(pool).await;
    let id = call.share(&call.alice).await.id;
    let again = async |id: TerminalId| {
        let path = format!("{TERMINAL}/shares/{id}");
        call.ask(&call.alice, Method::PUT, &path).await.status()
    };
    // Her app connected to the media server anew.
    let pass = call.c.media_pass(&call.alice.token).await;
    assert!(call.media.enter(&pass.json().await.unwrap()));
    assert_eq!(call.may_send_data(&call.alice), Some(false));
    assert_eq!(again(id).await, StatusCode::NO_CONTENT);
    assert_eq!(call.may_send_data(&call.alice), Some(true));
    assert_eq!(call.shown(&call.alice), Some(id), "the same one");

    call.stop(&call.alice).await;
    assert_eq!(again(id).await, StatusCode::NOT_FOUND);
    assert_eq!(call.shown(&call.alice), None, "none began");
    assert!(call.sends_nothing(&call.alice).await);

    // Asking about another ends the one there is: the app says it may send nothing.
    call.share(&call.alice).await;
    assert_eq!(again(id).await, StatusCode::NOT_FOUND);
    assert_eq!(call.shown(&call.alice), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn data_is_allowed_only_while_sharing(pool: PgPool) {
    let call = Call::start(pool).await;
    assert_eq!(call.may_send_data(&call.alice), Some(false));
    call.share(&call.alice).await;
    assert_eq!(call.may_send_data(&call.alice), Some(true));
    let sources = call.media.may_send(call.alice.id, call.room);
    assert_eq!(sources.as_deref(), Some(&ALL[..]), "and all the rest still");
    call.watch(&call.bob, &call.alice).await;
    assert_eq!(call.may_send_data(&call.bob), Some(false), "watching");

    call.stop(&call.alice).await;
    assert!(call.sends_nothing(&call.alice).await);
    let sources = call.media.may_send(call.alice.id, call.room);
    assert_eq!(sources.as_deref(), Some(&ALL[..]), "she's heard as before");
    call.stop(&call.alice).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_is_shared_unless_the_media_server_says_she_may_send(pool: PgPool) {
    let mut call = Call::start(pool).await;
    // It fails.
    call.media.broken.store(true, Ordering::SeqCst);
    let r = call.ask(&call.alice, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    call.media.broken.store(false, Ordering::SeqCst);
    assert_eq!(call.shown(&call.alice), None);
    let watching = call.watch(&call.bob, &call.alice).await;
    assert_eq!(watching.status(), StatusCode::NOT_FOUND);
    // It doesn't answer: nobody sees a share meanwhile, nor after.
    call.media.silent.store(true, Ordering::SeqCst);
    let waiting = call.ask(&call.alice, Method::PUT, TERMINAL);
    let look = async {
        tokio::time::sleep(QUIET).await;
        let watching = call.watch(&call.bob, &call.alice).await;
        (call.shown(&call.alice), watching.status())
    };
    let (r, meanwhile) = tokio::join!(waiting, look);
    assert_eq!(meanwhile, (None, StatusCode::NOT_FOUND));
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(call.shown(&call.alice), None);
    call.media.silent.store(false, Ordering::SeqCst);
    // She isn't in its room yet.
    call.media.leave(call.alice.id, call.room);
    let r = call.ask(&call.alice, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(call.shown(&call.alice), None);
    nothing_about_terminals(&mut call.alice.ws, "nothing was shared").await;

    // One that went on is over when it can't be confirmed again.
    call.sit(&call.alice).await;
    let share = call.share(&call.alice).await;
    call.watch(&call.bob, &call.alice).await;
    state_where(&mut call.bob.ws, call.alice.id, "her terminal", |s| {
        s.terminal == Some(share)
    })
    .await;
    call.media.broken.store(true, Ordering::SeqCst);
    let r = call.ask(&call.alice, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    state_where(&mut call.bob.ws, call.alice.id, "it's over", |s| {
        s.terminal.is_none()
    })
    .await;
}

/// Two requests about one person can cross on their way to the media server. What was
/// read first and arrives last isn't what stays.
#[sqlx::test(migrations = "./migrations")]
async fn a_yes_that_arrives_after_the_stop_doesnt_stay(pool: PgPool) {
    let call = Call::start(pool).await;
    call.media.change.hold_next();
    let sharing = call.ask(&call.alice, Method::PUT, TERMINAL);
    let stopping = async {
        call.media.change.reached().await;
        let told = call.told(&call.alice);
        call.stop(&call.alice).await;
        assert!(
            call.told_about(&call.alice, told + 1).await,
            "the stop arrives"
        );
        call.media.change.let_go();
    };
    let (r, ()) = tokio::join!(sharing, stopping);
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "stopped meanwhile");
    assert_eq!(call.shown(&call.alice), None);
    assert!(call.sends_nothing(&call.alice).await);
    tokio::time::sleep(QUIET).await;
    assert_eq!(call.may_send_data(&call.alice), Some(false));
}

/// Her app gave up on the request, or lost its connection: she may not be left with the
/// right to send while nobody sees a share.
#[sqlx::test(migrations = "./migrations")]
async fn a_request_given_up_on_leaves_no_right_to_send(pool: PgPool) {
    let call = Call::start(pool).await;
    call.media.answer.hold_next();
    let mut app = TcpStream::connect(call.c.srv.addr).await.unwrap();
    let ask = format!(
        "PUT {TERMINAL} HTTP/1.1\r\nhost: yapp\r\n{FEATURES_HEADER}: terminal.v1\r\n\
         authorization: Bearer {}\r\n\r\n",
        call.alice.token
    );
    app.write_all(ask.as_bytes()).await.unwrap();
    assert!(eventually(|| call.may_send_data(&call.alice) == Some(true)).await);
    drop(app);
    assert_eq!(call.shown(&call.alice), None);
    // As long as the media server may take to answer.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(call.sends_nothing(&call.alice).await);
}

/// She asks to confirm a share that goes on, and is refused before the media server is
/// asked: her app reads any error as "send nothing", so nobody may be left thinking that
/// she shares.
#[sqlx::test(migrations = "./migrations")]
async fn a_share_ends_when_confirming_it_again_is_refused(pool: PgPool) {
    let call = Call::with(pool, NEVER, |config| {
        config.voice_changes_per_user = (3, Duration::from_secs(60));
    })
    .await;
    for _ in 0..3 {
        call.share(&call.alice).await;
    }
    let r = call.ask(&call.alice, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let said: Value = r.json().await.unwrap();
    assert_eq!(said["error"]["limit"], "voice", "{said}");
    assert_eq!(call.shown(&call.alice), None, "too often");
    assert!(call.sends_nothing(&call.alice).await);

    call.share(&call.bob).await;
    call.rename("member_timeouts", "elsewhere").await;
    let r = call.ask(&call.bob, Method::PUT, TERMINAL).await;
    call.rename("elsewhere", "member_timeouts").await;
    assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(call.shown(&call.bob), None, "nobody could say if he may");
    assert!(call.sends_nothing(&call.bob).await);
}

/// The media server is slow to answer her first request, and quick with the next: that
/// the first came to nothing doesn't end what the second got.
#[sqlx::test(migrations = "./migrations")]
async fn a_late_failure_doesnt_end_what_a_later_request_got(pool: PgPool) {
    let call = Call::start(pool).await;
    call.media.change.hold_next();
    let slow = call.ask(&call.alice, Method::PUT, TERMINAL);
    let again = async {
        call.media.change.reached().await;
        call.share(&call.alice).await
    };
    let (slow, share) = tokio::join!(slow, again);
    assert_eq!(slow.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(call.shown(&call.alice), Some(share.id));
    tokio::time::sleep(QUIET).await;
    assert_eq!(call.may_send_data(&call.alice), Some(true));
}

/// He leaves while he shares and is back before the media server heard of it: his app
/// kept its connection there, and with it the right to send.
#[sqlx::test(migrations = "./migrations")]
async fn leaving_and_coming_back_at_once_keeps_no_right_to_send(pool: PgPool) {
    let call = Call::start(pool).await;
    // What follows of bob's waits behind this.
    call.share(&call.bob).await;
    call.media.answer.hold_next();
    call.stop(&call.bob).await;
    call.media.answer.reached().await;
    call.share(&call.bob).await;

    let r = call.ask(&call.bob, Method::DELETE, "/v1/voice").await;
    assert!(r.status().is_success());
    // He sits again, and it takes a while to read what he may do.
    let mut held = call.c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE voice_mutes IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let back = call.c.sit(&call.bob.token, call.room);
    let read = async {
        assert!(eventually(|| call.c.seat(call.room, call.bob.id).is_some()).await);
        call.media.answer.let_go();
        // Time for what waited to be carried out before that is read.
        tokio::time::sleep(QUIET).await;
        held.rollback().await.unwrap();
    };
    tokio::join!(back, read);
    assert!(call.sends_nothing(&call.bob).await);
    assert!(call.may_send_data(&call.bob).is_some(), "he's still there");
}

/// Ways for bob not to be there, or not to be allowed, any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    Leaves,
    JoinsAgain,
    GoesElsewhere,
    TimedOut,
    Disconnected,
    Moved,
    LosesTheRoom,
    LosesTheRole,
    KeptOut,
    RemovedFromTheWorkspace,
    SignsOut,
    LosesTheConnection,
    TakesTheCallToAnotherDevice,
}

const EVERY_WAY: [Gone; 13] = [
    Gone::Leaves,
    Gone::JoinsAgain,
    Gone::GoesElsewhere,
    Gone::TimedOut,
    Gone::Disconnected,
    Gone::Moved,
    Gone::LosesTheRoom,
    Gone::LosesTheRole,
    Gone::KeptOut,
    Gone::SignsOut,
    Gone::LosesTheConnection,
    Gone::TakesTheCallToAnotherDevice,
    Gone::RemovedFromTheWorkspace,
];

impl Call {
    /// It happens to bob.
    async fn bob_goes(&mut self, way: Gone) {
        let (ws, room, bob) = (self.c.s.ws_a, self.room, self.bob.id);
        let ok = |r: Response| assert!(r.status().is_success(), "{way:?}: {}", r.status());
        match way {
            Gone::Leaves => ok(self.ask(&self.bob, Method::DELETE, "/v1/voice").await),
            Gone::JoinsAgain => {
                self.c.sit(&self.bob.token, room).await;
            }
            Gone::GoesElsewhere => {
                self.c.sit(&self.bob.token, self.other).await;
            }
            Gone::TimedOut => {
                let done = self.c.time_out(&self.mira.token, ws, bob, 60).await;
                assert_eq!(done, StatusCode::NO_CONTENT);
            }
            Gone::Disconnected => {
                let path = format!("/v1/channels/{room}/voice/{bob}");
                ok(self.ask(&self.mira, Method::DELETE, &path).await);
            }
            Gone::Moved => {
                let body = json!({ "to": self.other, "user_ids": [bob] });
                let path = format!("/v1/channels/{room}/voice/move");
                let token = &self.mira.token;
                ok(self.c.ask(token, Method::POST, &path, &body).await);
            }
            Gone::LosesTheRoom => {
                let path = format!("/v1/channels/{room}/members/{bob}");
                ok(self.ask(&self.alice, Method::DELETE, &path).await);
            }
            Gone::LosesTheRole => {
                let role = self.in_by_a_role(bob).await;
                let path = format!("/v1/workspaces/{ws}/roles/{role}");
                ok(self.ask(&self.alice, Method::DELETE, &path).await);
            }
            Gone::KeptOut => {
                let body = json!({ "minutes": 60, "reason": "" });
                let path = format!("/v1/channels/{room}/bans/{bob}");
                let token = &self.mira.token;
                ok(self.c.ask(token, Method::PUT, &path, &body).await);
            }
            Gone::RemovedFromTheWorkspace => {
                let path = format!("/v1/workspaces/{ws}/members/{bob}");
                ok(self.ask(&self.alice, Method::DELETE, &path).await);
            }
            Gone::SignsOut => {
                ok(self
                    .ask(&self.bob, Method::DELETE, "/v1/sessions/current")
                    .await);
            }
            Gone::LosesTheConnection => self.bob.ws.close(None).await.unwrap(),
            Gone::TakesTheCallToAnotherDevice => {
                let token = self.c.login("bob").await;
                let there = Person::new(&self.c, bob, token).await;
                self.c.sit(&there.token, room).await;
            }
        }
    }

    /// `user` is in the room by a role, and no longer by name.
    async fn in_by_a_role(&self, user: UserId) -> RoleId {
        let role = RoleId::new();
        sqlx::query(
            "WITH made AS (INSERT INTO workspace_roles (id, workspace_id, name) \
                 VALUES ($1, $2, 'Crew')), \
             opens AS (INSERT INTO channel_roles (role_id, workspace_id, channel_id, use) \
                 VALUES ($1, $2, $3, 'see')), \
             given AS (INSERT INTO member_roles (role_id, workspace_id, user_id) \
                 VALUES ($1, $2, $4)) \
             DELETE FROM channel_members WHERE channel_id = $3 AND user_id = $4",
        )
        .bind(role.as_uuid())
        .bind(self.c.s.ws_a.as_uuid())
        .bind(self.room.as_uuid())
        .bind(user.as_uuid())
        .execute(&self.c.pool)
        .await
        .unwrap();
        role
    }

    /// Bob is back in the room as before.
    async fn bob_comes_back(&mut self) {
        let lifted = (self.c)
            .lift_timeout(&self.alice.token, self.c.s.ws_a, self.bob.id)
            .await;
        assert_eq!(lifted, StatusCode::NO_CONTENT);
        let ban = format!("/v1/channels/{}/bans/{}", self.room, self.bob.id);
        let lifted = self.ask(&self.alice, Method::DELETE, &ban).await;
        assert_eq!(lifted.status(), StatusCode::NO_CONTENT);
        self.let_in(&self.bob).await;
        let token = self.c.login("bob").await;
        self.bob = Person::new(&self.c, self.bob.id, token).await;
        self.sit(&self.bob).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_no_longer_watch_is_off_the_list_at_once(pool: PgPool) {
    let mut call = Call::start(pool).await;
    for way in EVERY_WAY {
        let id = call.share(&call.alice).await.id;
        assert_eq!(call.alice.listed().await.watchers, []);
        let watching = call.watch(&call.bob, &call.alice).await;
        assert_eq!(watching.status(), StatusCode::NO_CONTENT, "{way:?}");
        assert_eq!(call.alice.listed().await.watchers, [call.bob.id]);

        call.bob_goes(way).await;
        let after = call.alice.listed_before_leaves(Some(call.bob.id)).await;
        assert_eq!((after.id, after.watchers), (id, vec![]), "{way:?}");
        assert_eq!(call.shown(&call.alice), Some(id), "{way:?}: hers goes on");
        if way == Gone::TimedOut {
            // He's still in the room, so he's told to clear it, and may not come back.
            let told = next_matching(&mut call.bob.ws, "it's gone", |f| match f {
                ServerFrame::TerminalUnwatched { user_id, id } => Some((user_id, id)),
                _ => None,
            });
            assert_eq!(told.await, (call.alice.id, id));
            let again = call.watch(&call.bob, &call.alice).await;
            assert_eq!(again.status(), StatusCode::FORBIDDEN);
        }
        call.stop(&call.alice).await;
        if way != Gone::RemovedFromTheWorkspace {
            call.bob_comes_back().await;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_share_ends_with_whatever_let_her_have_it(pool: PgPool) {
    let mut call = Call::start(pool).await;
    for way in EVERY_WAY {
        let id = call.share(&call.bob).await.id;
        call.watch(&call.kim, &call.bob).await;
        assert_eq!(call.may_send_data(&call.bob), Some(true), "{way:?}");
        state_where(&mut call.kim.ws, call.bob.id, "his terminal", |s| {
            s.terminal.is_some_and(|t| t.id == id)
        })
        .await;

        call.bob_goes(way).await;
        // Kim's app clears it by this, whatever became of bob's.
        let bob = call.bob.id;
        next_matching(&mut call.kim.ws, "it's over", |f| match f {
            ServerFrame::VoiceJoined(s) if s.user_id == bob => s.terminal.is_none().then_some(()),
            ServerFrame::VoiceLeft { user_id, .. } => (user_id == bob).then_some(()),
            _ => None,
        })
        .await;
        assert!(call.sends_nothing(&call.bob).await, "{way:?}");
        let watching = call.watch(&call.kim, &call.bob).await;
        assert_eq!(watching.status(), StatusCode::NOT_FOUND, "{way:?}");
        if way == Gone::TimedOut {
            let r = call.ask(&call.bob, Method::PUT, TERMINAL).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN);
        }
        if way != Gone::RemovedFromTheWorkspace {
            call.bob_comes_back().await;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_either_way_ends_watching_and_isnt_told(pool: PgPool) {
    let mut call = Call::start(pool).await;
    for bob_blocks in [true, false] {
        let id = call.share(&call.alice).await.id;
        call.watch(&call.bob, &call.alice).await;
        call.watch(&call.kim, &call.alice).await;
        while call.alice.listed().await.watchers.len() < 2 {}

        let (who, whom) = match bob_blocks {
            true => (&call.bob, &call.alice),
            false => (&call.alice, &call.bob),
        };
        call.block(who, whom, true).await;
        assert_eq!(call.alice.listed().await.watchers, [call.kim.id]);
        next_matching(&mut call.bob.ws, "it's gone", |f| {
            matches!(f, ServerFrame::TerminalUnwatched { id: gone, .. } if gone == id).then_some(())
        })
        .await;
        let again = call.watch(&call.bob, &call.alice).await;
        assert_eq!(again.status(), StatusCode::FORBIDDEN);
        // As for someone she took off herself.
        call.take_off(&call.alice, call.kim.id).await;
        let removed = call.watch(&call.kim, &call.alice).await;
        assert_eq!(removed.status(), StatusCode::FORBIDDEN);
        assert_eq!(removed.text().await.unwrap(), again.text().await.unwrap());

        let (who, whom) = match bob_blocks {
            true => (&call.bob, &call.alice),
            false => (&call.alice, &call.bob),
        };
        call.block(who, whom, false).await;
        call.stop(&call.alice).await;
        while !call.alice.listed().await.watchers.is_empty() {}
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_taken_off_stays_off_for_that_share(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let id = call.share(&call.alice).await.id;
    call.watch(&call.bob, &call.alice).await;
    while call.alice.listed().await.watchers.is_empty() {}
    let not_hers = call.take_off(&call.kim, call.bob.id).await;
    assert_eq!(not_hers.status(), StatusCode::NOT_FOUND, "kim shares none");
    let r = call.take_off(&call.alice, call.bob.id).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.alice.listed().await.watchers, []);
    next_matching(&mut call.bob.ws, "it's gone", |f| {
        matches!(f, ServerFrame::TerminalUnwatched { id: gone, .. } if gone == id).then_some(())
    })
    .await;
    call.sit(&call.bob).await;
    let again = call.watch(&call.bob, &call.alice).await;
    assert_eq!(again.status(), StatusCode::FORBIDDEN, "joining again too");

    call.stop(&call.alice).await;
    let another = call.share(&call.alice).await;
    assert_ne!(another.id, id);
    let watching = call.watch(&call.bob, &call.alice).await;
    assert_eq!(watching.status(), StatusCode::NO_CONTENT);
}

/// Apps from before `terminal.watching.v1` name the person in the address. It's the same
/// watching: what's begun by one is ended by the other, and the same people are refused.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_names_the_person_in_the_address_watches_as_before(pool: PgPool) {
    let mut call = Call::start(pool).await;
    call.share(&call.alice).await;
    let watch = format!("{TERMINAL}/{}/watch", call.alice.id);
    let off = format!("{TERMINAL}/watchers/{}", call.bob.id);
    let no_content = StatusCode::NO_CONTENT;

    let r = call.ask(&call.bob, Method::PUT, &watch).await;
    assert_eq!(r.status(), no_content);
    while call.alice.listed().await.watchers != [call.bob.id] {}
    call.unwatch(&call.bob, &call.alice).await;
    assert_eq!(call.alice.listed().await.watchers, []);

    call.watch(&call.kim, &call.alice).await;
    assert_eq!(call.alice.listed().await.watchers, [call.kim.id]);
    let r = call.ask(&call.kim, Method::DELETE, &watch).await;
    assert_eq!(r.status(), no_content);
    assert_eq!(call.alice.listed().await.watchers, []);

    let not_hers = call.ask(&call.kim, Method::DELETE, &off).await;
    assert_eq!(not_hers.status(), StatusCode::NOT_FOUND, "kim shares none");
    let r = call.ask(&call.alice, Method::DELETE, &off).await;
    assert_eq!(r.status(), no_content);
    for r in [
        call.ask(&call.bob, Method::PUT, &watch).await,
        call.watch(&call.bob, &call.alice).await,
    ] {
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "taken off either way");
    }
}

/// The body is somebody else's word: without a person in it nothing happens.
#[sqlx::test(migrations = "./migrations")]
async fn watching_without_saying_whose_is_refused(pool: PgPool) {
    let call = Call::start(pool).await;
    call.share(&call.alice).await;
    for (method, path) in [
        (Method::PUT, WATCHING),
        (Method::DELETE, WATCHING),
        (Method::DELETE, WATCHERS),
    ] {
        for body in [json!({}), json!({ "user_id": "alice" })] {
            let r = call.c.ask(&call.bob.token, method.clone(), path, &body);
            assert!(r.await.status().is_client_error(), "{method} {path} {body}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_fresh_screen_comes_at_most_every_two_seconds(pool: PgPool) {
    let mut call = Call::start(pool).await;
    call.share(&call.alice).await;
    let bob = call.bob.id;
    call.watch(&call.bob, &call.alice).await;
    while call.alice.listed().await.fresh != [bob] {}
    // Going and coming back is no way round it.
    call.unwatch(&call.bob, &call.alice).await;
    let soon = call.watch(&call.bob, &call.alice).await;
    assert_eq!(soon.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = soon.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=2).contains(&wait), "{wait}");
    let other = call.watch(&call.kim, &call.alice).await;
    assert_eq!(other.status(), StatusCode::NO_CONTENT, "kim's is hers");
    tokio::time::sleep(Duration::from_secs(wait)).await;
    let later = call.watch(&call.bob, &call.alice).await;
    assert_eq!(later.status(), StatusCode::NO_CONTENT);
    while call.alice.listed().await.fresh != [bob] {}
}

#[sqlx::test(migrations = "./migrations")]
async fn only_someone_in_the_room_on_that_device_watches(pool: PgPool) {
    let call = Call::start(pool).await;
    call.share(&call.alice).await;
    let (c, watch) = (&call.c, format!("{TERMINAL}/{}/watch", call.alice.id));
    let nobody = c.login("carol").await;
    let elsewhere = c.login("bob").await;
    c.sit(&call.kim.token, call.other).await;
    for (token, why) in [
        (&nobody, "carol isn't in the workspace"),
        (&elsewhere, "bob's other device isn't in the call"),
        (&call.kim.token, "kim is in another room"),
        (&call.alice.token, "her own"),
    ] {
        let r = c.ask(token, Method::PUT, &watch, &json!({})).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{why}");
    }
    let none = call.watch(&call.bob, &call.mira).await;
    assert_eq!(none.status(), StatusCode::NOT_FOUND, "mira shares nothing");
    let other_device = c.ask(&elsewhere, Method::PUT, TERMINAL, &json!({})).await;
    assert_eq!(other_device.status(), StatusCode::NOT_FOUND);
}

/// Alice shares and bob watches; both have another device, signed in and connected, that
/// isn't in the call. Neither changes anything about it.
#[sqlx::test(migrations = "./migrations")]
async fn only_the_devices_in_the_call_change_who_shares_and_watches(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let id = call.share(&call.alice).await.id;
    call.watch(&call.bob, &call.alice).await;
    while call.alice.listed().await.watchers.is_empty() {}
    let alices = Person::new(&call.c, call.alice.id, call.c.login("alice").await).await;
    let bobs = Person::new(&call.c, call.bob.id, call.c.login("bob").await).await;

    call.stop(&alices).await;
    let r = call.ask(&alices, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = call.take_off(&alices, call.bob.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Also when the call went to the other device since that was looked up.
    let other = call.session(&alices).await;
    let hub = &call.c.srv.state().hub;
    assert!(!hub.remove_watcher(call.alice.id, other, call.bob.id));
    call.unwatch(&bobs, &call.alice).await;

    assert_eq!(call.shown(&call.alice), Some(id));
    assert_eq!(call.may_send_data(&call.alice), Some(true));
    call.watch(&call.kim, &call.alice).await;
    let mut both = vec![call.bob.id, call.kim.id];
    both.sort();
    let listed = call.alice.listed().await;
    assert_eq!((listed.id, listed.watchers), (id, both), "bob never left");
}

/// Taking someone off is remembered for the share, so only for people who could watch it,
/// and it's limited like other small changes. So is watching.
#[sqlx::test(migrations = "./migrations")]
async fn only_people_of_the_room_are_taken_off_and_not_without_end(pool: PgPool) {
    let call = Call::with(pool, NEVER, |config| {
        config.changes = (10, Duration::from_secs(60));
    })
    .await;
    call.share(&call.bob).await;
    let (id, token) = call.c.joined("max", call.c.s.ws_a, "member").await;
    let max = Person::new(&call.c, id, token).await;
    let off = async |who: UserId| call.take_off(&call.bob, who).await;
    for (who, why) in [(UserId::new(), "nobody"), (max.id, "not in the room")] {
        assert_eq!(off(who).await.status(), StatusCode::NOT_FOUND, "{why}");
    }
    call.let_in(&max).await;
    call.sit(&max).await;
    let watching = call.watch(&max, &call.bob).await;
    assert_eq!(watching.status(), StatusCode::NO_CONTENT);
    assert_eq!(off(max.id).await.status(), StatusCode::NO_CONTENT);
    let limited = |r: &Response| {
        let wait = r.headers().get("retry-after");
        let wait = wait.map_or(0, |w| w.to_str().unwrap().parse().unwrap());
        // More than waiting for a fresh screen takes.
        r.status() == StatusCode::TOO_MANY_REQUESTS && wait > 2
    };
    let mut refused = 0;
    for _ in 0..10 {
        refused += u32::from(limited(&off(max.id).await));
    }
    assert_eq!(refused, 3, "ten in all");
    let mut refused = 0;
    for _ in 0..11 {
        refused += u32::from(limited(&call.watch(&call.kim, &call.bob).await));
    }
    assert_eq!(refused, 1, "ten of kim's");
}

/// What he may do was looked up, and he's timed out before his share begins.
#[sqlx::test(migrations = "./migrations")]
async fn a_share_begins_only_with_the_right_as_it_is_then(pool: PgPool) {
    let call = Call::start(pool).await;
    let session = call.session(&call.bob).await;
    let hub = &call.c.srv.state().hub;
    let now = time::OffsetDateTime::now_utc();
    let begin = || hub.begin_terminal(call.bob.id, session, call.room, hub.terminal_turn(), now);

    let share = begin().unwrap();
    hub.end_terminal(call.bob.id, share.id);
    let rights = MediaRights {
        share_terminal: false,
        ..MediaRights::ALL
    };
    hub.hold_to(call.bob.id, call.room, hub.rights_turn(), rights);
    assert_eq!(begin(), Err(TerminalRefused::NotSeated));
}

/// A share the media server hasn't confirmed takes up a place already.
#[sqlx::test(migrations = "./migrations")]
async fn four_terminals_count_from_the_moment_theyre_asked_for(pool: PgPool) {
    let call = Call::start(pool).await;
    let (id, token) = call.c.joined("max", call.c.s.ws_a, "member").await;
    let max = Person::new(&call.c, id, token).await;
    call.let_in(&max).await;
    call.sit(&max).await;
    for person in [&call.alice, &call.mira, &call.bob] {
        call.share(person).await;
    }
    call.media.answer.hold_next();
    let fourth = call.ask(&call.kim, Method::PUT, TERMINAL);
    let fifth = async {
        call.media.answer.reached().await;
        let fifth = call.ask(&max, Method::PUT, TERMINAL).await.status();
        call.media.answer.let_go();
        fifth
    };
    let (fourth, fifth) = tokio::join!(fourth, fifth);
    assert_eq!(
        (fourth.status(), fifth),
        (StatusCode::OK, StatusCode::CONFLICT)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn four_terminals_at_most_in_a_call(pool: PgPool) {
    let call = Call::start(pool).await;
    for person in [&call.alice, &call.mira, &call.bob, &call.kim] {
        call.share(person).await;
    }
    let (id, token) = call.c.joined("max", call.c.s.ws_a, "member").await;
    let max = Person::new(&call.c, id, token).await;
    call.let_in(&max).await;
    call.sit(&max).await;
    let r = call.ask(&max, Method::PUT, TERMINAL).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(MAX_TERMINALS, 4);
    assert_eq!(call.may_send_data(&max), Some(false));
    call.share(&call.kim).await;
    call.stop(&call.kim).await;
    call.share(&max).await;
}

/// An app from before `terminal.v1` in the same room: it sees the call as ever, is sent
/// nothing it doesn't know, and can't be listed as watching.
#[sqlx::test(migrations = "./migrations")]
async fn an_old_app_sees_no_terminal(pool: PgPool) {
    let call = Call::start(pool).await;
    let c = &call.c;
    let token = c.login("bob").await;
    let mut old = c.gateway_with(&token, VOICE_APP).await;
    let pass = c.sit(&token, call.room).await.media.unwrap();
    assert!(call.media.enter(&pass));
    call.share(&call.alice).await;
    let state = state_where(&mut old, call.alice.id, "her seat", |s| {
        s.terminal.is_some()
    })
    .await;
    // The rest of it is as if she only sat there.
    assert!(state.sharing.is_none() && !state.camera && !state.self_mute);

    let watch = format!("{TERMINAL}/{}/watch", call.alice.id);
    let watchers = format!("{TERMINAL}/watchers/{}", call.alice.id);
    for (method, path) in [
        (Method::PUT, TERMINAL),
        (Method::DELETE, TERMINAL),
        (Method::PUT, &watch),
        (Method::DELETE, &watch),
        (Method::DELETE, &watchers),
        (Method::PUT, WATCHING),
        (Method::DELETE, WATCHING),
        (Method::DELETE, WATCHERS),
    ] {
        let r = c.http.request(method.clone(), c.url(path));
        let r = r.bearer_auth(&token).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(r).await, "unknown_endpoint", "{method} {path}");
    }
    // Naming it over HTTP only isn't enough: it couldn't be told whom to send to, nor
    // that it's over.
    for path in [TERMINAL, &watch] {
        let r = c.ask(&token, Method::PUT, path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    assert_eq!(call.may_send_data(&call.bob), Some(false));
    call.stop(&call.alice).await;
    nothing_about_terminals(&mut old, "it doesn't know them").await;
}

/// The media server hands out tokens that say what held when it did. Whoever comes back
/// with one from while they shared may send again, until the next check of the rooms.
#[sqlx::test(migrations = "./migrations")]
async fn the_check_of_the_rooms_takes_back_a_right_to_send(pool: PgPool) {
    let call = Call::checked_every(pool, OFTEN).await;
    let id = call.share(&call.alice).await.id;
    tokio::time::sleep(OFTEN * 4).await;
    assert_eq!(call.may_send_data(&call.alice), Some(true), "hers stays");
    assert_eq!(call.shown(&call.alice), Some(id));

    call.media.let_send_data(call.bob.id, call.room);
    assert!(eventually(|| call.may_send_data(&call.bob) == Some(false)).await);

    // And it gives back what a new connection of hers lost.
    let pass = call.c.media_pass(&call.alice.token).await;
    assert!(call.media.enter(&pass.json().await.unwrap()));
    assert_eq!(call.may_send_data(&call.alice), Some(false));
    assert!(eventually(|| call.may_send_data(&call.alice) == Some(true)).await);
}

/// Back with such a token at one check and the next: taken out, which voids the tokens.
#[sqlx::test(migrations = "./migrations")]
async fn a_right_to_send_that_is_back_at_the_next_check_takes_its_person_out(pool: PgPool) {
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    for left in [Some(false), None] {
        call.media.let_send_data(call.bob.id, call.room);
        call.check(&mut suspects).await;
        assert_eq!(call.may_send_data(&call.bob), left);
    }
}

/// He stops just before a check, and the media server hasn't heard of it yet. However
/// often that happens to him, he did nothing wrong.
#[sqlx::test(migrations = "./migrations")]
async fn stopping_just_before_a_check_of_the_rooms_takes_nobody_out(pool: PgPool) {
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    for _ in 0..3 {
        call.share(&call.bob).await;
        call.media.change.hold_next();
        call.stop(&call.bob).await;
        call.media.change.reached().await;
        assert_eq!(call.shown(&call.bob), None, "he stopped");
        assert_eq!(call.may_send_data(&call.bob), Some(true), "not heard yet");
        call.check(&mut suspects).await;
        assert_eq!(call.may_send_data(&call.bob), Some(false), "he's in it");
        let told = call.told(&call.bob);
        call.media.change.let_go();
        assert!(call.told_about(&call.bob, told + 1).await, "it arrives");
        call.check(&mut suspects).await;
        assert_eq!(call.may_send_data(&call.bob), Some(false), "he's in it");
    }
}

/// He stops sharing while the media server is being asked who may send what: its answer is
/// from before, twice, and that's nothing he did.
#[sqlx::test(migrations = "./migrations")]
async fn stopping_during_a_check_of_the_rooms_takes_nobody_out(pool: PgPool) {
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    for _ in 0..3 {
        call.share(&call.bob).await;
        call.media.list.hold_next();
        let check = call.check(&mut suspects);
        let stop = async {
            call.media.list.reached().await;
            call.stop(&call.bob).await;
            assert!(call.sends_nothing(&call.bob).await);
            call.media.list.let_go();
        };
        tokio::join!(check, stop);
        assert_eq!(call.may_send_data(&call.bob), Some(false), "he's in it");
    }
}

/// A device whose connection was replaced before the old one was given up on: the new one
/// knows who watches, and losing the old one ends nothing.
#[sqlx::test(migrations = "./migrations")]
async fn a_second_connection_of_the_device_hears_who_watches(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let id = call.share(&call.alice).await.id;
    call.watch(&call.bob, &call.alice).await;
    let ws = call.c.gateway_with(&call.alice.token, APP).await;
    let mut old = std::mem::replace(&mut call.alice.ws, ws);
    let listed = call.alice.listed().await;
    assert_eq!((listed.id, listed.watchers), (id, vec![call.bob.id]));
    old.close(None).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(call.shown(&call.alice), Some(id));
}
