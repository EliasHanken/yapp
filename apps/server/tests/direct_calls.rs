//! Direct one-to-one calls (fast voice slice 6, `calls.direct.v1`,
//! docs/plans/2026-12-20-fast-voice.md "Direct 1:1 calls"): a direct call shows each
//! side the other's network addresses, so the server decides who may. It offers one
//! only in a one-to-one conversation, once both people are in its call, between friends
//! or two people who have both written there, with no block or message request between
//! them and neither on "never". It relays the two devices' signals to each other and to
//! nothing else, capped in size and rate, and a refusal never says why.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, DirectConnections, UserId};
use yapp_protocol::direct_calls::{DirectOffer, DirectSettingsDto, MAX_SIGNAL_BYTES};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{CreateChannelResponse, JoinVoiceResponse, OpenDirectResponse};
use yapp_server::app::Config;
use yapp_server::calls::JoinPause;
use yapp_server::testing::add_member;

/// What an app that speaks direct calls asks for on the gateway.
const FEATURES: &[&str] = &["resume.v1", "voice.v1", "calls.v1", "calls.direct.v1"];
/// And an app from before them.
const OLD_FEATURES: &[&str] = &["resume.v1", "voice.v1", "calls.v1"];
/// What it names on its requests.
const HEADER: &str = "calls.direct.v1";
/// How long to listen to be sure a frame doesn't come.
const QUIET: Duration = Duration::from_millis(300);
/// How long a frame that must come may take: generous, since a call's record is
/// written by a background task before it's sent.
const WAIT: Duration = Duration::from_secs(30);

/// Starting calls isn't what these tests limit.
fn config() -> Config {
    Config {
        calls_per_user: (1_000, Duration::from_secs(60)),
        ..Config::default()
    }
}

/// Everyone's calls may connect to friends and people they talk to, whatever the default is.
async fn of_people_who_talk(pool: PgPool, config: Config) -> Ctx {
    let c = Ctx::with_config(pool, config).await;
    sqlx::query("UPDATE users SET direct_connections = 'talk'")
        .execute(&c.pool)
        .await
        .unwrap();
    c
}

impl Ctx {
    /// The conversation between `token`'s user and `with`.
    async fn conversation(&self, token: &str, with: &[UserId]) -> ChannelId {
        let r = self
            .post_json(token, "/v1/dms", &json!({ "user_ids": with }))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    /// Join `ch`'s call, naming `features` (none for an app from before direct calls).
    async fn join_naming(
        &self,
        token: &str,
        ch: ChannelId,
        features: Option<&str>,
    ) -> reqwest::Response {
        let r = self
            .http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}));
        let r = match features {
            Some(features) => r.header("yapp-features", features),
            None => r,
        };
        r.send().await.unwrap()
    }

    /// Join `ch`'s call as an app that speaks direct calls: what the answer says about
    /// going direct.
    async fn join(&self, token: &str, ch: ChannelId) -> Option<DirectOffer> {
        let r = self.join_naming(token, ch, Some(HEADER)).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<JoinVoiceResponse>().await.unwrap().direct
    }

    async fn leave(&self, token: &str) {
        let r = self.delete(token, "/v1/voice").await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn signal(&self, token: &str, ch: ChannelId, signal: &str) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/calls/{ch}/signal")))
            .bearer_auth(token)
            .header("yapp-features", HEADER)
            .json(&json!({ "signal": signal }))
            .send()
            .await
            .unwrap()
    }

    /// Choose who `token`'s calls may connect to directly.
    async fn set_direct(&self, token: &str, connections: &str) {
        let r = self
            .http
            .put(self.url("/v1/account/direct-settings"))
            .bearer_auth(token)
            .header("yapp-features", HEADER)
            .json(&json!({ "connections": connections }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{connections}");
    }

    async fn direct_setting(&self, token: &str) -> DirectConnections {
        let r = self
            .http
            .get(self.url("/v1/account/direct-settings"))
            .bearer_auth(token)
            .header("yapp-features", HEADER)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<DirectSettingsDto>().await.unwrap().connections
    }

    /// `a` and `b` are friends, as stored: for setting up, not for what accepting does.
    async fn friends_already(&self, a: UserId, b: UserId) {
        sqlx::query(
            "INSERT INTO friendships (user_lo, user_hi) VALUES (least($1, $2), greatest($1, $2))",
        )
        .bind(a.as_uuid())
        .bind(b.as_uuid())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn friends_no_more(&self) {
        sqlx::query("DELETE FROM friendships")
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Alice and bob, each on a device that speaks direct calls, in a conversation
    /// where both have written: the two tokens, the two sockets, the conversation.
    async fn two_who_talk(&self) -> (String, String, Ws, Ws, ChannelId) {
        let (alice, bob) = (self.login("alice").await, self.login("bob").await);
        let dm = self.conversation(&alice, &[self.s.bob]).await;
        self.said(&alice, dm, "hi bob").await;
        self.said(&bob, dm, "hi alice").await;
        let alice_ws = self.gateway_with(&alice, FEATURES).await;
        let bob_ws = self.gateway_with(&bob, FEATURES).await;
        (alice, bob, alice_ws, bob_ws, dm)
    }
}

/// The next frame about a direct call (`call.direct`, `call.signal`) within `wait`,
/// skipping everything else.
async fn direct_frame_within(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await else {
            return None;
        };
        if let Message::Text(t) = frame
            && let Ok(Some(f @ (ServerFrame::CallDirect { .. } | ServerFrame::CallSignal { .. }))) =
                ServerFrame::decode(&t)
        {
            return Some(f);
        }
    }
}

async fn offered(ws: &mut Ws, ch: ChannelId, why: &str) {
    assert_eq!(
        direct_frame_within(ws, WAIT).await,
        Some(ServerFrame::CallDirect {
            channel_id: ch,
            direct: DirectOffer::Offered,
        }),
        "{why}"
    );
}

/// The device is told, on connecting again, that its offer still stands.
async fn still_offered(ws: &mut Ws, ch: ChannelId, why: &str) {
    assert_eq!(
        direct_frame_within(ws, WAIT).await,
        Some(ServerFrame::CallDirect {
            channel_id: ch,
            direct: DirectOffer::StillOffered,
        }),
        "{why}"
    );
}

/// The device is told the direct connection it was offered is over.
async fn withdrawn(ws: &mut Ws, ch: ChannelId, why: &str) {
    assert_eq!(
        direct_frame_within(ws, WAIT).await,
        Some(ServerFrame::CallDirect {
            channel_id: ch,
            direct: DirectOffer::Withdrawn,
        }),
        "{why}"
    );
}

async fn signalled(ws: &mut Ws, ch: ChannelId, from: UserId, signal: &str, why: &str) {
    assert_eq!(
        direct_frame_within(ws, WAIT).await,
        Some(ServerFrame::CallSignal {
            channel_id: ch,
            from,
            signal: signal.into(),
        }),
        "{why}"
    );
}

async fn nothing_direct(ws: &mut Ws, why: &str) {
    let got = direct_frame_within(ws, QUIET).await;
    assert!(got.is_none(), "{why}: got {got:?}");
}

/// The call in `ch` that just ended is written into it (its record comes as a message).
async fn call_recorded(ws: &mut Ws, ch: ChannelId) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("the call's record in time")
            .expect("the connection stays open");
        if let Ok(Message::Text(t)) = frame
            && let Ok(Some(ServerFrame::MessageCreated { message })) = ServerFrame::decode(&t)
            && message.channel_id == ch
            && message.call.is_some()
        {
            return;
        }
    }
}

/// A signal that was refused: always the same answer, whatever the reason.
async fn refused(r: reqwest::Response, why: &str) {
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "{why}");
    let body: Value = r.json().await.unwrap();
    assert_eq!(
        body,
        json!({"error": {"code": "not_found", "message": "not found"}}),
        "{why}: a refusal never says why"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn direct_is_offered_only_between_two_people_who_talk(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;

    // Nobody has written: sharing a workspace is not talking.
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, None, "neither has written");
    nothing_direct(&mut alice_ws, "neither has written").await;
    refused(c.signal(&alice, dm, "offer").await, "neither has written").await;
    c.leave(&alice).await;
    c.leave(&bob).await;
    call_recorded(&mut alice_ws, dm).await;

    // Bob has written. Alice has the call's record under her name and a message she
    // took back: neither is writing.
    c.said(&bob, dm, "hi alice").await;
    let oops = c.said(&alice, dm, "oops").await;
    let r = c
        .delete(&alice, &format!("/v1/channels/{dm}/messages/{oops}"))
        .await;
    assert!(r.status().is_success());
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, None, "only bob has written");
    nothing_direct(&mut alice_ws, "only bob has written").await;
    refused(c.signal(&bob, dm, "offer").await, "only bob has written").await;
    c.leave(&alice).await;
    c.leave(&bob).await;

    // Both have written.
    c.said(&alice, dm, "hi bob").await;
    assert_eq!(c.join(&alice, dm).await, None, "alone in the call");
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "alice hears when bob joins").await;
    nothing_direct(&mut bob_ws, "bob was told in his join's answer").await;
    c.leave(&alice).await;
    c.leave(&bob).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_group_or_a_voice_channel_never_goes_direct(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.friends_already(c.s.alice, c.s.bob).await;
    let group = c.conversation(&alice, &[c.s.bob, c.s.carol]).await;
    for token in [&alice, &bob, &carol] {
        c.said(token, group, "hi all").await;
    }
    let r = c
        .post_json(
            &alice,
            &format!("/v1/workspaces/{}/channels", c.s.ws_a),
            &json!({"name": "lounge", "kind": "public", "medium": "voice"}),
        )
        .await;
    let lounge = r.json::<CreateChannelResponse>().await.unwrap().channel.id;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let _bob_ws = c.gateway_with(&bob, FEATURES).await;

    for (room, what) in [(group, "a group"), (lounge, "a voice channel")] {
        assert_eq!(c.join(&alice, room).await, None);
        assert_eq!(c.join(&bob, room).await, None, "{what}, two friends in it");
        nothing_direct(&mut alice_ws, what).await;
        refused(c.signal(&alice, room, "offer").await, what).await;
        refused(c.signal(&bob, room, "offer").await, what).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_is_offered_or_relayed_until_both_have_joined(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;

    // Alice calls; bob's app rings. Ringing says nothing about going direct, to
    // either of them, and carries no signal.
    assert_eq!(c.join(&alice, dm).await, None, "bob isn't in the call");
    refused(c.signal(&alice, dm, "offer").await, "bob isn't in the call").await;
    refused(c.signal(&bob, dm, "offer").await, "bob isn't in the call").await;
    nothing_direct(&mut bob_ws, "a ring reveals nothing").await;
    nothing_direct(&mut alice_ws, "nor does ringing someone").await;

    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in").await;
    assert_eq!(
        c.signal(&alice, dm, "offer").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, "offer", "both are in").await;

    // Bob hangs up: nothing reaches him any more.
    c.leave(&bob).await;
    refused(c.signal(&alice, dm, "more").await, "bob left").await;
    refused(c.signal(&bob, dm, "more").await, "bob left").await;
    nothing_direct(&mut bob_ws, "bob left").await;

    // He comes back: a new offer, to both.
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "bob is back").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_a_request_or_never_means_relay_only(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;

    // Never, on either side.
    for (who, name) in [(&bob, "bob"), (&alice, "alice")] {
        c.set_direct(who, "never").await;
        assert_eq!(c.join(&alice, dm).await, None);
        assert_eq!(c.join(&bob, dm).await, None, "{name} chose never");
        nothing_direct(&mut alice_ws, "someone chose never").await;
        refused(c.signal(&alice, dm, "offer").await, "someone chose never").await;
        refused(c.signal(&bob, dm, "offer").await, "someone chose never").await;
        nothing_direct(&mut alice_ws, "someone chose never").await;
        nothing_direct(&mut bob_ws, "someone chose never").await;

        // The rule is read at every signal: back on talk, signals pass; on
        // never again, they stop.
        c.set_direct(who, "talk").await;
        assert_eq!(
            c.signal(&alice, dm, "offer").await.status(),
            StatusCode::NO_CONTENT
        );
        signalled(&mut bob_ws, dm, c.s.alice, "offer", "back on talk").await;
        c.set_direct(who, "never").await;
        refused(c.signal(&alice, dm, "more").await, "never again").await;
        c.set_direct(who, "talk").await;
        c.leave(&alice).await;
        c.leave(&bob).await;
    }

    // A message request, pending or ignored: the conversation isn't theirs. (Someone
    // it waits on can't join its call at all; here the membership changes under a call.)
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "they talk").await;
    for request in ["pending", "ignored"] {
        sqlx::query(
            "UPDATE channel_members SET request = $3 WHERE channel_id = $1 AND user_id = $2",
        )
        .bind(dm.as_uuid())
        .bind(c.s.bob.as_uuid())
        .bind(request)
        .execute(&c.pool)
        .await
        .unwrap();
        refused(c.signal(&alice, dm, "offer").await, request).await;
        refused(c.signal(&bob, dm, "offer").await, request).await;
    }
    sqlx::query("UPDATE channel_members SET request = NULL WHERE channel_id = $1")
        .bind(dm.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        c.signal(&alice, dm, "offer").await.status(),
        StatusCode::NO_CONTENT,
        "accepted again"
    );
    signalled(&mut bob_ws, dm, c.s.alice, "offer", "accepted again").await;

    // A block, as stored (one racing the call's end): no signal passes it, either way.
    sqlx::query("INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2)")
        .bind(c.s.bob.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    refused(c.signal(&alice, dm, "offer").await, "bob blocked alice").await;
    refused(c.signal(&bob, dm, "offer").await, "bob blocked alice").await;
    sqlx::query("DELETE FROM user_blocks")
        .execute(&c.pool)
        .await
        .unwrap();

    // And a block made the usual way ends the call, with everything direct.
    let r = c
        .put_json(
            &alice,
            &format!("/v1/account/blocks/{}", c.s.bob),
            &json!({}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    refused(c.signal(&alice, dm, "offer").await, "alice blocked bob").await;
    refused(c.signal(&bob, dm, "offer").await, "alice blocked bob").await;
    nothing_direct(&mut bob_ws, "alice blocked bob").await;
    nothing_direct(&mut alice_ws, "alice blocked bob").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_only_means_friends_only(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;

    // They talk, but bob connects directly to friends only.
    c.set_direct(&bob, "friends").await;
    assert_eq!(c.direct_setting(&bob).await, DirectConnections::Friends);
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, None, "they aren't friends");
    nothing_direct(&mut alice_ws, "they aren't friends").await;
    refused(c.signal(&alice, dm, "offer").await, "they aren't friends").await;
    refused(c.signal(&bob, dm, "offer").await, "they aren't friends").await;

    // Friends now: signals pass at once, and the next join is offered.
    c.friends_already(c.s.alice, c.s.bob).await;
    assert_eq!(
        c.signal(&bob, dm, "offer").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut alice_ws, dm, c.s.bob, "offer", "friends now").await;
    c.leave(&bob).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "friends now").await;

    // Whichever of the two chose it.
    c.set_direct(&bob, "talk").await;
    c.set_direct(&alice, "friends").await;
    assert_eq!(
        c.signal(&alice, dm, "offer").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, "offer", "still friends").await;

    // The friendship ends under the call: back to the relay.
    c.friends_no_more().await;
    refused(c.signal(&alice, dm, "more").await, "friends no more").await;
    refused(c.signal(&bob, dm, "more").await, "friends no more").await;
    c.leave(&bob).await;
    assert_eq!(c.join(&bob, dm).await, None, "friends no more");
    withdrawn(&mut alice_ws, dm, "friends no more").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_go_direct_without_having_written(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    c.friends_already(c.s.alice, c.s.bob).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let _bob_ws = c.gateway_with(&bob, FEATURES).await;
    assert_eq!(c.direct_setting(&alice).await, DirectConnections::Talk);

    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "friends").await;

    // Never still wins over friendship.
    c.set_direct(&alice, "never").await;
    refused(c.signal(&bob, dm, "offer").await, "alice chose never").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn signals_reach_only_the_other_seat(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    let (alice_laptop, bob_laptop, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mut alice_laptop_ws = c.gateway_with(&alice_laptop, FEATURES).await;
    let mut bob_laptop_ws = c.gateway_with(&bob_laptop, FEATURES).await;
    // Bob's calling device, connected a second time by something older.
    let mut bob_old_ws = c.gateway_with(&bob, OLD_FEATURES).await;
    let mut carol_ws = c.gateway_with(&carol, FEATURES).await;

    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "alice's calling device").await;
    nothing_direct(&mut alice_laptop_ws, "the offer is for her seat's device").await;

    assert_eq!(
        c.signal(&alice, dm, "from alice").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, "from alice", "bob's seat").await;
    assert_eq!(
        c.signal(&bob, dm, "from bob").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut alice_ws, dm, c.s.bob, "from bob", "alice's seat").await;

    // Only the two devices in the call may send.
    refused(
        c.signal(&alice_laptop, dm, "x").await,
        "alice's other device",
    )
    .await;
    refused(c.signal(&bob_laptop, dm, "x").await, "bob's other device").await;
    refused(c.signal(&carol, dm, "x").await, "carol isn't in it").await;
    let lounge = c.s.a_general;
    refused(c.signal(&alice, lounge, "x").await, "not her call").await;
    let r = c
        .http
        .post(c.url(&format!("/v1/calls/{dm}/signal")))
        .header("yapp-features", HEADER)
        .json(&json!({"signal": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "signed in only");

    nothing_direct(&mut bob_ws, "nothing but alice's one signal").await;
    nothing_direct(&mut alice_ws, "nothing but bob's one signal").await;
    nothing_direct(&mut alice_laptop_ws, "alice's other device").await;
    nothing_direct(&mut bob_laptop_ws, "bob's other device").await;
    nothing_direct(&mut bob_old_ws, "a connection that didn't ask").await;
    nothing_direct(&mut carol_ws, "someone else entirely").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_seat_taken_from_another_device_is_offered_again(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "the first offer").await;

    // Alice moves the call to her laptop: the laptop is offered, and bob hears that
    // he's dealing with a new device.
    let laptop = c.login("alice").await;
    let mut laptop_ws = c.gateway_with(&laptop, FEATURES).await;
    assert_eq!(c.join(&laptop, dm).await, Some(DirectOffer::Offered));
    offered(&mut bob_ws, dm, "alice's seat moved").await;

    assert_eq!(
        c.signal(&bob, dm, "to the laptop").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut laptop_ws, dm, c.s.bob, "to the laptop", "the seat").await;
    nothing_direct(&mut alice_ws, "her phone left the call").await;
    refused(c.signal(&alice, dm, "x").await, "the phone has no seat").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn signals_are_capped_in_size_and_rate(pool: PgPool) {
    let config = Config {
        call_signals_per_user: (3, Duration::from_secs(60)),
        ..config()
    };
    let c = of_people_who_talk(pool, config).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    assert_eq!(c.join(&alice, dm).await, None);
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "they talk").await;

    // Size: 8 KB passes whole, a byte more doesn't.
    let most = "s".repeat(MAX_SIGNAL_BYTES);
    assert_eq!(
        c.signal(&alice, dm, &most).await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, &most, "8 KB").await;
    let r = c.signal(&alice, dm, &format!("{most}s")).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(r).await, "payload_too_large");

    // Shape: a string and nothing else. What isn't a signal at all isn't counted as one.
    for bad in [
        json!({"signal": {"sdp": "v=0"}}),
        json!({"signal": "x", "to": c.s.carol}),
        json!({}),
    ] {
        let r = c
            .http
            .post(c.url(&format!("/v1/calls/{dm}/signal")))
            .bearer_auth(&alice)
            .header("yapp-features", HEADER)
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(error_code(r).await, "invalid_request");
    }
    nothing_direct(&mut bob_ws, "a refused signal reaches no one").await;

    // Rate: three a minute here, the one that was too long included.
    assert_eq!(
        c.signal(&alice, dm, "third").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, "third", "within the limit").await;
    let r = c.signal(&alice, dm, "fourth").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "call_signals");
    nothing_direct(&mut bob_ws, "a limited signal reaches no one").await;

    // Each person has their own allowance; and someone hammering a call that isn't
    // theirs is counted too, before anything is looked up.
    assert_eq!(
        c.signal(&bob, dm, "from bob").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(
        &mut alice_ws,
        dm,
        c.s.bob,
        "from bob",
        "bob's own allowance",
    )
    .await;
    let carol = c.login("carol").await;
    for _ in 0..3 {
        refused(c.signal(&carol, dm, "x").await, "carol isn't in it").await;
    }
    assert_eq!(
        c.signal(&carol, dm, "x").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn rejoining_in_a_loop_stops_offering(pool: PgPool) {
    // Joining a call going on isn't limited, and every offer tells the other app to
    // start its direct connection again: so offers count against the joiner's signals.
    let config = Config {
        call_signals_per_user: (3, Duration::from_secs(60)),
        ..config()
    };
    let c = of_people_who_talk(pool, config).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    assert_eq!(c.join(&alice, dm).await, None, "alone: nothing to count");
    for nth in 1..=3 {
        assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered), "{nth}");
        offered(&mut alice_ws, dm, "within bob's limit").await;
    }

    // Over it: bob is in the call, on the relay, and alice's app is told the one she had
    // with his seat before is over.
    let r = c.join_naming(&bob, dm, Some(HEADER)).await;
    assert_eq!(r.status(), StatusCode::OK, "the join itself still works");
    let answer: Value = r.json().await.unwrap();
    assert!(answer.get("direct").is_none(), "{answer}");
    assert_eq!(answer["states"].as_array().unwrap().len(), 2);
    withdrawn(&mut alice_ws, dm, "bob is over his limit").await;
    assert_eq!(c.join(&bob, dm).await, None);
    nothing_direct(&mut alice_ws, "said once, however often he joins").await;
    assert_eq!(
        c.signal(&bob, dm, "x").await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "offers and signals share one allowance"
    );

    // Alice's allowance is her own.
    assert_eq!(
        c.signal(&alice, dm, "from alice").await.status(),
        StatusCode::NO_CONTENT
    );
    signalled(&mut bob_ws, dm, c.s.alice, "from alice", "alice's own").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_gets_no_offer(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let dm = c.conversation(&alice, &[c.s.bob]).await;
    c.said(&alice, dm, "hi bob").await;
    c.said(&bob, dm, "hi alice").await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut bob_old_ws = c.gateway_with(&bob, OLD_FEATURES).await;

    // Bob's app is from before direct calls: nothing is said to it, and nothing to
    // alice, whose offer would have nobody to answer it.
    assert_eq!(c.join(&alice, dm).await, None);
    let r = c.join_naming(&bob, dm, None).await;
    assert_eq!(r.status(), StatusCode::OK);
    let answer: Value = r.json().await.unwrap();
    assert!(answer.get("direct").is_none(), "{answer}");
    nothing_direct(&mut alice_ws, "bob's app can't go direct").await;
    refused(c.signal(&alice, dm, "offer").await, "bob's app can't").await;
    nothing_direct(&mut bob_old_ws, "an app that didn't ask").await;

    // Naming the feature on a request isn't enough: signals come over the gateway.
    c.leave(&bob).await;
    assert_eq!(c.join(&bob, dm).await, None, "no connection to signal over");
    nothing_direct(&mut alice_ws, "bob's app can't go direct").await;

    // The other way round: alice's joining app is old, bob's speaks it.
    c.leave(&alice).await;
    c.leave(&bob).await;
    drop(bob_old_ws);
    let mut alice_old_ws = c.gateway_with(&alice, OLD_FEATURES).await;
    drop(alice_ws);
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    // Alice's old connection is the only one left on her device once the other closed.
    tokio::time::sleep(QUIET).await;
    assert_eq!(c.join(&bob, dm).await, None);
    let r = c.join_naming(&alice, dm, None).await;
    assert_eq!(r.status(), StatusCode::OK);
    let answer: Value = r.json().await.unwrap();
    assert!(answer.get("direct").is_none(), "{answer}");
    nothing_direct(&mut bob_ws, "alice's app can't go direct").await;
    nothing_direct(&mut alice_old_ws, "an app that didn't ask").await;

    // And to an app that doesn't name the feature, the routes don't exist.
    for (method, path, body) in [
        (
            reqwest::Method::POST,
            format!("/v1/calls/{dm}/signal"),
            json!({"signal": "x"}),
        ),
        (
            reqwest::Method::GET,
            "/v1/account/direct-settings".to_owned(),
            json!(null),
        ),
        (
            reqwest::Method::PUT,
            "/v1/account/direct-settings".to_owned(),
            json!({"connections": "never"}),
        ),
    ] {
        let r = c
            .http
            .request(method.clone(), c.url(&path))
            .bearer_auth(&bob)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(error_code(r).await, "unknown_endpoint", "{path}");
    }
    assert_eq!(c.direct_setting(&bob).await, DirectConnections::Talk);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_hasnt_chosen_has_the_default_and_the_choice_is_theirs(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(c.direct_setting(&alice).await, DirectConnections::DEFAULT);
    for choice in DirectConnections::ALL {
        c.set_direct(&alice, choice.as_str()).await;
        assert_eq!(c.direct_setting(&alice).await, choice);
        assert_eq!(
            c.direct_setting(&bob).await,
            DirectConnections::DEFAULT,
            "bob's stays as it was"
        );
    }
    let chose = "SELECT array_agg(username ORDER BY username) FROM users \
                 WHERE direct_connections IS NOT NULL";
    let chose: Vec<String> = sqlx::query_scalar(chose).fetch_one(&c.pool).await.unwrap();
    assert_eq!(chose, ["alice"], "known from those who didn't");
    for bad in [
        json!({"connections": "everyone"}),
        json!({"connections": "unknown"}),
        json!({"connections": "talk", "for": c.s.bob}),
        json!({}),
    ] {
        let r = c
            .http
            .put(c.url("/v1/account/direct-settings"))
            .bearer_auth(&alice)
            .header("yapp-features", HEADER)
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(c.direct_setting(&alice).await, DirectConnections::Never);
    let r = c
        .http
        .get(c.url("/v1/account/direct-settings"))
        .header("yapp-features", HEADER)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_offer_is_withdrawn_from_both_once_the_rule_stops_holding(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    // Another device of bob's is never told anything of it.
    let phone = c.login("bob").await;
    let mut phone_ws = c.gateway_with(&phone, FEATURES).await;
    let offer = async |alice_ws: &mut Ws| {
        c.leave(&bob).await;
        c.join(&alice, dm).await;
        assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
        offered(alice_ws, dm, "both are in it").await;
    };

    // Never, whoever of the two chose it, and from any device of theirs.
    offer(&mut alice_ws).await;
    c.set_direct(&phone, "never").await;
    withdrawn(&mut alice_ws, dm, "bob chose never").await;
    withdrawn(&mut bob_ws, dm, "bob chose never, on the phone").await;
    // Said once.
    c.set_direct(&bob, "never").await;
    nothing_direct(&mut alice_ws, "nothing is offered any more").await;
    // Allowed again: nothing by itself, the next join is offered.
    c.set_direct(&bob, "talk").await;
    nothing_direct(&mut bob_ws, "not by itself").await;

    // Friends only, between two who only talk.
    offer(&mut alice_ws).await;
    c.set_direct(&alice, "friends").await;
    withdrawn(&mut alice_ws, dm, "they aren't friends").await;
    withdrawn(&mut bob_ws, dm, "they aren't friends").await;

    // Friends, while that lasts.
    c.friends_already(c.s.alice, c.s.bob).await;
    offer(&mut alice_ws).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/friends/{}", c.s.alice)))
        .bearer_auth(&bob)
        .header("yapp-features", "friends.v1")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    withdrawn(&mut alice_ws, dm, "bob ended the friendship").await;
    withdrawn(&mut bob_ws, dm, "bob ended the friendship").await;
    nothing_direct(&mut phone_ws, "it isn't in the call").await;
}

/// They no longer both have a message there, so they don't talk any more.
#[sqlx::test(migrations = "./migrations")]
async fn deleting_your_last_message_there_withdraws_the_offer(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.said(&bob, dm, "more").await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;

    let theirs: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM messages WHERE channel_id = $1 AND author_id = $2 AND call IS NULL",
    )
    .bind(dm.as_uuid())
    .bind(c.s.bob.as_uuid())
    .fetch_all(&c.pool)
    .await
    .unwrap();
    let [one, other] = theirs[..] else {
        panic!("two messages: {theirs:?}")
    };
    let gone = async |message| {
        let r = c
            .delete(&bob, &format!("/v1/channels/{dm}/messages/{message}"))
            .await;
        assert!(r.status().is_success());
    };
    gone(one).await;
    nothing_direct(&mut alice_ws, "bob has another there").await;
    gone(other).await;
    withdrawn(&mut alice_ws, dm, "bob deleted their only message").await;
    withdrawn(&mut bob_ws, dm, "bob deleted their only message").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_change_that_ends_nothing_says_nothing(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;

    // Never offered: hearing it "withdrawn" would tell alice that bob changed something.
    c.set_direct(&alice, "friends").await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, None);
    c.set_direct(&bob, "never").await;
    nothing_direct(&mut alice_ws, "nothing was offered").await;
    nothing_direct(&mut bob_ws, "nothing was offered").await;

    // Offered, and the rule goes on holding: they talk.
    c.set_direct(&alice, "talk").await;
    c.set_direct(&bob, "talk").await;
    c.friends_already(c.s.alice, c.s.bob).await;
    c.leave(&bob).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;
    c.set_direct(&bob, "friends").await;
    nothing_direct(&mut alice_ws, "they're friends").await;

    // Offered to the seat she had before, but not to this one: they're no friends any more.
    c.friends_no_more().await;
    c.leave(&alice).await;
    assert_eq!(c.join(&alice, dm).await, None);
    c.set_direct(&bob, "never").await;
    nothing_direct(&mut alice_ws, "she was offered nothing in this seat").await;
    c.set_direct(&bob, "talk").await;
    c.leave(&bob).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "they talk").await;

    // Offered in a call that is over: that offer went with it.
    c.leave(&alice).await;
    c.leave(&bob).await;
    c.join(&alice, dm).await;
    c.set_direct(&bob, "never").await;
    nothing_direct(&mut alice_ws, "that call is over").await;
}

/// Who the server says is in `ch`'s call, to someone who joins it again.
async fn in_the_call(c: &Ctx, token: &str, ch: ChannelId) -> Vec<UserId> {
    let r = c.join_naming(token, ch, Some(HEADER)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let joined = r.json::<JoinVoiceResponse>().await.unwrap();
    joined.states.iter().map(|s| s.user_id).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_or_a_removed_account_does_to_a_direct_call_what_it_does_to_any(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;

    // Out of the workspace, bob keeps the conversation, which is in none, and its call.
    let ban = format!("/v1/workspaces/{}/bans/{}", c.s.ws_a, c.s.bob);
    let r = c.put_json(&alice, &ban, &json!({ "reason": "" })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(in_the_call(&c, &alice, dm).await.contains(&c.s.bob));

    // Bob's account goes: signed out everywhere and out of the call, so no signal passes.
    let r = c
        .http
        .post(c.url("/v1/account/delete"))
        .bearer_auth(&bob)
        .header("yapp-features", "account.v1")
        .json(&json!({ "password": support::PW, "username": "bob" }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    refused(c.signal(&alice, dm, "offer").await, "bob is gone").await;
    assert_eq!(in_the_call(&c, &alice, dm).await, [c.s.alice]);
    while let Some(frame) = direct_frame_within(&mut bob_ws, QUIET).await {
        assert!(
            !matches!(frame, ServerFrame::CallSignal { .. }),
            "bob is gone: {frame:?}"
        );
    }
}

/// Whoever is offered nothing with a new seat has given up the direct connection of the
/// one before; the other device can only know from the server. A later change of the rule
/// finds no offer to withdraw.
#[sqlx::test(migrations = "./migrations")]
async fn joining_again_without_an_offer_withdraws_the_one_there_was(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, _bob_ws, dm) = c.two_who_talk().await;
    let phone = c.login("bob").await;
    let _phone_ws = c.gateway_with(&phone, OLD_FEATURES).await;
    c.join(&alice, dm).await;
    let offer = async |alice_ws: &mut Ws| {
        assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
        offered(alice_ws, dm, "both are in it").await;
    };

    // The same device, not naming the feature.
    offer(&mut alice_ws).await;
    let r = c.join_naming(&bob, dm, None).await;
    assert_eq!(r.status(), StatusCode::OK);
    withdrawn(&mut alice_ws, dm, "bob's app didn't ask").await;
    c.set_direct(&phone, "never").await;
    nothing_direct(&mut alice_ws, "she was told already").await;
    c.set_direct(&phone, "talk").await;

    // The rule doesn't hold any more, which nobody was told of.
    offer(&mut alice_ws).await;
    sqlx::query("UPDATE users SET direct_connections = 'never' WHERE id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.join(&bob, dm).await, None);
    withdrawn(&mut alice_ws, dm, "bob may not").await;
    c.set_direct(&phone, "talk").await;

    // Another device takes the seat, with an app from before direct calls.
    offer(&mut alice_ws).await;
    let r = c.join_naming(&phone, dm, None).await;
    assert_eq!(r.status(), StatusCode::OK);
    withdrawn(&mut alice_ws, dm, "bob's phone can't").await;
}

/// A request can be given up at any moment, with the seat replaced already.
#[sqlx::test(migrations = "./migrations")]
async fn a_join_given_up_midway_withdraws_the_offer_too(pool: PgPool) {
    let pause = Arc::new(JoinPause::default());
    let config = Config {
        call_join_pause: Some(pause.clone()),
        ..config()
    };
    let c = of_people_who_talk(pool, config).await;
    let (alice, bob, mut alice_ws, _bob_ws, dm) = c.two_who_talk().await;
    for token in [&alice, &bob] {
        pause.release();
        c.join(token, dm).await;
        pause.reached().await;
    }
    offered(&mut alice_ws, dm, "both are in it").await;

    let joining = c.http.put(c.url(&format!("/v1/channels/{dm}/voice")));
    let joining = joining
        .bearer_auth(&bob)
        .header("yapp-features", HEADER)
        .json(&json!({}));
    let joining = tokio::spawn(joining.send());
    pause.reached().await;
    // With the seat taken, it stops at looking for a block.
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE user_blocks IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    pause.release();
    nothing_direct(&mut alice_ws, "it may still be offered").await;
    joining.abort();
    withdrawn(&mut alice_ws, dm, "bob's app hung up on the server").await;
    held.rollback().await.unwrap();
}

/// What was said while a device had no connection is lost.
#[sqlx::test(migrations = "./migrations")]
async fn a_device_that_connects_again_is_told_how_its_offer_stands(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    let away = async |ws: Ws| {
        drop(ws);
        tokio::time::sleep(QUIET).await;
    };

    // Nothing was offered: nothing is said, or it would tell of the other's choice.
    c.join(&alice, dm).await;
    away(alice_ws).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    nothing_direct(&mut alice_ws, "bob isn't in the call").await;

    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;
    away(alice_ws).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    still_offered(&mut alice_ws, dm, "it stands").await;

    away(alice_ws).await;
    c.set_direct(&bob, "never").await;
    withdrawn(&mut bob_ws, dm, "bob chose never").await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    withdrawn(&mut alice_ws, dm, "bob chose never while she was away").await;

    // Another device of hers isn't in it.
    let phone = c.login("alice").await;
    let mut phone_ws = c.gateway_with(&phone, FEATURES).await;
    nothing_direct(&mut phone_ws, "it isn't in the call").await;
}

/// A device joins again as it connects again, and the offer is made as it connects, before the
/// join gets to it. The other device starts anew, so this one has to as well: it may still have
/// the connection from before.
#[sqlx::test(migrations = "./migrations")]
async fn an_offer_made_on_connecting_starts_both_anew(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.join(&bob, dm).await;
    assert_eq!(c.join(&alice, dm).await, Some(DirectOffer::Offered));
    offered(&mut bob_ws, dm, "both are in it").await;

    // Her seat is new, and the join stops at reading what she may do there.
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE voice_mutes IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let hub = &c.srv.state().hub;
    let joining = c.join(&alice, dm);
    let connecting = async {
        let until = tokio::time::Instant::now() + WAIT;
        while hub.offered_direct(c.s.alice).is_some() {
            assert!(tokio::time::Instant::now() < until, "she has a new seat");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(alice_ws);
        let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
        offered(&mut bob_ws, dm, "she's back").await;
        offered(&mut alice_ws, dm, "bob starts anew").await;
        held.rollback().await.unwrap();
        alice_ws
    };
    let (answer, mut alice_ws) = tokio::join!(joining, connecting);
    assert_eq!(answer, Some(DirectOffer::StillOffered), "one offer");
    nothing_direct(&mut alice_ws, "she knows").await;
    nothing_direct(&mut bob_ws, "so does he").await;
}

/// The other took a new seat while a device had no connection, which ends the offer and makes
/// none. So it's made as the device is back, once, to who may have it and within the limit.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_seat_taken_while_a_device_was_away_is_offered_as_its_back(pool: PgPool) {
    const OFFERS: usize = 3;
    let config = Config {
        call_signals_per_user: (OFFERS, Duration::from_secs(600)),
        ..config()
    };
    let c = of_people_who_talk(pool, config).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;
    let seat_taken_while_away = async |ws: Ws| {
        drop(ws);
        tokio::time::sleep(QUIET).await;
        assert_eq!(c.join(&bob, dm).await, None, "she isn't there");
    };

    for _ in 0..OFFERS {
        seat_taken_while_away(alice_ws).await;
        alice_ws = c.gateway_with(&alice, FEATURES).await;
        withdrawn(&mut alice_ws, dm, "it was with his seat before").await;
        offered(&mut alice_ws, dm, "both may").await;
        offered(&mut bob_ws, dm, "she's back").await;
    }
    drop(alice_ws);
    tokio::time::sleep(QUIET).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    still_offered(&mut alice_ws, dm, "connecting again makes no new one").await;
    nothing_direct(&mut bob_ws, "nor for bob").await;

    // One more than she has.
    seat_taken_while_away(alice_ws).await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    withdrawn(&mut alice_ws, dm, "it was with his seat before").await;
    nothing_direct(&mut alice_ws, "she's over the limit").await;
    nothing_direct(&mut bob_ws, "so he's told nothing").await;
}

/// Coming back is no way around the other's choice.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_any_more_isnt_offered_it_on_coming_back(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    drop(alice_ws);
    tokio::time::sleep(QUIET).await;
    c.set_direct(&bob, "never").await;
    withdrawn(&mut bob_ws, dm, "bob chose never").await;
    for _ in 0..2 {
        let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
        withdrawn(&mut alice_ws, dm, "bob chose never").await;
        nothing_direct(&mut alice_ws, "he still does").await;
    }
    nothing_direct(&mut bob_ws, "he hears nothing of it").await;
}

/// As one connects while the other joins, both ask for it: the second time changes nothing.
/// Joining again is another seat, and does.
#[sqlx::test(migrations = "./migrations")]
async fn an_offer_that_stands_isnt_made_again(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.join(&alice, dm).await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "both are in it").await;
    for (user, other) in [(c.s.alice, c.s.bob), (c.s.bob, c.s.alice)] {
        let session: uuid::Uuid = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
        let session = yapp_domain::SessionId::from_uuid(session);
        let again = c
            .srv
            .state()
            .hub
            .offer_direct(user, session, dm, other, false);
        assert_eq!(again, Some(DirectOffer::StillOffered));
    }
    nothing_direct(&mut alice_ws, "she knows").await;
    nothing_direct(&mut bob_ws, "so does he").await;
    assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
    offered(&mut alice_ws, dm, "his device is new in it").await;
}

/// The change is made, and the app that asked for it is gone before the server got round
/// to the call.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_whose_request_was_given_up_still_withdraws(pool: PgPool) {
    let c = of_people_who_talk(pool, config()).await;
    let (alice, bob, mut alice_ws, mut bob_ws, dm) = c.two_who_talk().await;
    c.friends_already(c.s.alice, c.s.bob).await;
    c.set_direct(&alice, "friends").await;
    c.join(&alice, dm).await;
    let requests = [
        c.http
            .delete(c.url(&format!("/v1/friends/{}", c.s.alice)))
            .bearer_auth(&bob)
            .header("yapp-features", "friends.v1"),
        c.http
            .put(c.url("/v1/account/direct-settings"))
            .bearer_auth(&bob)
            .header("yapp-features", HEADER)
            .json(&json!({ "connections": "never" })),
    ];
    for request in requests {
        assert_eq!(c.join(&bob, dm).await, Some(DirectOffer::Offered));
        offered(&mut alice_ws, dm, "both are in it").await;
        // The rule can't be read for now.
        let mut held = c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE messages IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let asked = request.timeout(Duration::from_secs(1)).send().await;
        drop(asked);
        tokio::time::sleep(QUIET).await;
        held.rollback().await.unwrap();
        withdrawn(&mut alice_ws, dm, "bob took it back").await;
        withdrawn(&mut bob_ws, dm, "bob took it back").await;
        c.friends_no_more().await;
        c.friends_already(c.s.alice, c.s.bob).await;
    }
}
