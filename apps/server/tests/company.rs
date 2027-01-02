//! Who watches a shared screen in a call (`voice.company.v1`), and who shares only sound and
//! who listens (`voice.listen.v1`, T136): everyone in the call sees it, nobody outside it
//! does, and a name is gone the moment it's no longer true.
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
use std::time::Duration;

use futures_util::StreamExt;
use media::FakeMedia;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::company::VoiceCompanyDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::share::{ShareSlot, StartShareRequest};
use yapp_server::app::Config;
use yapp_server::hub::CompanyRefused;

const OLD_APP: &[&str] = &["resume.v1", "voice.v1", "voice.host.v1"];
const APP: &[&str] = &[
    "resume.v1",
    "voice.v1",
    "voice.host.v1",
    "voice.company.v1",
    "voice.listen.v1",
];
/// Rooms aren't checked against the seats meanwhile.
const NEVER: Duration = Duration::from_secs(3600);
/// Long enough for a frame that was coming to have come.
const QUIET: Duration = Duration::from_millis(300);

const SOUND: &str = "/v1/voice/only-sound";
const LISTENING: &str = "/v1/voice/listening";
const WATCHING: &str = "/v1/voice/watching";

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

    /// The next word on who is with whom in `room` that says `what`.
    async fn hears(
        &mut self,
        room: ChannelId,
        what: &str,
        is: impl Fn(&VoiceCompanyDto) -> bool,
    ) -> VoiceCompanyDto {
        next_matching(&mut self.ws, what, |f| match f {
            ServerFrame::VoiceCompany(company) if company.channel_id == room && is(&company) => {
                Some(company)
            }
            _ => None,
        })
        .await
    }

    /// The next word on it that says something else than `before`, whatever that is.
    async fn hears_next(&mut self, before: &VoiceCompanyDto) -> VoiceCompanyDto {
        let room = before.channel_id;
        self.hears(room, "a change", |now| now != before).await
    }
}

/// Who watches `whose` screen, as `company` says.
fn watchers(company: &VoiceCompanyDto, whose: UserId) -> Vec<UserId> {
    let mut shares = company.shares.iter();
    let of = shares.find(|s| s.user_id == whose);
    of.map(|s| s.watchers.clone()).unwrap_or_default()
}

/// Who listens to `whose` sound, as `company` says; `None` if they share none.
fn listeners(company: &VoiceCompanyDto, whose: UserId) -> Option<Vec<UserId>> {
    let mut sounds = company.sounds.iter();
    let of = sounds.find(|s| s.user_id == whose);
    of.map(|s| s.listeners.clone())
}

fn sorted(mut users: Vec<UserId>) -> Vec<UserId> {
    users.sort();
    users
}

/// Alice (the owner), bob and kim in the lounge of workspace A. Mira, a moderator, can read
/// it and isn't in the call.
struct Call {
    c: Ctx,
    room: ChannelId,
    other: ChannelId,
    _media: Arc<FakeMedia>,
    alice: Person,
    bob: Person,
    kim: Person,
    mira: Person,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        let media = FakeMedia::new();
        let config = Config {
            voice_recheck: NEVER,
            replay_reset_threshold: 2,
            voice_changes_per_user: (1000, Duration::from_secs(10)),
            ..media.config(NEVER)
        };
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let owner = c.login("alice").await;
        let room = c.room(&owner, ws, "lounge", "public").await;
        let other = c.room(&owner, ws, "studio", "public").await;
        let alice = Person::new(&c, c.s.alice, owner).await;
        let bob = Person::new(&c, c.s.bob, c.login("bob").await).await;
        let (id, token) = c.joined("kim", ws, "member").await;
        let kim = Person::new(&c, id, token).await;
        let (id, token) = c.joined("mira", ws, "moderator").await;
        let mira = Person::new(&c, id, token).await;
        for person in [&alice, &bob, &kim] {
            c.sit(&person.token, room).await;
        }
        Call {
            c,
            room,
            other,
            _media: media,
            alice,
            bob,
            kim,
            mira,
        }
    }

    async fn ask(&self, who: &Person, method: Method, path: &str, body: Value) -> Response {
        self.c.ask(&who.token, method, path, &body).await
    }

    async fn does(&self, who: &Person, method: Method, path: &str, body: Value) {
        let r = self.ask(who, method, path, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn watch(&self, who: &Person, whose: &Person) -> Response {
        let body = json!({ "channel_id": self.room, "user_id": whose.id });
        self.ask(who, Method::PUT, WATCHING, body).await
    }

    async fn watches(&self, who: &Person, whose: &Person) {
        assert_eq!(
            self.watch(who, whose).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    async fn unwatches(&self, who: &Person, whose: &Person) {
        let body = json!({ "channel_id": self.room, "user_id": whose.id });
        self.does(who, Method::DELETE, WATCHING, body).await;
    }

    async fn shares_screen(&self, who: &Person) {
        assert_eq!(
            self.c.share(&who.token).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    async fn shares_sound(&self, who: &Person, from: &str) {
        let body = json!({ "channel_id": self.room, "from": from });
        self.does(who, Method::PUT, SOUND, body).await;
    }

    async fn listen(&self, who: &Person, whose: &Person) -> Response {
        let body = json!({ "channel_id": self.room, "user_id": whose.id });
        self.ask(who, Method::PUT, LISTENING, body).await
    }

    async fn listens(&self, who: &Person, whose: &Person) {
        assert_eq!(
            self.listen(who, whose).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    /// What says no more than which call it's about.
    fn here(&self) -> Value {
        json!({ "channel_id": self.room })
    }

    async fn leaves(&self, who: &Person) {
        self.does(who, Method::DELETE, "/v1/voice", json!({})).await;
    }

    async fn blocks(&self, who: &Person, whom: &Person) {
        let path = format!("/v1/account/blocks/{}", whom.id);
        self.does(who, Method::PUT, &path, json!({})).await;
    }

    /// What a device coming into the call is told now.
    fn now(&self) -> VoiceCompanyDto {
        self.c.srv.state().hub.voice_company(self.room)
    }

    /// `who` asks for `path` to begin, and then for it to stop while the first still reads
    /// what they may do. Both are answered.
    async fn stops_while_it_begins(&self, who: &Person, path: &str) {
        let mut held = self.c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE member_timeouts IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let begins = self.ask(who, Method::PUT, path, self.here());
        let stops = async {
            while !self.reads_timeouts().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.does(who, Method::DELETE, path, self.here()).await;
            held.rollback().await.unwrap();
        };
        let both = async { tokio::join!(begins, stops) };
        let (began, ()) = tokio::time::timeout(Duration::from_secs(10), both)
            .await
            .expect("both answered");
        assert_eq!(began.status(), StatusCode::CONFLICT, "{path}");
    }

    async fn reads_timeouts(&self) -> bool {
        sqlx::query_scalar(
            "SELECT count(*) > 0 FROM pg_stat_activity WHERE datname = current_database() \
             AND wait_event_type = 'Lock' AND query LIKE '%member_timeouts%'",
        )
        .fetch_one(&self.c.pool)
        .await
        .unwrap()
    }
}

impl Ctx {
    /// The connection `ws` ends, and the server knows.
    async fn loses_connection(&self, ws: &mut Ws) {
        let hub = &self.srv.state().hub;
        let connected = hub.connection_count();
        ws.close(None).await.unwrap();
        let gone = async {
            while hub.connection_count() == connected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), gone)
            .await
            .expect("the connection ended");
    }
}

/// No word on who is with whom comes for a moment.
async fn hears_nothing(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(text) = frame {
            assert!(!text.contains("voice.company"), "{why}: got {text}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_in_the_call_sees_who_watches_and_nobody_outside_it(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let mut elsewhere = call.c.gateway_with(&call.c.login("bob").await, APP).await;
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.watches(&call.kim, &call.alice).await;
    let both = sorted(vec![bob, kim]);
    for person in [&mut call.alice, &mut call.bob, &mut call.kim] {
        let seen = person
            .hears(room, "both watch", |c| watchers(c, alice) == both)
            .await;
        assert!(seen.silent.is_empty() && seen.sounds.is_empty());
    }
    call.unwatches(&call.bob, &call.alice).await;
    assert_eq!(watchers(&call.now(), alice), [kim], "at once");
    let without_bob = |c: &VoiceCompanyDto| watchers(c, alice) == [kim];
    call.alice.hears(room, "bob stopped", without_bob).await;

    hears_nothing(&mut call.mira.ws, "she isn't in the call").await;
    hears_nothing(&mut elsewhere, "bob's other device isn't in it").await;
}

/// One picture goes to everybody, so only the most that one of them can use is said. Bob's app
/// names it, and kim's is from before that.
#[sqlx::test(migrations = "./migrations")]
async fn the_sharer_hears_the_most_that_one_of_them_can_use(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares_screen(&call.alice).await;
    let large = async |who: &Person, up_to: u32| {
        let body = json!({ "channel_id": call.room, "user_id": call.alice.id, "up_to": up_to });
        call.does(who, Method::PUT, WATCHING, body).await;
    };
    let up_to = || call.now().shares[0].up_to;
    call.watches(&call.kim, &call.alice).await;
    assert_eq!(up_to(), None, "1080, as before");
    large(&call.bob, 2160).await;
    assert_eq!(up_to(), Some(2160));
    large(&call.kim, 1440).await;
    large(&call.bob, 1080).await;
    assert_eq!(up_to(), Some(1440), "bob's window got small");
    call.unwatches(&call.kim, &call.alice).await;
    assert_eq!(up_to(), None);
    assert_eq!(watchers(&call.now(), call.alice.id), [call.bob.id], "still");
}

/// With one who watches, how much can be used is theirs: whether they made the window small, or
/// hid it. Only whoever shares needs it, and the others don't even hear that it changed.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_but_the_sharer_hears_how_much_of_it_can_be_used(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (room, alice, bob) = (call.room, call.alice.id, call.bob.id);
    let large = async |call: &Call, up_to: u32| {
        let body = json!({ "channel_id": room, "user_id": alice, "up_to": up_to });
        call.does(&call.bob, Method::PUT, WATCHING, body).await;
    };
    call.shares_screen(&call.alice).await;
    large(&call, 2160).await;
    let watched = |c: &VoiceCompanyDto| watchers(c, alice) == [bob];
    let told = call.alice.hears(room, "bob watches", watched).await;
    assert_eq!(told.shares[0].up_to, Some(2160));
    for other in [&mut call.bob, &mut call.kim] {
        let told = other.hears(room, "bob watches", watched).await;
        assert_eq!(told.shares[0].up_to, None);
    }
    for (up_to, is) in [(1440, Some(1440)), (1080, None), (2160, Some(2160))] {
        large(&call, up_to).await;
        let so = |c: &VoiceCompanyDto| watched(c) && c.shares[0].up_to == is;
        call.alice.hears(room, "as large as bob has it", so).await;
    }
    hears_nothing(&mut call.kim.ws, "that bob's window changed").await;
    hears_nothing(&mut call.bob.ws, "nor does bob's own app").await;
    // Nor as they come back, or when something else changes.
    for (who, is) in [
        (&call.kim, None),
        (&call.bob, None),
        (&call.alice, Some(2160)),
    ] {
        let (id, token) = (who.id, who.token.clone());
        let mut back = Person::new(&call.c, id, token).await;
        let told = back.hears(room, "how it is", watched).await;
        assert_eq!(told.shares[0].up_to, is);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn watching_takes_a_seat_and_a_share_there(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let refused = async |r: Response| (r.status(), error_code(r).await);
    let not_found = (StatusCode::NOT_FOUND, "not_found".to_owned());
    assert_eq!(
        refused(call.watch(&call.bob, &call.alice).await).await,
        not_found
    );
    call.shares_screen(&call.alice).await;
    assert_eq!(
        refused(call.watch(&call.mira, &call.alice).await).await,
        not_found
    );
    assert_eq!(
        refused(call.watch(&call.alice, &call.alice).await).await,
        not_found
    );
    call.c.sit(&call.mira.token, call.other).await;
    assert_eq!(
        refused(call.watch(&call.mira, &call.alice).await).await,
        not_found,
        "another room"
    );
    // An app from before this.
    for (method, path) in [
        (Method::PUT, WATCHING),
        (Method::DELETE, WATCHING),
        (Method::PUT, SOUND),
        (Method::DELETE, SOUND),
        (Method::PUT, LISTENING),
        (Method::DELETE, LISTENING),
    ] {
        let old = call.c.http.request(method, call.c.url(path));
        let old = old.bearer_auth(&call.bob.token).json(&json!({
            "user_id": call.alice.id
        }));
        assert_eq!(
            error_code(old.send().await.unwrap()).await,
            "unknown_endpoint"
        );
    }
    let nothing = VoiceCompanyDto::none(call.room);
    assert_eq!(call.now(), nothing);
    let as_she_came_in = |c: &VoiceCompanyDto| *c == nothing;
    call.alice.hears(call.room, "nothing", as_she_came_in).await;
    hears_nothing(&mut call.alice.ws, "nobody watches").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_goes_with_the_share_and_with_its_person(pool: PgPool) {
    let call = Call::start(pool).await;
    let alice = call.alice.id;
    let watching = |call: &Call| watchers(&call.now(), alice).len();
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    // Another window, the same share.
    call.shares_screen(&call.alice).await;
    assert_eq!(watching(&call), 1);

    let stop = "/v1/voice/share";
    call.does(&call.alice, Method::DELETE, stop, json!({}))
        .await;
    assert_eq!(watching(&call), 0);
    call.shares_screen(&call.alice).await;
    assert_eq!(watching(&call), 0, "nobody opened her next one");

    call.watches(&call.bob, &call.alice).await;
    call.leaves(&call.bob).await;
    assert_eq!(watching(&call), 0, "he left");
    call.c.sit(&call.bob.token, call.room).await;
    assert_eq!(watching(&call), 0, "back, he hasn't opened it");

    call.watches(&call.bob, &call.alice).await;
    call.c.sit(&call.bob.token, call.other).await;
    assert_eq!(watching(&call), 0, "he's in another room");
    call.watches(&call.kim, &call.alice).await;
    call.leaves(&call.alice).await;
    assert_eq!(call.now(), VoiceCompanyDto::none(call.room));
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_comes_in_or_back_is_told_how_it_is(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, room) = (call.alice.id, call.bob.id, call.room);
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.c.sit(&call.mira.token, room).await;
    let bobs = |c: &VoiceCompanyDto| watchers(c, alice) == [bob];
    call.mira.hears(room, "bob watches", bobs).await;

    // Bob's connection drops: his app may still receive the picture, so his name stays.
    call.bob.ws.close(None).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert!(bobs(&call.now()));
    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    call.bob.hears(room, "that he watches", bobs).await;

    // Told also that there's nothing: what it held may be old.
    call.unwatches(&call.bob, &call.alice).await;
    call.kim.ws = call.c.gateway_with(&call.kim.token, APP).await;
    let nothing = VoiceCompanyDto::none(room);
    call.kim.hears(room, "nobody", |c| *c == nothing).await;
}

/// Without its connection an app can't know that a share ended, and goes on receiving what
/// that person shares: so whoever watched them stays named, for the next one too, until they
/// are back or their seat ends.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_watched_as_their_connection_broke_is_named_for_the_next_share(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let stop = "/v1/voice/share";
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.watches(&call.kim, &call.alice).await;
    call.c.loses_connection(&mut call.bob.ws).await;

    call.does(&call.alice, Method::DELETE, stop, json!({}))
        .await;
    assert_eq!(call.now(), VoiceCompanyDto::none(room), "nothing is shared");
    call.shares_screen(&call.alice).await;
    assert_eq!(watchers(&call.now(), alice), [bob], "kim's app knew");

    // Her own connection breaks, and her app says again that she shares.
    call.c.loses_connection(&mut call.alice.ws).await;
    call.alice.ws = call.c.gateway_with(&call.alice.token, APP).await;
    assert!(call.now().shares.is_empty(), "not said yet");
    call.shares_screen(&call.alice).await;
    let bobs = |c: &VoiceCompanyDto| watchers(c, alice) == [bob];
    call.alice.hears(room, "that bob watches", bobs).await;

    // She goes out and comes in again.
    call.leaves(&call.alice).await;
    call.c.sit(&call.alice.token, call.other).await;
    call.shares_screen(&call.alice).await;
    let there = |c: &VoiceCompanyDto| c.channel_id == call.other && c.shares.is_empty();
    let hub = call.c.srv.state().hub.clone();
    assert!(there(&hub.voice_company(call.other)), "he isn't there");
    call.c.sit(&call.alice.token, room).await;
    call.shares_screen(&call.alice).await;
    assert!(bobs(&call.now()));

    // Back, his app knows that this is another, which he hasn't opened.
    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    let nobody = |c: &VoiceCompanyDto| c.shares.is_empty();
    call.bob.hears(room, "that he doesn't watch", nobody).await;
    assert!(nobody(&call.now()));

    // Nor is anyone named who has no seat any more.
    call.watches(&call.kim, &call.alice).await;
    assert_eq!(watchers(&call.now(), alice), [kim]);
    call.c.loses_connection(&mut call.kim.ws).await;
    call.leaves(&call.kim).await;
    assert!(nobody(&call.now()));
    call.kim.ws = call.c.gateway_with(&call.kim.token, APP).await;
    call.c.sit(&call.kim.token, room).await;
    assert!(nobody(&call.now()), "in again, she hasn't opened it");
}

/// Connected again, an app hears who shares only once it has caught up. Until then it goes on
/// receiving, and a connection that ends before that changes nothing.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_is_back_and_hasnt_heard_who_shares_stays_named(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, room) = (call.alice.id, call.bob.id, call.room);
    let general = call.c.s.a_general;
    let bobs = |c: &VoiceCompanyDto| watchers(c, alice) == [bob];
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.c.loses_connection(&mut call.bob.ws).await;
    let stop = "/v1/voice/share";
    call.does(&call.alice, Method::DELETE, stop, json!({}))
        .await;
    call.shares_screen(&call.alice).await;
    assert!(bobs(&call.now()));

    // He missed more edits than one connection brings: it ends, for him to come again.
    let path = format!("/v1/channels/{general}/messages");
    for n in 0..4 {
        let body = json!({ "client_message_id": yapp_domain::ClientMessageId::new(), "body": format!("{n}") });
        let sent = call.ask(&call.alice, Method::POST, &path, body).await;
        assert_eq!(sent.status(), StatusCode::CREATED);
        let id = sent.json::<Value>().await.unwrap()["id"].clone();
        let path = format!("/v1/channels/{general}/messages/{}", id.as_str().unwrap());
        let body = json!({ "body": format!("{n}, edited") });
        let edited = call.ask(&call.alice, Method::PATCH, &path, body).await;
        assert!(edited.status().is_success(), "{}", edited.status());
    }
    let holds = [(general, yapp_domain::Seq::try_from(4).unwrap())].into();
    let mut short = call
        .c
        .gateway_resuming(&call.bob.token, APP, holds, [(general, 0)].into())
        .await;
    let ends = async {
        while let Some(Ok(frame)) = short.next().await {
            if let Message::Text(text) = frame {
                let frame = ServerFrame::decode(&text).unwrap();
                assert!(!matches!(frame, Some(ServerFrame::VoiceSnapshot { .. })));
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ends)
        .await
        .expect("it ends");
    tokio::time::sleep(QUIET).await;
    assert!(bobs(&call.now()), "he still receives it");

    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    let nobody = |c: &VoiceCompanyDto| c.shares.is_empty();
    call.bob.hears(room, "that he doesn't watch", nobody).await;
    assert!(nobody(&call.now()));
}

/// An app that can't say what it watches is named in the room it's in.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_cant_say_is_named_in_the_next_room_and_not_in_the_last(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (mira, room, other) = (call.mira.id, call.room, call.other);
    call.c.sit(&call.kim.token, other).await;
    call.mira.ws = call.c.gateway_with(&call.mira.token, OLD_APP).await;
    call.c.sit(&call.mira.token, room).await;
    let named = |c: &VoiceCompanyDto| c.silent == [mira];
    let nobody = |c: &VoiceCompanyDto| c.silent.is_empty();
    call.alice.hears(room, "hers can't say", named).await;

    call.c.sit(&call.mira.token, other).await;
    call.alice.hears(room, "she's gone", nobody).await;
    call.kim.hears(other, "hers can't say", named).await;
    // Also while her connection is lost.
    call.c.loses_connection(&mut call.mira.ws).await;
    assert!(named(&call.c.srv.state().hub.voice_company(other)));
    assert!(nobody(&call.now()));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_say_what_it_watches_is_named(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (mira, room) = (call.mira.id, call.room);
    let before = call.now();
    call.mira.ws = call.c.gateway_with(&call.mira.token, OLD_APP).await;
    call.c.sit(&call.mira.token, room).await;
    let seen = call.alice.hears_next(&before).await;
    assert_eq!(seen.silent, [mira]);
    hears_nothing(&mut call.mira.ws, "her app doesn't know it").await;

    // Updated, it says so.
    call.mira.ws = call.c.gateway_with(&call.mira.token, APP).await;
    let nobody = |c: &VoiceCompanyDto| c.silent.is_empty();
    call.alice.hears(room, "nobody is silent", nobody).await;
}

/// Without its connection such an app may receive a picture all the same, for as long as its
/// person's seat is held: so it stays named, also to whoever comes in meanwhile.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_cant_say_stays_named_while_its_connection_is_lost(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (mira, room) = (call.mira.id, call.room);
    call.mira.ws = call.c.gateway_with(&call.mira.token, OLD_APP).await;
    call.c.sit(&call.mira.token, room).await;
    let named = |c: &VoiceCompanyDto| c.silent == [mira];
    call.alice.hears(room, "hers can't say", named).await;

    call.c.loses_connection(&mut call.mira.ws).await;
    assert!(call.c.seat(room, mira).is_some(), "her seat is held");
    assert_eq!(call.now().silent, [mira]);
    hears_nothing(&mut call.alice.ws, "nothing changed").await;
    call.kim.ws = call.c.gateway_with(&call.kim.token, APP).await;
    call.kim.hears(room, "that hers can't say", named).await;

    // Out of the call, she's off the list; back in with a newer app, she stays off it.
    call.leaves(&call.mira).await;
    assert!(call.now().silent.is_empty());
    call.mira.ws = call.c.gateway_with(&call.mira.token, APP).await;
    call.c.sit(&call.mira.token, room).await;
    assert!(call.now().silent.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_is_shared_and_listened_to_one_at_a_time(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let status = async |r: Response| r.status();
    assert_eq!(
        status(call.listen(&call.kim, &call.alice).await).await,
        StatusCode::NOT_FOUND,
        "she shares none"
    );
    call.shares_sound(&call.alice, "  Music ").await;
    let shared = |c: &VoiceCompanyDto| listeners(c, alice) == Some(vec![]);
    let seen = call.kim.hears(room, "her sound", shared).await;
    assert_eq!(seen.sounds[0].from.as_deref(), Some("Music"));
    let seat = call.c.seat(room, alice).unwrap();
    assert!(seat.sharing.is_none(), "no screen, and nothing for outside");

    call.listens(&call.kim, &call.alice).await;
    let hers = |c: &VoiceCompanyDto| listeners(c, alice) == Some(vec![kim]);
    call.alice.hears(room, "kim listens", hers).await;
    call.shares_sound(&call.bob, "Player").await;
    call.listens(&call.kim, &call.bob).await;
    assert_eq!(listeners(&call.now(), alice), Some(vec![]), "one at a time");
    assert_eq!(listeners(&call.now(), bob), Some(vec![kim]));

    // Another program: the same sharing.
    let since = seen.sounds[0].since;
    call.shares_sound(&call.alice, "Browser").await;
    let now = call.now();
    let hers = now.sounds.iter().find(|s| s.user_id == alice).unwrap();
    assert_eq!((hers.from.as_deref(), hers.since), (Some("Browser"), since));

    call.does(&call.kim, Method::DELETE, LISTENING, call.here())
        .await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![]));
    call.listens(&call.kim, &call.bob).await;
    call.does(&call.bob, Method::DELETE, SOUND, call.here())
        .await;
    assert_eq!(listeners(&call.now(), bob), None);
    call.shares_sound(&call.bob, "Player").await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![]), "a new one");
    hears_nothing(&mut call.mira.ws, "she isn't in the call").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_programs_name_is_a_name_or_nothing(pool: PgPool) {
    let call = Call::start(pool).await;
    let long = "x".repeat(61);
    for bad in ["", "  ", &long, "Mu\nsic", "Mu\u{202e}sic", "Mu\u{200b}sic"] {
        let body = json!({ "channel_id": call.room, "from": bad });
        let r = call.ask(&call.alice, Method::PUT, SOUND, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert!(call.now().sounds.is_empty());
    call.shares_sound(&call.alice, &"é".repeat(60)).await;
    let unnamed = call.here();
    call.does(&call.bob, Method::PUT, SOUND, unnamed).await;
    let now = call.now();
    let bobs = now.sounds.iter().find(|s| s.user_id == call.bob.id);
    assert_eq!(bobs.unwrap().from, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_ends_with_its_seat_and_not_with_a_mute(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let alice = call.alice.id;
    let bob = call.bob.id;
    let shares = |call: &Call, who| listeners(&call.now(), who).is_some();
    call.shares_sound(&call.bob, "Music").await;
    call.listens(&call.kim, &call.bob).await;

    // A break in the connection isn't the end of it.
    call.bob.ws.close(None).await.unwrap();
    tokio::time::sleep(QUIET).await;
    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![call.kim.id]));

    // Muted for everyone, it's silent at the media server and goes on. A new one is refused.
    let ws = call.c.s.ws_a;
    let path = format!("/v1/workspaces/{ws}/voice-mutes/{bob}");
    call.does(&call.alice, Method::PUT, &path, json!({ "minutes": 60 }))
        .await;
    assert!(shares(&call, bob), "it goes on");
    call.does(&call.bob, Method::DELETE, SOUND, call.here())
        .await;
    let r = call.ask(&call.bob, Method::PUT, SOUND, call.here()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!shares(&call, bob));

    call.shares_sound(&call.alice, "Music").await;
    call.listens(&call.kim, &call.alice).await;
    call.c.sit(&call.alice.token, call.other).await;
    assert_eq!(call.now(), VoiceCompanyDto::none(call.room), "she moved");
    call.c.sit(&call.alice.token, call.room).await;
    assert!(!shares(&call, alice), "it doesn't come back by itself");

    // Timed out, kim may share nothing.
    call.shares_sound(&call.kim, "Music").await;
    let out = call.c.time_out(&call.alice.token, ws, call.kim.id, 5).await;
    assert_eq!(out, StatusCode::NO_CONTENT);
    assert!(!shares(&call, call.kim.id));
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_listens_across_a_block(pool: PgPool) {
    let call = Call::start(pool).await;
    let alice = call.alice.id;
    call.shares_sound(&call.alice, "Music").await;
    call.listens(&call.bob, &call.alice).await;
    call.listens(&call.kim, &call.alice).await;
    call.blocks(&call.alice, &call.bob).await;
    assert_eq!(listeners(&call.now(), alice), Some(vec![call.kim.id]));
    for (who, whose) in [(&call.bob, &call.alice), (&call.alice, &call.bob)] {
        if whose.id == call.bob.id {
            call.shares_sound(whose, "Player").await;
        }
        let r = call.listen(who, whose).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "either way");
    }
}

/// Somebody can be moved while what they pressed is on its way: it was meant for the call they
/// saw, and those in the next one learn nothing of it.
#[sqlx::test(migrations = "./migrations")]
async fn what_was_meant_for_one_call_does_nothing_in_the_next(pool: PgPool) {
    let call = Call::start(pool).await;
    let (alice, kim) = (call.alice.id, call.kim.id);
    call.c.sit(&call.alice.token, call.other).await;
    call.c.sit(&call.kim.token, call.other).await;
    call.shares_screen(&call.alice).await;
    let body = |room: ChannelId| json!({ "channel_id": room, "user_id": alice });
    let music = |room: ChannelId| json!({ "channel_id": room, "from": "Music" });
    call.does(&call.alice, Method::PUT, SOUND, music(call.other))
        .await;
    let there = || call.c.srv.state().hub.voice_company(call.other);
    let asks = [(WATCHING, body(call.room)), (LISTENING, body(call.room))];
    for (path, late) in asks.iter().cloned().chain([(SOUND, music(call.room))]) {
        let r = call.ask(&call.kim, Method::PUT, path, late).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let now = there();
    assert!(now.shares.is_empty());
    assert_eq!(
        (now.sounds.len(), listeners(&now, alice)),
        (1, Some(vec![]))
    );

    // To stop is as late.
    for path in [WATCHING, LISTENING] {
        call.does(&call.kim, Method::PUT, path, body(call.other))
            .await;
    }
    call.does(&call.kim, Method::PUT, SOUND, music(call.other))
        .await;
    let before = there();
    assert_eq!(watchers(&before, alice), [kim]);
    assert_eq!(
        (before.sounds.len(), listeners(&before, alice)),
        (2, Some(vec![kim]))
    );
    for path in [WATCHING, LISTENING, SOUND] {
        call.does(&call.kim, Method::DELETE, path, body(call.room))
            .await;
        assert_eq!(there(), before, "{path}");
    }
}

/// Two requests can pass each other on the way: whatever was asked for last stands.
#[sqlx::test(migrations = "./migrations")]
async fn what_is_stopped_while_it_begins_stays_stopped(pool: PgPool) {
    let call = Call::start(pool).await;
    call.stops_while_it_begins(&call.bob, SOUND).await;
    assert_eq!(listeners(&call.now(), call.bob.id), None);
    call.shares_sound(&call.bob, "Music").await;
    assert!(listeners(&call.now(), call.bob.id).is_some(), "asked anew");

    call.stops_while_it_begins(&call.alice, "/v1/voice/share")
        .await;
    let hub = &call.c.srv.state().hub;
    let seats = hub.voice_states(&[call.room]);
    let hers = seats.iter().find(|s| s.user_id == call.alice.id).unwrap();
    assert!(hers.sharing.is_none());
    call.shares_screen(&call.alice).await;
}

async fn access_version(pool: &PgPool, room: ChannelId) -> i32 {
    sqlx::query_scalar("SELECT access_version FROM channels WHERE id = $1")
        .bind(room.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Unlike a mute, which has an end, only some roles speaking there leaves nobody listed for
/// a sound that nobody can hear.
#[sqlx::test(migrations = "./migrations")]
async fn a_sound_ends_when_its_person_may_not_speak_there(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares_sound(&call.bob, "Music").await;
    call.listens(&call.kim, &call.bob).await;
    let path = format!("/v1/channels/{}/access", call.room);
    let nobody_speaks = json!({
        "from": access_version(&call.c.pool, call.room).await,
        "everyone": true,
        "limits": [{ "what": "speak", "roles": [] }],
    });
    let r = call.ask(&call.alice, Method::PUT, &path, nobody_speaks);
    assert_eq!(r.await.status(), StatusCode::OK);
    for _ in 0..100 {
        if listeners(&call.now(), call.bob.id).is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("bob is still listed");
}

/// After a restart of the server a sound comes back with the time it began, so that alone
/// doesn't tell it from one that ended.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_listens_to_a_sound_that_ended_and_came_back(pool: PgPool) {
    let call = Call::start(pool).await;
    let session = session_of(&call, &call.bob).await;
    let began = time::OffsetDateTime::now_utc();
    let begins = || {
        let hub = &call.c.srv.state().hub;
        hub.start_sound(
            call.bob.id,
            session,
            call.room,
            hub.request_turn(),
            None,
            began,
        )
        .is_ok()
    };
    assert!(begins());
    call.listens(&call.kim, &call.bob).await;
    call.does(&call.bob, Method::DELETE, SOUND, call.here())
        .await;
    assert!(begins());
    assert_eq!(listeners(&call.now(), call.bob.id), Some(vec![]));
}

/// Everyone reads it, so it's held to the words a workspace doesn't want. The sound goes on
/// without it.
#[sqlx::test(migrations = "./migrations")]
async fn the_word_filter_reads_a_programs_name(pool: PgPool) {
    let call = Call::start(pool).await;
    let path = format!("/v1/workspaces/{}/word-filter", call.c.s.ws_a);
    let entry = json!({ "pattern": "blorp", "action": "block" });
    let r = call.ask(&call.alice, Method::POST, &path, entry).await;
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    call.shares_sound(&call.bob, "Blorp player").await;
    let now = call.now();
    assert_eq!((now.sounds.len(), &now.sounds[0].from), (1, &None));
}

/// The device `who` is signed in on.
async fn session_of(call: &Call, who: &Person) -> SessionId {
    let session = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
        .bind(who.id.as_uuid())
        .fetch_one(&call.c.pool)
        .await
        .unwrap();
    SessionId::from_uuid(session)
}

/// Whoever watches or listens can count on it that Stop takes their name away for good, and
/// so can whoever pressed Watch again after it.
#[sqlx::test(migrations = "./migrations")]
async fn a_late_watch_or_listen_changes_nothing(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares_screen(&call.alice).await;
    call.shares_sound(&call.bob, "Music").await;
    let hub = &call.c.srv.state().hub;
    let (kim, session) = (call.kim.id, session_of(&call, &call.kim).await);
    let (alice, bob) = (call.alice.id, call.bob.id);

    let first_of_hers = (alice, ShareSlot::First);
    let (first, later) = (hub.request_turn(), hub.request_turn());
    hub.unwatch_share(kim, session, call.room, later, first_of_hers);
    let late = hub.watch_share(kim, session, call.room, first, first_of_hers, None);
    assert_eq!(late, Err(CompanyRefused::Overtaken));
    hub.stop_listening(kim, session, call.room, later);
    let late = hub.listen(kim, session, call.room, first, bob);
    assert_eq!(late, Err(CompanyRefused::Overtaken));
    assert!(call.now().shares.is_empty());
    assert_eq!(listeners(&call.now(), bob), Some(vec![]));

    let (first, later) = (hub.request_turn(), hub.request_turn());
    hub.watch_share(kim, session, call.room, later, first_of_hers, None)
        .unwrap();
    hub.unwatch_share(kim, session, call.room, first, first_of_hers);
    hub.listen(kim, session, call.room, later, bob).unwrap();
    hub.stop_listening(kim, session, call.room, first);
    assert_eq!(call.now().shares[0].watchers, [kim]);
    assert_eq!(listeners(&call.now(), bob), Some(vec![kim]));
}

/// Coming back after a break ends a share, for what was asked before it too.
#[sqlx::test(migrations = "./migrations")]
async fn a_share_asked_for_before_a_break_doesnt_begin_after_it(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let state = call.c.srv.state().clone();
    let hub = &state.hub;
    let (alice, session, room) = (
        call.alice.id,
        session_of(&call, &call.alice).await,
        call.room,
    );
    let before = hub.request_turn();
    let connected = hub.connection_count();
    call.alice.ws.close(None).await.unwrap();
    for _ in 0..200 {
        if hub.connection_count() < connected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    call.alice.ws = call.c.gateway_with(&call.alice.token, APP).await;
    let starts = |turn| {
        let now = time::OffsetDateTime::now_utc();
        hub.start_sharing(
            alice,
            session,
            room,
            turn,
            (ShareSlot::First, StartShareRequest::default()),
            now,
        )
    };
    assert_eq!(starts(before), Err(CompanyRefused::Overtaken));
    let seats = hub.voice_states(&[room]);
    let hers = seats.iter().find(|s| s.user_id == alice).unwrap();
    assert!(hers.sharing.is_none());
    assert_eq!(starts(hub.request_turn()), Ok(()), "asked again");
}
