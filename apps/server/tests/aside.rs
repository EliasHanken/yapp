//! Side talk (`voice.aside.v1`, docs/plans/2026-12-22-side-talk.md, slice 1): whom someone
//! in a call talks aside to is in their voice state, for as long as each of those can be
//! talked to and the speaker may speak. Nobody learns why one of them can't. The media
//! server is a fake (`support/media.rs`); `crates/media-livekit/tests/time_out.rs` asks a
//! real one.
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
use media::{FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, comes_true, error_code};
use tokio_tungstenite::tungstenite::Message;
use voice::state_where;
use yapp_domain::{ChannelId, SessionId, UserId};
use yapp_protocol::aside::{AsideDto, AsideSettingsDto, MAX_ASIDE};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ErrorBody, ErrorCode, ListSessionsResponse, RateLimitKind};
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::hub::{AsideRefused, TalkRefused};
use yapp_server::media::{Suspects, reconcile};

const APP: &[&str] = &[
    "resume.v1",
    "voice.v1",
    "moderation.v1",
    "voice.host.v1",
    "voice.aside.v1",
];
/// An app from before side talk.
const OLDER_APP: &[&str] = &["resume.v1", "voice.v1", "moderation.v1", "voice.host.v1"];
/// Rooms aren't checked against the seats during a test that doesn't do it itself.
const NEVER: Duration = Duration::from_secs(3600);
/// Long enough for a frame that was coming to have come.
const QUIET: Duration = Duration::from_millis(300);

const ASIDE: &str = "/v1/voice/aside";
const TALKING: &str = "/v1/voice/aside/talking";
const SETTINGS: &str = "/v1/account/aside-settings";

struct Person {
    id: UserId,
    token: String,
    ws: Option<Ws>,
}

impl Person {
    async fn with(c: &Ctx, id: UserId, token: String, app: &[&str]) -> Person {
        let ws = Some(c.gateway_with(&token, app).await);
        Person { id, token, ws }
    }

    fn ws(&mut self) -> &mut Ws {
        self.ws.as_mut().unwrap()
    }
}

/// Alice (the owner), bob, kim and mira, all members of workspace A, in one of its rooms.
struct Call {
    c: Ctx,
    media: Arc<FakeMedia>,
    room: ChannelId,
    other: ChannelId,
    alice: Person,
    bob: Person,
    kim: Person,
    mira: Person,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        Call::with(pool, |_| {}).await
    }

    /// With a server set up as `change` says.
    async fn with(pool: PgPool, change: impl FnOnce(&mut Config)) -> Call {
        let media = FakeMedia::new();
        let mut config = Config {
            voice_recheck: NEVER,
            asides_per_user: (1000, Duration::from_secs(10)),
            login_attempts: (1000, Duration::from_secs(60)),
            ..media.config(NEVER)
        };
        change(&mut config);
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let alice = Person::with(&c, c.s.alice, c.login("alice").await, APP).await;
        let bob = Person::with(&c, c.s.bob, c.login("bob").await, APP).await;
        let (id, token) = c.joined("kim", ws, "member").await;
        let kim = Person::with(&c, id, token, APP).await;
        let (id, token) = c.joined("mira", ws, "member").await;
        let mira = Person::with(&c, id, token, APP).await;
        let room = c.room(&alice.token, ws, "lounge", "public").await;
        let other = c.room(&alice.token, ws, "studio", "public").await;
        let mut call = Call {
            c,
            media,
            room,
            other,
            alice,
            bob,
            kim,
            mira,
        };
        // Connected again, so that they hear of the rooms made since.
        for person in [
            &mut call.alice,
            &mut call.bob,
            &mut call.kim,
            &mut call.mira,
        ] {
            person.ws = Some(call.c.gateway_with(&person.token, APP).await);
        }
        for person in [&call.alice, &call.bob, &call.kim, &call.mira] {
            call.sit(person).await;
        }
        call
    }

    async fn sit(&self, person: &Person) {
        let pass = self.c.sit(&person.token, self.room).await.media.unwrap();
        assert!(self.media.enter(&pass));
    }

    async fn ask(&self, who: &Person, method: Method, path: &str, body: Value) -> Response {
        self.c.ask(&who.token, method, path, &body).await
    }

    async fn choose(&self, who: &Person, to: &[UserId]) -> Response {
        self.ask(who, Method::PUT, ASIDE, json!({ "to": to })).await
    }

    /// `who` talks aside to `to` from now on.
    async fn chosen(&self, who: &Person, to: &[&Person]) {
        let ids: Vec<UserId> = to.iter().map(|p| p.id).collect();
        let r = self.choose(who, &ids).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert_eq!(self.to(who), sorted(ids));
    }

    async fn talk(&self, who: &Person, on: bool) -> Response {
        let body = json!({ "on": on });
        self.ask(who, Method::PUT, TALKING, body).await
    }

    async fn talks(&self, who: &Person) {
        assert_eq!(self.talk(who, true).await.status(), StatusCode::NO_CONTENT);
        assert!(self.aside(who).unwrap().talking);
    }

    async fn reachable(&self, who: &Person, reachable: bool) {
        let body = json!({ "reachable": reachable });
        let r = self.ask(who, Method::PUT, SETTINGS, body).await;
        assert_eq!(r.status(), StatusCode::OK);
        let now: AsideSettingsDto = r.json().await.unwrap();
        assert_eq!(now.reachable, reachable);
    }

    async fn block(&self, who: &Person, whom: &Person) {
        let path = format!("/v1/account/blocks/{}", whom.id);
        let r = self.ask(who, Method::PUT, &path, json!({})).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// What `who`'s seat says.
    fn aside(&self, who: &Person) -> Option<AsideDto> {
        self.c.seat(self.room, who.id)?.aside
    }

    fn to(&self, who: &Person) -> Vec<UserId> {
        let aside = self.aside(who);
        aside.iter().flat_map(|a| a.to.people()).collect()
    }

    /// The rooms are checked against the seats once.
    async fn check(&self, suspects: &mut Suspects) {
        let hub = &self.c.srv.state().hub;
        reconcile(self.media.as_ref(), hub, suspects).await.unwrap();
    }

    /// The session `who`'s app is signed in with.
    async fn session(&self, who: &Person) -> SessionId {
        let r = self.ask(who, Method::GET, "/v1/sessions", json!({})).await;
        let sessions = r.json::<ListSessionsResponse>().await.unwrap().sessions;
        sessions.iter().find(|s| s.current).unwrap().id
    }

    /// Nobody else gets to read `table` until this is let go.
    async fn locked(&self, table: &str) -> sqlx::PgTransaction<'static> {
        let mut held = self.c.pool.begin().await.unwrap();
        let sql = format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE");
        let sql = sqlx::raw_sql(sqlx::AssertSqlSafe(sql));
        sql.execute(&mut *held).await.unwrap();
        held
    }

    /// Until a query with `what` in it waits for such a lock.
    async fn waits(&self, what: &str) {
        let waiting = async || {
            sqlx::query_scalar::<_, bool>(
                "SELECT count(*) > 0 FROM pg_stat_activity WHERE datname = current_database() \
                 AND wait_event_type = 'Lock' AND query LIKE '%' || $1 || '%'",
            )
            .bind(what)
            .fetch_one(&self.c.pool)
            .await
            .unwrap()
        };
        assert!(comes_true(waiting).await, "nothing waits: {what}");
    }

    fn is_in(&self, who: &Person) -> bool {
        self.media.may_send(who.id, self.room).is_some()
    }
}

fn sorted(mut ids: Vec<UserId>) -> Vec<UserId> {
    ids.sort();
    ids
}

async fn refusal(r: Response) -> (StatusCode, ErrorCode, String) {
    let status = r.status();
    let error = r.json::<ErrorBody>().await.unwrap().error;
    (status, error.code, error.message)
}

/// Whom the refusal says to leave out, as sent.
async fn whom_to_leave_out(r: Response) -> Option<Value> {
    let mut body: Value = r.json().await.unwrap();
    let error = body["error"].as_object_mut().unwrap();
    assert_eq!(error["code"], "aside_unreachable");
    error.remove("user_id")
}

/// The answer to choosing `name`, who is in the call and can't be reached.
fn unreachable(name: &str) -> (StatusCode, ErrorCode, String) {
    let text = format!("{name} can't be reached aside");
    (StatusCode::CONFLICT, ErrorCode::AsideUnreachable, text)
}

/// `who`'s only connection breaks, and the server has noticed.
async fn disconnects(c: &Ctx, who: &mut Person) {
    let hub = &c.srv.state().hub;
    let before = hub.connection_count();
    who.ws = None;
    assert!(eventually(|| hub.connection_count() < before).await);
    // Their seat starts waiting for them right after.
    tokio::time::sleep(QUIET).await;
}

/// No voice state of `user` comes for a moment.
async fn nothing_new_about(ws: &mut Ws, user: UserId, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(text) = frame
            && let Ok(Some(ServerFrame::VoiceJoined(state))) = ServerFrame::decode(&text)
        {
            assert_ne!(state.user_id, user, "{why}: got {text}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_sees_who_talks_aside_and_to_whom(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim) = (call.alice.id, call.bob.id, call.kim.id);
    call.chosen(&call.alice, &[&call.bob, &call.kim]).await;
    let seen = state_where(call.mira.ws(), alice, "whom she chose", |s| {
        s.aside.is_some()
    })
    .await;
    let aside = seen.aside.unwrap();
    assert_eq!(
        aside.to.people().collect::<Vec<_>>(),
        sorted(vec![bob, kim])
    );
    assert!(!aside.talking);

    call.talks(&call.alice).await;
    let talking = |on: bool| {
        move |s: &yapp_protocol::http::VoiceStateDto| s.aside.is_some_and(|a| a.talking == on)
    };
    state_where(call.mira.ws(), alice, "she talks", talking(true)).await;
    call.talks(&call.alice).await;
    nothing_new_about(call.mira.ws(), alice, "she does already").await;
    let stopped = call.talk(&call.alice, false).await;
    assert_eq!(stopped.status(), StatusCode::NO_CONTENT);
    state_where(call.mira.ws(), alice, "she stopped", talking(false)).await;

    // Others in place of those: she goes on talking, if she does.
    call.talks(&call.alice).await;
    call.chosen(&call.alice, &[&call.mira]).await;
    assert!(call.aside(&call.alice).unwrap().talking);

    let over = call.ask(&call.alice, Method::DELETE, ASIDE, json!({}));
    assert_eq!(over.await.status(), StatusCode::NO_CONTENT);
    state_where(call.mira.ws(), alice, "it's over", |s| s.aside.is_none()).await;
    let again = call.ask(&call.alice, Method::DELETE, ASIDE, json!({}));
    assert_eq!(again.await.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_side_talk_is_answered_as_on_an_unknown_route(pool: PgPool) {
    let call = Call::start(pool).await;
    for (method, path, body) in [
        (Method::PUT, ASIDE, json!({ "to": [call.bob.id] })),
        (Method::DELETE, ASIDE, json!({})),
        (Method::PUT, TALKING, json!({ "on": true })),
        (Method::GET, SETTINGS, json!({})),
        (Method::PUT, SETTINGS, json!({ "reachable": false })),
    ] {
        let r = (call.c.http)
            .request(method.clone(), call.c.url(path))
            .bearer_auth(&call.alice.token)
            .header("yapp-features", OLDER_APP.join(","))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(error_code(r).await, "unknown_endpoint", "{method} {path}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_one_to_four_others_can_be_chosen(pool: PgPool) {
    let call = Call::start(pool).await;
    let strangers: Vec<UserId> = (0..=MAX_ASIDE).map(|_| UserId::new()).collect();
    for to in [vec![], vec![call.alice.id], strangers] {
        let (status, code, why) = refusal(call.choose(&call.alice, &to).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{to:?}: {why}");
        assert_eq!(code, ErrorCode::InvalidRequest);
    }
    // Named twice is once.
    let (bob, kim) = (call.bob.id, call.kim.id);
    let twice = call.choose(&call.alice, &[bob, kim, bob, kim, bob]).await;
    assert_eq!(twice.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.to(&call.alice), sorted(vec![bob, kim]));
}

/// Whatever the reason, the answer is the same, so a block doesn't show; and whom she had
/// chosen before stands.
#[sqlx::test(migrations = "./migrations")]
async fn why_someone_cant_be_reached_isnt_said(pool: PgPool) {
    let mut call = Call::start(pool).await;
    call.chosen(&call.alice, &[&call.mira]).await;
    let refused = async |call: &Call, why: &str| {
        let both = [call.mira.id, call.bob.id];
        let answer = refusal(call.choose(&call.alice, &both).await).await;
        assert_eq!(answer, unreachable("Bob"), "{why}");
        assert_eq!(call.to(&call.alice), [call.mira.id], "{why}");
    };

    call.reachable(&call.bob, false).await;
    refused(&call, "he turned it off").await;
    call.reachable(&call.bob, true).await;

    disconnects(&call.c, &mut call.bob).await;
    refused(&call, "his device has no connection").await;
    call.bob.ws = Some(call.c.gateway_with(&call.bob.token, OLDER_APP).await);
    refused(&call, "his app is from before").await;
    call.bob.ws = Some(call.c.gateway_with(&call.bob.token, APP).await);
    call.chosen(&call.alice, &[&call.bob]).await;
    call.chosen(&call.alice, &[&call.mira]).await;

    call.block(&call.bob, &call.alice).await;
    refused(&call, "he blocked her").await;
}

/// Names only of people the asker sees in the call anyway.
#[sqlx::test(migrations = "./migrations")]
async fn someone_who_isnt_in_the_call_is_refused_without_a_name(pool: PgPool) {
    let call = Call::start(pool).await;
    let moved = call.c.sit(&call.bob.token, call.other).await;
    assert_eq!(moved.states.len(), 1);
    for away in [call.bob.id, call.c.s.carol, UserId::new()] {
        let answer = refusal(call.choose(&call.alice, &[away]).await).await;
        assert_eq!(answer, unreachable("They"));
        let whom = whom_to_leave_out(call.choose(&call.alice, &[away]).await).await;
        assert_eq!(whom, None);
    }
}

/// So that the app can go on with the others: two in the call may have the same name.
#[sqlx::test(migrations = "./migrations")]
async fn the_refusal_says_whom_in_the_call_to_leave_out(pool: PgPool) {
    let call = Call::start(pool).await;
    call.reachable(&call.kim, false).await;
    let asked = call.choose(&call.alice, &[call.bob.id, call.kim.id]).await;
    assert_eq!(whom_to_leave_out(asked).await, Some(json!(call.kim.id)));
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_device_in_the_call_talks_aside(pool: PgPool) {
    let call = Call::start(pool).await;
    let elsewhere = Person::with(&call.c, call.alice.id, call.c.login("alice").await, APP).await;
    call.chosen(&call.alice, &[&call.bob]).await;
    let other = call.choose(&elsewhere, &[call.kim.id]).await;
    assert_eq!(other.status(), StatusCode::NOT_FOUND);
    let talks = call.talk(&elsewhere, true).await;
    assert_eq!(talks.status(), StatusCode::NOT_FOUND);
    call.ask(&elsewhere, Method::DELETE, ASIDE, json!({})).await;
    assert_eq!(call.to(&call.alice), [call.bob.id], "it stands");
    // Nor someone who chose nobody.
    let nobody = call.talk(&call.kim, true).await;
    assert_eq!(nobody.status(), StatusCode::NOT_FOUND);
    let quiet = call.talk(&call.kim, false).await;
    assert_eq!(quiet.status(), StatusCode::NO_CONTENT);
}

/// Each way in which one of those chosen can't be talked to any more takes them off, the
/// others stay; with the last one gone it's over.
#[sqlx::test(migrations = "./migrations")]
async fn someone_who_can_no_longer_be_reached_is_taken_off_at_once(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let alice = call.alice.id;

    call.chosen(&call.alice, &[&call.bob, &call.kim]).await;
    call.talks(&call.alice).await;
    call.reachable(&call.bob, false).await;
    assert_eq!(call.to(&call.alice), [call.kim.id], "he turned it off");
    assert!(call.aside(&call.alice).unwrap().talking, "to the other");
    let kim = call.kim.id;
    state_where(call.mira.ws(), alice, "the others are told", |s| {
        s.aside.is_some_and(|a| a.to.people().eq([kim]))
    })
    .await;
    call.block(&call.kim, &call.alice).await;
    assert_eq!(call.aside(&call.alice), None, "nobody is left");
    call.reachable(&call.bob, true).await;
    assert_eq!(call.aside(&call.alice), None, "she chooses anew");

    // Her own block does it too.
    call.chosen(&call.alice, &[&call.bob, &call.mira]).await;
    call.block(&call.alice, &call.mira).await;
    assert_eq!(call.to(&call.alice), [call.bob.id]);

    // Into another room, and out of the call.
    call.c.sit(&call.bob.token, call.other).await;
    assert_eq!(call.aside(&call.alice), None, "he left");
    call.chosen(&call.kim, &[&call.mira]).await;
    let left = call.ask(&call.mira, Method::DELETE, "/v1/voice", json!({}));
    assert_eq!(left.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.kim), None, "she left");
}

/// Whichever way someone loses their seat. The first has no connection left whose end
/// could take him off.
#[sqlx::test(migrations = "./migrations")]
async fn a_listener_signed_out_banned_or_removed_is_taken_off_at_once(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let ws = call.c.s.ws_a;
    call.chosen(&call.alice, &[&call.bob, &call.kim, &call.mira])
        .await;
    call.talks(&call.alice).await;

    disconnects(&call.c, &mut call.bob).await;
    assert_eq!(call.to(&call.alice).len(), 3, "he may come back");
    let out = call.ask(&call.bob, Method::DELETE, "/v1/sessions/current", json!({}));
    assert_eq!(out.await.status(), StatusCode::NO_CONTENT);
    let left = sorted(vec![call.kim.id, call.mira.id]);
    assert_eq!(call.to(&call.alice), left, "signed out");

    let ban = format!("/v1/workspaces/{ws}/bans/{}", call.kim.id);
    let banned = call.ask(&call.alice, Method::PUT, &ban, json!({})).await;
    assert!(banned.status().is_success(), "{}", banned.status());
    assert_eq!(call.to(&call.alice), [call.mira.id], "banned");

    let member = format!("/v1/workspaces/{ws}/members/{}", call.mira.id);
    let removed = call.ask(&call.alice, Method::DELETE, &member, json!({}));
    assert_eq!(removed.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.alice), None, "removed");
}

/// A listener whose connection breaks for a moment isn't taken off; one who comes back
/// with an app that doesn't know side talk is.
#[sqlx::test(migrations = "./migrations")]
async fn a_listeners_connection_may_come_and_go(pool: PgPool) {
    let mut call = Call::start(pool).await;
    call.chosen(&call.alice, &[&call.bob]).await;
    disconnects(&call.c, &mut call.bob).await;
    assert_eq!(call.to(&call.alice), [call.bob.id]);
    call.bob.ws = Some(call.c.gateway_with(&call.bob.token, APP).await);
    assert_eq!(call.to(&call.alice), [call.bob.id]);
    disconnects(&call.c, &mut call.bob).await;
    call.bob.ws = Some(call.c.gateway_with(&call.bob.token, OLDER_APP).await);
    assert_eq!(call.aside(&call.alice), None);
}

/// Like a share: her app says it again.
#[sqlx::test(migrations = "./migrations")]
async fn it_ends_when_the_speakers_device_comes_back_or_joins_anew(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let alice = call.alice.id;
    call.chosen(&call.alice, &[&call.bob]).await;
    call.talks(&call.alice).await;
    disconnects(&call.c, &mut call.alice).await;
    call.alice.ws = Some(call.c.gateway_with(&call.alice.token, APP).await);
    assert_eq!(call.aside(&call.alice), None);
    state_where(call.mira.ws(), alice, "it's over", |s| s.aside.is_none()).await;

    call.chosen(&call.alice, &[&call.bob]).await;
    call.sit(&call.alice).await;
    assert_eq!(call.aside(&call.alice), None, "she joined anew");

    call.chosen(&call.alice, &[&call.bob]).await;
    let path = format!("/v1/channels/{}/voice/move", call.room);
    let body = json!({ "to": call.other, "user_ids": [alice] });
    let moved = call.ask(&call.alice, Method::POST, &path, body).await;
    assert_eq!(moved.status(), StatusCode::OK);
    let there = call.c.seat(call.other, alice).unwrap();
    assert_eq!(there.aside, None, "moved to another room");
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_speak_doesnt_talk_aside(pool: PgPool) {
    let call = Call::start(pool).await;
    let ws = call.c.s.ws_a;
    call.chosen(&call.bob, &[&call.kim]).await;
    call.talks(&call.bob).await;
    let out = call
        .c
        .time_out(&call.alice.token, ws, call.bob.id, 60)
        .await;
    assert_eq!(out, StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.bob), None, "timed out, it's over");
    let refused = refusal(call.choose(&call.bob, &[call.kim.id]).await).await;
    assert_eq!(
        (refused.0, refused.1),
        (StatusCode::FORBIDDEN, ErrorCode::TimedOut)
    );
    let lifted = call
        .c
        .lift_timeout(&call.alice.token, ws, call.bob.id)
        .await;
    assert_eq!(lifted, StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.bob), None, "nothing opens by itself");

    // Muted for everyone.
    call.chosen(&call.bob, &[&call.kim]).await;
    let path = format!("/v1/workspaces/{ws}/voice-mutes/{}", call.bob.id);
    let muted = call.ask(&call.alice, Method::PUT, &path, json!({ "minutes": 60 }));
    assert_eq!(muted.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.bob), None);
    let refused = refusal(call.choose(&call.bob, &[call.kim.id]).await).await;
    assert_eq!(refused.1, ErrorCode::VoiceMuted);

    // A lockdown.
    call.chosen(&call.kim, &[&call.mira]).await;
    let locked = call.c.lock_down(&call.alice.token, ws).await;
    assert!(locked.status().is_success());
    assert_eq!(call.aside(&call.kim), None);
}

/// Being listened to by someone timed out is fine: they may hear.
#[sqlx::test(migrations = "./migrations")]
async fn someone_timed_out_can_still_be_talked_to(pool: PgPool) {
    let call = Call::start(pool).await;
    call.chosen(&call.alice, &[&call.bob]).await;
    let ws = call.c.s.ws_a;
    call.c
        .time_out(&call.alice.token, ws, call.bob.id, 60)
        .await;
    assert_eq!(call.to(&call.alice), [call.bob.id]);
    call.chosen(&call.alice, &[&call.bob, &call.kim]).await;
}

/// Muted, she can: only those she chose hear her. Deafened she can't, and whoever is
/// deafened can still be chosen.
#[sqlx::test(migrations = "./migrations")]
async fn muted_you_can_and_deafened_you_cant(pool: PgPool) {
    let call = Call::start(pool).await;
    call.chosen(&call.alice, &[&call.bob]).await;
    call.c
        .sound(&call.alice.token, json!({ "self_mute": true }))
        .await;
    call.talks(&call.alice).await;
    assert!(call.c.seat(call.room, call.alice.id).unwrap().self_mute);

    call.c
        .sound(&call.alice.token, json!({ "self_deaf": true }))
        .await;
    let aside = call.aside(&call.alice).unwrap();
    assert!(
        !aside.talking && aside.to.has(call.bob.id),
        "whom she chose stands"
    );
    let refused = refusal(call.talk(&call.alice, true).await).await;
    assert_eq!(
        (refused.0, refused.1),
        (StatusCode::CONFLICT, ErrorCode::Conflict)
    );
    assert_eq!(
        call.talk(&call.alice, false).await.status(),
        StatusCode::NO_CONTENT
    );
    call.c
        .sound(&call.alice.token, json!({ "self_deaf": false }))
        .await;
    assert!(
        !call.aside(&call.alice).unwrap().talking,
        "she presses again"
    );
    call.talks(&call.alice).await;

    call.chosen(&call.bob, &[&call.alice]).await;
    call.c
        .sound(&call.alice.token, json!({ "self_deaf": true }))
        .await;
    assert_eq!(call.to(&call.bob), [call.alice.id]);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_switch_is_on_from_the_start_and_kept(pool: PgPool) {
    let call = Call::start(pool).await;
    let read = async || {
        let r = call.ask(&call.bob, Method::GET, SETTINGS, json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<AsideSettingsDto>().await.unwrap().reachable
    };
    assert!(read().await);
    call.reachable(&call.bob, false).await;
    assert!(!read().await);
    let odd = json!({ "reachable": "sometimes" });
    let odd = call.ask(&call.bob, Method::PUT, SETTINGS, odd).await;
    assert_eq!(odd.status(), StatusCode::BAD_REQUEST);
    // His own voice goes where he sends it all the same.
    call.chosen(&call.bob, &[&call.alice]).await;
}

/// He turns it off after it was read that he can be reached and before he's on her list,
/// where turning it off would have found him: so it's read once more.
#[sqlx::test(migrations = "./migrations")]
async fn turning_it_off_wins_over_being_chosen_at_that_moment(pool: PgPool) {
    let call = Call::start(pool).await;
    // Her request gets as far as the last thing read before whether he can be reached.
    let mutes = call.locked("voice_mutes").await;
    let to = [call.bob.id];
    let choosing = async { call.choose(&call.alice, &to).await.status() };
    let meanwhile = async {
        call.waits("voice_mutes").await;
        let people = call.locked("users").await;
        mutes.commit().await.unwrap();
        let look = "NOT aside_reachable";
        call.waits(look).await;
        // Whoever asks for the table now gets it as soon as `held` is let go: in line
        // behind that look, and before the next.
        let after = async |held: sqlx::PgTransaction<'static>| {
            let let_go = async {
                call.waits("LOCK TABLE users").await;
                held.commit().await.unwrap();
            };
            tokio::join!(call.locked("users"), let_go).0
        };
        // It's prepared first, and then run.
        let people = after(people).await;
        call.waits(look).await;
        let mut people = after(people).await;
        sqlx::query("UPDATE users SET aside_reachable = false WHERE id = $1")
            .bind(call.bob.id.as_uuid())
            .execute(&mut *people)
            .await
            .unwrap();
        people.commit().await.unwrap();
    };
    let (chosen, ()) = tokio::join!(choosing, meanwhile);
    assert_eq!(
        chosen,
        StatusCode::NO_CONTENT,
        "he could be, when it was read"
    );
    assert_eq!(call.aside(&call.alice), None);
}

/// Being done came in while choosing was still looked into: it stands.
#[sqlx::test(migrations = "./migrations")]
async fn being_done_wins_over_a_choice_made_before(pool: PgPool) {
    let call = Call::start(pool).await;
    let mutes = call.locked("voice_mutes").await;
    let to = [call.bob.id];
    let choosing = call.choose(&call.alice, &to);
    let meanwhile = async {
        call.waits("voice_mutes").await;
        let done = call.ask(&call.alice, Method::DELETE, ASIDE, json!({}));
        assert_eq!(done.await.status(), StatusCode::NO_CONTENT);
        mutes.commit().await.unwrap();
    };
    let (chosen, ()) = tokio::join!(choosing, meanwhile);
    assert_eq!(call.aside(&call.alice), None);
    let (status, code, _) = refusal(chosen).await;
    assert_eq!((status, code), (StatusCode::CONFLICT, ErrorCode::Conflict));
    call.chosen(&call.alice, &[&call.bob]).await;
}

/// Whichever way two requests cross while the older is still looked into, given to the hub
/// here in the order they come through.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_that_cross_the_later_decides(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let session = call.session(&call.alice).await;
    let state = call.c.srv.state().clone();
    let hub = &state.hub;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let choose = |turn: u64, who: UserId| {
        let to = [who].into_iter().collect();
        hub.choose_aside(alice, session, room, turn, to, &[])
    };
    let talk = |turn: u64, on: bool| hub.talk_aside(alice, session, turn, on);
    let talking = |call: &Call| call.aside(&call.alice).unwrap().talking;

    let (first, second) = (hub.request_turn(), hub.request_turn());
    choose(second, kim).unwrap();
    assert_eq!(choose(first, bob), Err(AsideRefused::Overtaken));
    hub.end_aside(alice, session, first);
    assert_eq!(call.to(&call.alice), [kim], "the later choice stands");

    let (on, off) = (hub.request_turn(), hub.request_turn());
    talk(off, false).unwrap();
    assert_eq!(talk(on, true), Err(TalkRefused::Overtaken));
    assert!(!talking(&call), "she let go of the key");
    let (off, on) = (hub.request_turn(), hub.request_turn());
    talk(on, true).unwrap();
    assert_eq!(talk(off, false), Err(TalkRefused::Overtaken));
    assert!(talking(&call), "she pressed it again");

    // To those from before, not to whoever is chosen after.
    let on = hub.request_turn();
    hub.end_aside(alice, session, hub.request_turn());
    choose(hub.request_turn(), bob).unwrap();
    assert_eq!(talk(on, true), Err(TalkRefused::Overtaken));
    assert!(!talking(&call));

    // Joining anew and coming back end it, for what was asked before too.
    let before = hub.request_turn();
    call.sit(&call.alice).await;
    assert_eq!(choose(before, bob), Err(AsideRefused::Overtaken));
    let before = hub.request_turn();
    disconnects(&call.c, &mut call.alice).await;
    call.alice.ws = Some(call.c.gateway_with(&call.alice.token, APP).await);
    assert_eq!(choose(before, bob), Err(AsideRefused::Overtaken));
    assert_eq!(call.aside(&call.alice), None);
    choose(hub.request_turn(), bob).unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn choosing_and_talking_is_limited_and_stopping_never(pool: PgPool) {
    let few = |config: &mut Config| config.asides_per_user = (3, Duration::from_secs(60));
    let call = Call::with(pool, few).await;
    call.chosen(&call.alice, &[&call.bob]).await;
    call.talks(&call.alice).await;
    call.talks(&call.alice).await;
    for asked in [
        call.talk(&call.alice, true).await,
        call.choose(&call.alice, &[call.kim.id]).await,
    ] {
        assert_eq!(asked.status(), StatusCode::TOO_MANY_REQUESTS);
        let error = asked.json::<ErrorBody>().await.unwrap().error;
        assert_eq!(error.limit, Some(RateLimitKind::Asides));
    }
    assert_eq!(
        call.talk(&call.alice, false).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(!call.aside(&call.alice).unwrap().talking);
    let over = call.ask(&call.alice, Method::DELETE, ASIDE, json!({}));
    assert_eq!(over.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.aside(&call.alice), None);
    call.chosen(&call.kim, &[&call.bob]).await;
}

/// A changed app that talks to a few without saying so. An honest one may be caught once,
/// between the end of an aside and taking its track down.
#[sqlx::test(migrations = "./migrations")]
async fn a_second_microphone_nobody_was_told_of_is_taken_out(pool: PgPool) {
    use MediaSource::Microphone;
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    let publishes = |who: &Person, sources: &[MediaSource]| {
        call.media.publishes(who.id, call.room, sources);
    };
    call.chosen(&call.bob, &[&call.kim]).await;
    publishes(&call.bob, &[Microphone, Microphone]);
    publishes(&call.alice, &[Microphone, Microphone]);
    publishes(&call.kim, &[Microphone]);
    call.check(&mut suspects).await;
    assert!(call.is_in(&call.alice), "once may be a moment's gap");
    publishes(&call.alice, &[Microphone]);
    call.check(&mut suspects).await;
    publishes(&call.alice, &[Microphone, Microphone]);
    call.check(&mut suspects).await;
    assert!(
        call.is_in(&call.alice),
        "in order in between, it starts anew"
    );
    call.check(&mut suspects).await;
    assert!(!call.is_in(&call.alice), "twice in a row isn't");
    assert!(call.is_in(&call.bob), "he said so");
    assert!(call.is_in(&call.kim));

    // An aside accounts for one more, not for any number.
    publishes(&call.bob, &[Microphone, Microphone, Microphone]);
    call.check(&mut suspects).await;
    call.check(&mut suspects).await;
    assert!(!call.is_in(&call.bob));

    // Once his aside is over, neither is a second.
    call.chosen(&call.mira, &[&call.kim]).await;
    publishes(&call.mira, &[Microphone, Microphone]);
    call.check(&mut suspects).await;
    call.reachable(&call.kim, false).await;
    call.check(&mut suspects).await;
    assert!(call.is_in(&call.mira), "time to take it down");
    call.check(&mut suspects).await;
    assert!(!call.is_in(&call.mira));
}

/// Two moments' gaps that have nothing to do with each other: an honest app may have them.
#[sqlx::test(migrations = "./migrations")]
async fn gaps_of_different_kinds_dont_add_up(pool: PgPool) {
    use MediaSource::{Camera, Microphone};
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    let kim = call.kim.id;
    call.media.publishes(kim, call.room, &[Microphone, Camera]);
    call.check(&mut suspects).await;
    call.media
        .publishes(kim, call.room, &[Microphone, Microphone]);
    call.check(&mut suspects).await;
    assert!(call.is_in(&call.kim), "a camera, then a microphone");
    call.check(&mut suspects).await;
    assert!(!call.is_in(&call.kim), "the same twice in a row");
}

/// Being muted for everyone may be on its way to the media server at a check, which is
/// remembered for as long as a pass lives. A gap in that time is still only a gap.
#[sqlx::test(migrations = "./migrations")]
async fn a_gap_after_going_past_ones_rights_is_only_a_gap(pool: PgPool) {
    use MediaSource::Microphone;
    let call = Call::start(pool).await;
    let mut suspects = Suspects::default();
    let publishes = |sources: &[MediaSource]| {
        call.media.publishes(call.bob.id, call.room, sources);
    };
    let ws = call.c.s.ws_a;
    let mute = format!("/v1/workspaces/{ws}/voice-mutes/{}", call.bob.id);
    let muted = async |on: bool| {
        let method = if on { Method::PUT } else { Method::DELETE };
        let r = call.ask(&call.alice, method, &mute, json!({ "minutes": 60 }));
        assert_eq!(r.await.status(), StatusCode::NO_CONTENT);
        // Carried out in the background: only what he sends after that is past his rights.
        let told = || {
            let may = call.media.may_send(call.bob.id, call.room);
            may.is_some_and(|may| may.contains(&Microphone) != on)
        };
        assert!(eventually(told).await, "the media server is told");
    };
    muted(true).await;
    publishes(&[Microphone]);
    call.check(&mut suspects).await;
    muted(false).await;
    publishes(&[Microphone, Microphone]);
    call.check(&mut suspects).await;
    assert!(call.is_in(&call.bob));
    publishes(&[Microphone]);
    call.check(&mut suspects).await;
    muted(true).await;
    publishes(&[Microphone]);
    call.check(&mut suspects).await;
    assert!(!call.is_in(&call.bob), "past his rights again");
}
