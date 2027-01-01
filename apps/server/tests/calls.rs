//! Calls in direct messages and groups (M2a slice 8, ADR-0013): joining a conversation's
//! voice room starts its call, which rings everyone else in it on every device until
//! they answer, decline, it times out or the caller leaves. Blocked people are never
//! rung, starting calls is rate-limited, and when the last person leaves the
//! conversation gets a record of the call that nobody can forge, edit or delete.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod ring_again;
#[path = "support/own.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, PW, Ws};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, UserId};
use yapp_protocol::gateway::{RingDto, RingEnd, ServerFrame};
use yapp_protocol::http::{
    CallRecordDto, CreateChannelResponse, HistoryResponse, JoinVoiceResponse, MessageDto,
    OpenDirectResponse, RateLimitKind, SearchResponse,
};
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::calls::{JoinPause, RingRests};
use yapp_server::hub::Arrival;
use yapp_server::testing::{add_member, insert_user};

const CALLS: &[&str] = &["resume.v1", "voice.v1", "calls.v1"];
/// How long to listen to be sure a frame doesn't come.
const QUIET: Duration = Duration::from_millis(300);
/// How long a frame that must come may take. Every wait returns as soon as its frame
/// is there, so only a failing test waits this long, and it is generous on purpose: a
/// frame can depend on the database (a call's record is written in a transaction by a
/// background task before it's sent), and a loaded CI runner once took over 3 s (#109).
const WAIT: Duration = Duration::from_secs(30);

impl Ctx {
    /// The conversation between `token`'s user and `with`.
    async fn conversation(&self, token: &str, with: &[UserId]) -> ChannelId {
        let r = self
            .post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    async fn join(&self, token: &str, ch: ChannelId) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
    }

    async fn leave(&self, token: &str) {
        let r = self
            .http
            .delete(self.url("/v1/voice"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn decline(&self, token: &str, ch: ChannelId) -> StatusCode {
        self.post_json(
            token,
            &format!("/v1/channels/{ch}/call/decline"),
            &json!({}),
        )
        .await
        .status()
    }

    async fn block(&self, token: &str, user: UserId) {
        let r = self
            .http
            .put(self.url(&format!("/v1/account/blocks/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// A device speaking `calls.v1`, and the calls ringing it as it connected.
    async fn device(&self, token: &str) -> (Ws, Vec<RingDto>) {
        let mut ws = self.gateway_with(token, CALLS).await;
        let rings = next_call_frame(&mut ws, WAIT).await;
        match rings {
            Some(ServerFrame::CallRings { rings }) => (ws, rings),
            other => panic!("expected call.rings, got {other:?}"),
        }
    }

    /// A fourth person, dave, in workspace A with alice and bob; carol joins it too.
    async fn group_of_four(&self) -> UserId {
        let dave = insert_user(&self.pool, "dave", &hash_password(PW).unwrap()).await;
        add_member(&self.pool, self.s.ws_a, dave, "member").await;
        add_member(&self.pool, self.s.ws_a, self.s.carol, "member").await;
        dave
    }
}

/// The next frame about calls (`call.*`), skipping everything else.
async fn next_call_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        let frame = match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        };
        if let Some(
            f @ (ServerFrame::CallRings { .. }
            | ServerFrame::CallRinging(_)
            | ServerFrame::CallRingEnded { .. }),
        ) = frame
        {
            return Some(f);
        }
    }
}

async fn expect_ring(ws: &mut Ws, channel: ChannelId, from: UserId) -> RingDto {
    match next_call_frame(ws, WAIT).await {
        Some(ServerFrame::CallRinging(ring)) => {
            assert_eq!((ring.channel_id, ring.from), (channel, from));
            ring
        }
        other => panic!("expected call.ringing, got {other:?}"),
    }
}

async fn expect_ring_end(ws: &mut Ws, channel: ChannelId, reason: RingEnd) {
    let got = next_call_frame(ws, WAIT).await;
    assert_eq!(
        got,
        Some(ServerFrame::CallRingEnded {
            channel_id: channel,
            reason
        })
    );
}

/// The next `call.declined` within `wait`, as (conversation, who), skipping other frames.
async fn next_declined(ws: &mut Ws, wait: Duration) -> Option<(ChannelId, UserId)> {
    loop {
        let frame = match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        };
        if let Some(ServerFrame::CallDeclined {
            channel_id,
            user_id,
        }) = frame
        {
            return Some((channel_id, user_id));
        }
    }
}

async fn expect_no_ring(ws: &mut Ws, why: &str) {
    let got = next_call_frame(ws, QUIET).await;
    assert!(got.is_none(), "{why}: got {got:?}");
}

/// The next message posted, skipping other frames.
async fn next_message(ws: &mut Ws, wait: Duration) -> Option<MessageDto> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Ok(Some(ServerFrame::MessageCreated { message })) = ServerFrame::decode(&t) {
                    return Some(message);
                }
            }
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

async fn expect_record(ws: &mut Ws, channel: ChannelId) -> (MessageDto, CallRecordDto) {
    let message = next_message(ws, WAIT).await.expect("the call's record");
    assert_eq!(message.channel_id, channel);
    let record = message.call.expect("a call record");
    (message, record)
}

fn quick_rings() -> Config {
    Config {
        ring_timeout: Duration::from_millis(400),
        ..Config::default()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn starting_a_call_rings_everyone_else_on_every_device_and_answering_stops_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dave = c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (bob_phone, dave_t) = (c.login("bob").await, c.login("dave").await);
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, none) = c.device(&bob).await;
    assert!(none.is_empty());
    let (mut bob_phone_ws, _) = c.device(&bob_phone).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    let (mut dave_ws, _) = c.device(&dave_t).await;
    let mut bob_old = c.gateway_with(&bob, &["resume.v1", "voice.v1"]).await;

    let r = c.join(&alice, group).await;
    assert_eq!(r.status(), StatusCode::OK);
    let ring = expect_ring(&mut bob_ws, group, c.s.alice).await;
    expect_ring(&mut bob_phone_ws, group, c.s.alice).await;
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    expect_no_ring(&mut alice_ws, "the caller isn't rung").await;
    expect_no_ring(&mut dave_ws, "dave isn't in the conversation").await;
    expect_no_ring(&mut bob_old, "an app without calls.v1 gets no ring frames").await;

    // A device that connects while it rings learns of it.
    let (_late, rings) = c.device(&bob).await;
    assert_eq!(rings, vec![ring]);

    // Answering is joining, from one device: that one hears it was answered here.
    let joined: JoinVoiceResponse = c.join(&bob_phone, group).await.json().await.unwrap();
    let mut who: Vec<UserId> = joined.states.iter().map(|s| s.user_id).collect();
    who.sort();
    let mut want = vec![c.s.alice, c.s.bob];
    want.sort();
    assert_eq!(who, want);
    expect_ring_end(&mut bob_phone_ws, group, RingEnd::AnsweredHere).await;
    expect_ring_end(&mut bob_ws, group, RingEnd::AnsweredElsewhere).await;
    expect_no_ring(&mut carol_ws, "carol is still rung").await;

    // Joining a call that's going on rings nobody again.
    c.leave(&bob_phone).await;
    let r = c.join(&bob, group).await;
    assert_eq!(r.status(), StatusCode::OK);
    expect_no_ring(&mut carol_ws, "only starting a call rings").await;
    let _ = dave;
}

#[sqlx::test(migrations = "./migrations")]
async fn declining_stops_the_ring_on_all_your_devices(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, bob_phone) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("bob").await,
    );
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (mut bob_phone_ws, _) = c.device(&bob_phone).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, dm, c.s.alice).await;
    expect_ring(&mut bob_phone_ws, dm, c.s.alice).await;

    assert_eq!(c.decline(&bob_phone, dm).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, dm, RingEnd::Declined).await;
    expect_ring_end(&mut bob_phone_ws, dm, RingEnd::Declined).await;
    assert_eq!(
        c.decline(&bob, dm).await,
        StatusCode::NO_CONTENT,
        "declining again is fine"
    );
    expect_no_ring(&mut bob_ws, "nothing more to stop").await;
    let (_, rings) = c.device(&bob).await;
    assert!(rings.is_empty(), "a new device isn't rung either");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_answering_times_out_and_the_call_is_recorded_missed(pool: PgPool) {
    let c = Ctx::with_config(pool, quick_rings()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, dm, c.s.alice).await;
    expect_ring_end(&mut bob_ws, dm, RingEnd::TimedOut).await;

    c.leave(&alice).await;
    let (message, record) = expect_record(&mut bob_ws, dm).await;
    assert!(record.missed);
    assert_eq!(message.author.id, c.s.alice, "by whoever called");
    assert_eq!(message.body, "Missed call");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_last_one_out_ends_the_call_and_the_record_says_how_long(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let before = time::OffsetDateTime::now_utc();
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, dm, c.s.alice).await;
    assert_eq!(c.join(&bob, dm).await.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // The caller leaving doesn't end it while someone is still there.
    c.leave(&alice).await;
    assert!(
        next_message(&mut bob_ws, QUIET).await.is_none(),
        "no record yet"
    );
    c.leave(&bob).await;
    let after = time::OffsetDateTime::now_utc();
    let (message, record) = expect_record(&mut bob_ws, dm).await;
    assert!(!record.missed);
    assert_eq!(message.author.id, c.s.alice);
    assert!(record.started_at >= before - time::Duration::seconds(1));
    assert!(record.ended_at <= after + time::Duration::seconds(1));
    assert!(
        record.duration() >= time::Duration::seconds(1),
        "{record:?}"
    );
    assert!(
        record.duration() < time::Duration::seconds(10),
        "{record:?}"
    );
    assert!(message.body.starts_with("Call, "), "{}", message.body);

    // It's in the history for both, and nobody can change it.
    let page: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{dm}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        page.messages,
        vec![MessageDto {
            components: Vec::new(),
            reactions: Some(Vec::new()),
            ..message.clone()
        }]
    );
    let path = format!("/v1/channels/{dm}/messages/{}", message.id);
    let edit = c
        .http
        .patch(c.url(&path))
        .bearer_auth(&alice)
        .json(&json!({"body": "Call, 3 hours"}))
        .send()
        .await
        .unwrap();
    assert_eq!(edit.status(), StatusCode::BAD_REQUEST);
    let delete = c
        .http
        .delete(c.url(&path))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::BAD_REQUEST);

    // Search doesn't find it.
    let found: SearchResponse = c
        .get(&alice, "/v1/search?q=call")
        .await
        .json()
        .await
        .unwrap();
    assert!(found.messages.is_empty(), "{:?}", found.messages);

    // A client can't make one.
    let forged = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "Call, 2 hours",
        "call": {"started_at": "2026-12-15T09:00:00Z", "ended_at": "2026-12-15T11:00:00Z"},
    });
    let r = c
        .post_json(&alice, &format!("/v1/channels/{dm}/messages"), &forged)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_caller_leaving_stops_the_rings_but_not_the_call(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    assert_eq!(c.join(&alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, group, c.s.alice).await;
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    assert_eq!(c.join(&bob, group).await.status(), StatusCode::OK);

    c.leave(&alice).await;
    expect_ring_end(&mut carol_ws, group, RingEnd::CallerLeft).await;
    // Carol can still join the call that's going on.
    assert_eq!(c.join(&carol, group).await.status(), StatusCode::OK);
    c.leave(&bob).await;
    c.leave(&carol).await;
    let (message, record) = expect_record(&mut carol_ws, group).await;
    assert!(!record.missed);
    assert_eq!(message.author.id, c.s.alice);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_caller_alone_who_leaves_ends_the_ring_and_the_call(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, dm, c.s.alice).await;
    c.leave(&alice).await;
    expect_ring_end(&mut bob_ws, dm, RingEnd::CallerLeft).await;
    let (_, record) = expect_record(&mut bob_ws, dm).await;
    assert!(record.missed);
}

#[sqlx::test(migrations = "./migrations")]
async fn blocked_people_are_never_rung(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    let carol_phone = c.login("carol").await;
    let (mut carol_phone_ws, _) = c.device(&carol_phone).await;

    // bob blocked alice: she can't call him one-to-one, nor ring him in a group.
    c.block(&bob, c.s.alice).await;
    let r = c.join(&alice, dm).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.join(&bob, dm).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "nor he her");
    assert_eq!(c.join(&alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    expect_ring(&mut carol_phone_ws, group, c.s.alice).await;
    expect_no_ring(&mut bob_ws, "bob blocked the caller").await;

    // Blocking the caller while rung stops the ring on all your devices.
    c.block(&carol_phone, c.s.alice).await;
    expect_ring_end(&mut carol_ws, group, RingEnd::Ended).await;
    expect_ring_end(&mut carol_phone_ws, group, RingEnd::Ended).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_someone_ends_your_one_to_one_call(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    assert_eq!(c.join(&bob, dm).await.status(), StatusCode::OK);
    c.block(&alice, c.s.bob).await;
    let hub = &c.srv.state().hub;
    assert_eq!(hub.voice_channel_of(c.s.bob), None, "bob is out");
    assert_eq!(hub.voice_channel_of(c.s.alice), None, "and so is alice");
    assert!(!hub.call_going(dm));
    assert!(
        next_message(&mut bob_ws, QUIET).await.is_none(),
        "a blocked conversation takes no record either"
    );
}

/// A join of `ch` by `token` that waits, after its checks, until `pause` lets it go.
fn paused_join(c: &Ctx, token: &str, ch: ChannelId) -> tokio::task::JoinHandle<StatusCode> {
    let (http, url, token) = (
        c.http.clone(),
        c.url(&format!("/v1/channels/{ch}/voice")),
        token.to_owned(),
    );
    tokio::spawn(async move {
        let r = http
            .put(url)
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await;
        r.unwrap().status()
    })
}

fn pausing() -> (Config, Arc<JoinPause>) {
    let pause = Arc::new(JoinPause::default());
    let config = Config {
        call_join_pause: Some(pause.clone()),
        ..Config::default()
    };
    (config, pause)
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_landing_while_a_call_starts_leaves_no_ring(pool: PgPool) {
    let (config, pause) = pausing();
    let c = Ctx::with_config(pool, config).await;
    c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;

    let joining = paused_join(&c, &alice, group);
    pause.reached().await;
    // Checked, not yet in the hub: bob blocks alice now.
    c.block(&bob, c.s.alice).await;
    pause.release();
    assert_eq!(joining.await.unwrap(), StatusCode::OK);
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    assert!(
        c.srv.state().hub.rings_of(c.s.bob).is_empty(),
        "no ring stands for bob"
    );
    // He may have seen it start; it must have stopped.
    if let Some(ServerFrame::CallRinging(_)) = next_call_frame(&mut bob_ws, QUIET).await {
        expect_ring_end(&mut bob_ws, group, RingEnd::Ended).await;
    }
}

/// Her app gave up on the call, and she left or went elsewhere: the call doesn't start after
/// all, nobody is rung, and she stays where she is.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_that_comes_through_after_she_moved_on_doesnt_start(pool: PgPool) {
    let (config, pause) = pausing();
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let path = format!("/v1/workspaces/{}/channels", c.s.ws_a);
    let lounge = json!({ "name": "lounge", "kind": "public", "medium": "voice" });
    let made = c.post_json(&alice, &path, &lounge).await;
    let lounge = made
        .json::<CreateChannelResponse>()
        .await
        .unwrap()
        .channel
        .id;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    for elsewhere in [None, Some(lounge)] {
        let joining = paused_join(&c, &alice, dm);
        pause.reached().await;
        match elsewhere {
            None => c.leave(&alice).await,
            Some(room) => assert_eq!(c.join(&alice, room).await.status(), StatusCode::OK),
        }
        pause.release();
        assert_eq!(joining.await.unwrap(), StatusCode::BAD_REQUEST);
        assert_eq!(c.srv.state().hub.voice_channel_of(c.s.alice), elsewhere);
    }
    assert!(next_call_frame(&mut bob_ws, QUIET).await.is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_landing_while_a_one_to_one_call_starts_refuses_it(pool: PgPool) {
    let (config, pause) = pausing();
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;

    let joining = paused_join(&c, &alice, dm);
    pause.reached().await;
    c.block(&bob, c.s.alice).await;
    pause.release();
    assert_eq!(joining.await.unwrap(), StatusCode::FORBIDDEN);
    let hub = &c.srv.state().hub;
    assert_eq!(hub.voice_channel_of(c.s.alice), None);
    assert!(hub.rings_of(c.s.bob).is_empty());
    assert!(!hub.call_going(dm));
    assert!(
        next_message(&mut bob_ws, QUIET).await.is_none(),
        "and no record"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn starting_calls_is_rate_limited_but_joining_one_is_not(pool: PgPool) {
    let config = Config {
        calls_per_user: (2, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    for _ in 0..2 {
        assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
        c.leave(&alice).await;
    }
    let r = c.join(&alice, dm).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["limit"], "calls", "it says which limit");

    assert_eq!(c.join(&bob, dm).await.status(), StatusCode::OK);
    assert_eq!(
        c.join(&alice, dm).await.status(),
        StatusCode::OK,
        "joining bob's call isn't starting one"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_call_someone_rung_picked_up_doesnt_count_toward_the_limit_on_starting_calls(
    pool: PgPool,
) {
    let config = Config {
        calls_per_user: (2, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    let starts = || c.srv.state().counted(RateLimitKind::Calls, c.s.alice);
    let answered_call = || async {
        assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
        assert_eq!(
            c.join(&bob, dm).await.status(),
            StatusCode::OK,
            "bob answers"
        );
        c.leave(&bob).await;
        c.leave(&alice).await;
    };

    // An unanswered start stays counted; each answered call takes back its own.
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    c.leave(&alice).await;
    assert!(
        next_message(&mut alice_ws, WAIT).await.is_some(),
        "the record"
    );
    answered_call().await;
    // The call's record comes once its start has been taken back.
    assert!(next_message(&mut alice_ws, WAIT).await.is_some());
    assert_eq!(starts(), 1, "only the answered call's start went");
    answered_call().await;
    assert!(next_message(&mut alice_ws, WAIT).await.is_some());
    assert_eq!(starts(), 1);

    // No more are taken back in a window than the limit: a second account answering
    // can't lift it for good.
    assert_eq!(
        c.join(&alice, dm).await.status(),
        StatusCode::OK,
        "one start left"
    );
    assert_eq!(c.join(&bob, dm).await.status(), StatusCode::OK);
    c.leave(&bob).await;
    c.leave(&alice).await;
    assert!(next_message(&mut alice_ws, WAIT).await.is_some());
    assert_eq!(starts(), 2, "the third answered call isn't taken back");
    assert_eq!(
        c.join(&alice, dm).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn joining_your_own_call_from_another_device_isnt_an_answer(pool: PgPool) {
    let config = Config {
        calls_per_user: (1, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, alice_laptop, bob) = (
        c.login("alice").await,
        c.login("alice").await,
        c.login("bob").await,
    );
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (_laptop_ws, _) = c.device(&alice_laptop).await;
    let (_bob_ws, _) = c.device(&bob).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    assert_eq!(c.join(&alice_laptop, dm).await.status(), StatusCode::OK);
    c.leave(&alice_laptop).await;
    assert!(
        next_message(&mut alice_ws, WAIT).await.is_some(),
        "the record"
    );
    assert_eq!(
        c.join(&alice, dm).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "nobody rung picked up, so the start still counts"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn joining_after_the_ring_gave_up_isnt_picking_up(pool: PgPool) {
    let config = Config {
        calls_per_user: (1, Duration::from_secs(60)),
        ..quick_rings()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    assert_eq!(c.join(&alice, dm).await.status(), StatusCode::OK);
    assert!(matches!(
        next_call_frame(&mut bob_ws, WAIT).await,
        Some(ServerFrame::CallRinging(_))
    ));
    expect_ring_end(&mut bob_ws, dm, RingEnd::TimedOut).await;
    assert_eq!(c.join(&bob, dm).await.status(), StatusCode::OK);
    c.leave(&bob).await;
    c.leave(&alice).await;
    assert!(
        next_message(&mut alice_ws, WAIT).await.is_some(),
        "the record"
    );
    assert_eq!(
        c.join(&alice, dm).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "only someone rung picking up takes the start back"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_conversations_people_can_join_or_decline(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.group_of_four().await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_carol_ws, _) = c.device(&carol).await;
    assert_eq!(c.join(&carol, dm).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(c.decline(&carol, dm).await, StatusCode::NOT_FOUND);
    assert_eq!(
        c.decline(&carol, ChannelId::new()).await,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn losing_the_conversation_ends_your_part(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    assert_eq!(c.join(&alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    assert_eq!(c.join(&bob, group).await.status(), StatusCode::OK);

    // Conversations have no "remove" yet; take bob and carol out directly.
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = ANY($2)")
        .bind(group.as_uuid())
        .bind(vec![c.s.bob.as_uuid(), c.s.carol.as_uuid()])
        .execute(&c.pool)
        .await
        .unwrap();
    c.srv.state().access_changed(&[c.s.bob, c.s.carol]).await;
    let hub = &c.srv.state().hub;
    assert_eq!(
        hub.voice_channel_of(c.s.bob),
        None,
        "bob is out of the call"
    );
    assert!(hub.rings_of(c.s.carol).is_empty(), "carol isn't rung");
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_you_just_blocked_never_rings_you_even_mid_answer(pool: PgPool) {
    let (config, pause) = pausing();
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_bob_ws, _) = c.device(&bob).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let starting = paused_join(&c, &alice, dm);
    pause.reached().await;
    pause.release();
    assert_eq!(starting.await.unwrap(), StatusCode::OK);

    // bob answers; while his join is between its checks and the hub, alice blocks him,
    // which ends her call. His join then finds no call to answer.
    let answering = paused_join(&c, &bob, dm);
    pause.reached().await;
    c.block(&alice, c.s.bob).await;
    pause.release();
    assert_eq!(answering.await.unwrap(), StatusCode::FORBIDDEN);
    let got = next_call_frame(&mut alice_ws, QUIET).await;
    assert!(got.is_none(), "nothing rings alice from bob: {got:?}");
    assert!(!c.srv.state().hub.call_going(dm));
}

#[sqlx::test(migrations = "./migrations")]
async fn two_starting_at_once_spend_one_call_start(pool: PgPool) {
    let (mut config, pause) = pausing();
    config.calls_per_user = (1, Duration::from_secs(60));
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    // Both press "call" together: each finds no call before the hub has either join.
    let first = paused_join(&c, &alice, dm);
    pause.reached().await;
    let second = paused_join(&c, &bob, dm);
    pause.reached().await;
    pause.release();
    pause.release();
    assert_eq!(first.await.unwrap(), StatusCode::OK);
    assert_eq!(second.await.unwrap(), StatusCode::OK);
    // Only whoever started it spent their one start. Asked while the call goes on: once
    // it ends, answered, the start is taken back.
    let state = c.srv.state();
    let spent = [c.s.alice, c.s.bob].map(|u| state.counted(RateLimitKind::Calls, u));
    assert_eq!(spent.iter().sum::<usize>(), 1, "{spent:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_graceful_shutdown_records_the_calls_still_going(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dave = c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let answered = c.conversation(&alice, &[c.s.bob]).await;
    let missed = c.conversation(&carol, &[dave]).await;
    // Joining voice takes a connected device.
    let (_alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    let (_carol_ws, _) = c.device(&carol).await;
    let dave_t = c.login("dave").await;
    let (mut dave_ws, _) = c.device(&dave_t).await;
    assert_eq!(c.join(&alice, answered).await.status(), StatusCode::OK);
    assert_eq!(c.join(&bob, answered).await.status(), StatusCode::OK);
    assert_eq!(c.join(&carol, missed).await.status(), StatusCode::OK);
    expect_ring(&mut dave_ws, missed, c.s.carol).await;
    let before = time::OffsetDateTime::now_utc();

    // While the server drains its requests (one may still start or answer a call), the
    // calls go on: they end only once it's done.
    let hub = c.srv.state().hub.clone();
    c.srv.state().shutdown.cancel();
    tokio::time::sleep(QUIET).await;
    assert!(hub.call_going(answered) && hub.call_going(missed));

    let (alice_id, carol_id) = (c.s.alice, c.s.carol);
    let Ctx(crate::shared::support::Ctx { srv, pool, .. }) = c;
    srv.shutdown().await.unwrap();
    let after = time::OffsetDateTime::now_utc();
    assert!(!hub.call_going(answered) && !hub.call_going(missed));
    assert!(
        hub.rings_of(dave).is_empty(),
        "the ring ended with its call"
    );

    // Written before shutdown finished, as if everyone had left just then.
    let records: Vec<(Uuid, Uuid, String, sqlx::types::Json<CallRecordDto>)> = sqlx::query_as(
        "SELECT channel_id, author_id, body, call FROM messages WHERE call IS NOT NULL",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(records.len(), 2, "one record per call: {records:?}");
    for (channel, author, body, record) in records {
        let (channel, author) = (ChannelId::from_uuid(channel), UserId::from_uuid(author));
        assert!(
            record.ended_at >= before && record.ended_at <= after,
            "{record:?}"
        );
        if channel == answered {
            assert_eq!(author, alice_id);
            assert!(!record.missed, "{record:?}");
        } else {
            assert_eq!(channel, missed);
            assert_eq!(author, carol_id);
            assert!(record.missed, "{record:?}");
            assert_eq!(body, "Missed call");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_people_in_the_call_hear_who_declined(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dave = c.group_of_four().await;
    let (alice, bob, carol, dave_t) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
        c.login("dave").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol, dave]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let mut alice_old = c.gateway_with(&alice, &["resume.v1", "voice.v1"]).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    let (mut dave_ws, _) = c.device(&dave_t).await;
    assert_eq!(c.join(&alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, group, c.s.alice).await;
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    assert_eq!(c.join(&carol, group).await.status(), StatusCode::OK);

    assert_eq!(c.decline(&bob, group).await, StatusCode::NO_CONTENT);
    let declined = Some((group, c.s.bob));
    assert_eq!(
        next_declined(&mut alice_ws, WAIT).await,
        declined,
        "the caller"
    );
    assert_eq!(
        next_declined(&mut carol_ws, WAIT).await,
        declined,
        "and the others in it"
    );
    expect_ring_end(&mut bob_ws, group, RingEnd::Declined).await;
    assert_eq!(
        next_declined(&mut bob_ws, QUIET).await,
        None,
        "the decliner isn't in the call"
    );
    assert_eq!(
        next_declined(&mut dave_ws, QUIET).await,
        None,
        "nor is dave, still rung"
    );
    assert_eq!(
        next_declined(&mut alice_old, QUIET).await,
        None,
        "an app without calls.v1 isn't told"
    );

    assert_eq!(c.decline(&bob, group).await, StatusCode::NO_CONTENT);
    assert_eq!(
        next_declined(&mut alice_ws, QUIET).await,
        None,
        "declining again declines nothing"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_decline_tells_nothing_a_block_hides(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dave = c.group_of_four().await;
    let (alice, bob, carol, dave_t) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
        c.login("dave").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol, dave]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (_bob_ws, _) = c.device(&bob).await;
    let (mut carol_ws, _) = c.device(&carol).await;
    let (mut dave_ws, _) = c.device(&dave_t).await;
    // bob blocked the caller before the call: it never rings him.
    c.block(&bob, c.s.alice).await;
    assert_eq!(c.join(&alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut carol_ws, group, c.s.alice).await;
    expect_ring(&mut dave_ws, group, c.s.alice).await;

    // His decline declines nothing, so alice hears nothing.
    assert_eq!(c.decline(&bob, group).await, StatusCode::NO_CONTENT);
    // dave blocks her while rung: his ring ends, which isn't a decline either.
    c.block(&dave_t, c.s.alice).await;
    expect_ring_end(&mut dave_ws, group, RingEnd::Ended).await;
    // carol's decline is the first alice hears of: nothing came before it.
    assert_eq!(c.decline(&carol, group).await, StatusCode::NO_CONTENT);
    assert_eq!(
        next_declined(&mut alice_ws, WAIT).await,
        Some((group, c.s.carol))
    );
    assert_eq!(next_declined(&mut alice_ws, QUIET).await, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_decline_before_the_ring_sounds_tells_nobody(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.group_of_four().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    let (mut alice_ws, _) = c.device(&alice).await;
    let (mut bob_ws, _) = c.device(&bob).await;
    let (_carol_ws, _) = c.device(&carol).await;
    let session: Uuid =
        sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(c.s.alice.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    // A start whose rings aren't announced yet (its second block check is still going).
    let hub = &c.srv.state().hub;
    let (_, started) = hub
        .join_call(
            c.s.alice,
            yapp_domain::SessionId::from_uuid(session),
            group,
            Arrival::new(hub.seat_turn(), false, false),
            &[c.s.bob, c.s.carol],
            || Ok(std::time::Instant::now()),
        )
        .unwrap();
    assert!(started.is_some());

    assert!(hub.decline_ring(c.s.bob, group), "it rang him, unheard");
    assert_eq!(
        next_declined(&mut alice_ws, QUIET).await,
        None,
        "nobody hears of a ring that never sounded"
    );
    expect_no_ring(&mut bob_ws, "nor of its end").await;
}
