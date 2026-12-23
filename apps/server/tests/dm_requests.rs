//! DM safety (`dm_requests.v1`, docs/plans/2026-12-20-dm-safety.md): who can message
//! you, and message requests. A new conversation from someone you don't already talk to
//! waits on you while you ask first: it isn't in your conversations, none of its events
//! reach your devices, and you can't write in it until you accept. Whoever wrote is never
//! told, unless you take messages only from people you already talk to: then they're
//! refused at once, by name.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId, DmFrom, UserId};
use yapp_protocol::dm_requests::{DmRequestsResponse, DmSettingsDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    ErrorBody, HistoryResponse, ListWorkspacesResponse, MessageDto, OpenDirectResponse,
};
use yapp_server::testing::add_member;

const FEATURE: &str = "dm_requests.v1";
/// A current app's connection: it speaks requests, and everything else a conversation
/// could send it.
const DEVICE: &[&str] = &[
    "resume.v1",
    "typing.v1",
    "voice.v1",
    "calls.v1",
    "directory.v1",
    FEATURE,
];

impl Ctx {
    /// A request as a current app sends it.
    fn as_app(&self, method: reqwest::Method, token: &str, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .header("yapp-features", FEATURE)
    }

    async fn set_dm_from(&self, token: &str, from: &str) {
        let r = self
            .as_app(reqwest::Method::PUT, token, "/v1/account/dm-settings")
            .json(&json!({ "from": from }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{from}");
        let set: DmSettingsDto = r.json().await.unwrap();
        assert_eq!(set.from.as_str(), from);
    }

    async fn dm_from(&self, token: &str) -> DmFrom {
        let r = self
            .as_app(reqwest::Method::GET, token, "/v1/account/dm-settings")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<DmSettingsDto>().await.unwrap().from
    }

    async fn open_dm(&self, token: &str, users: &[UserId]) -> reqwest::Response {
        self.post_json(token, "/v1/dms", &json!({ "user_ids": users }))
            .await
    }

    async fn dm(&self, token: &str, users: &[UserId]) -> ChannelId {
        let r = self.open_dm(token, users).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<OpenDirectResponse>().await.unwrap().direct.id
    }

    /// The conversations in `token`'s list, as a current app reads it.
    async fn directs(&self, token: &str) -> Vec<ChannelId> {
        let r = self
            .as_app(reqwest::Method::GET, token, "/v1/workspaces")
            .send()
            .await
            .unwrap();
        let l: ListWorkspacesResponse = r.json().await.unwrap();
        l.direct.into_iter().map(|d| d.id).collect()
    }

    async fn requests(&self, token: &str) -> DmRequestsResponse {
        let r = self
            .as_app(reqwest::Method::GET, token, "/v1/dms/requests")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn request_ids(&self, token: &str) -> Vec<ChannelId> {
        self.requests(token)
            .await
            .requests
            .into_iter()
            .map(|r| r.id)
            .collect()
    }

    async fn answer(&self, token: &str, dm: ChannelId, how: &str) -> StatusCode {
        self.as_app(reqwest::Method::POST, token, &format!("/v1/dms/{dm}/{how}"))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn say(&self, token: &str, dm: ChannelId, text: &str) -> reqwest::Response {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        self.post(token, dm, body).await
    }

    async fn said(&self, token: &str, dm: ChannelId, text: &str) -> yapp_domain::MessageId {
        let r = self.say(token, dm, text).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{text}");
        r.json::<MessageDto>().await.unwrap().id
    }

    async fn history_status(&self, token: &str, dm: ChannelId) -> StatusCode {
        self.get(token, &format!("/v1/channels/{dm}/messages"))
            .await
            .status()
    }

    async fn block(&self, token: &str, user: UserId, on: bool) {
        let method = if on {
            reqwest::Method::PUT
        } else {
            reqwest::Method::DELETE
        };
        let r = self
            .http
            .request(method, self.url(&format!("/v1/account/blocks/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// Carol joins workspace A, so alice, bob and carol can share a group.
    async fn carol_joins_a(&self) {
        add_member(&self.pool, self.s.ws_a, self.s.carol, "member").await;
    }
}

/// Every frame that comes until nothing has for a while (pings aside).
async fn frames_until_quiet(ws: &mut Ws) -> Vec<ServerFrame> {
    let mut frames = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_millis(400), ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                if let Ok(Some(frame)) = ServerFrame::decode(&t) {
                    frames.push(frame);
                }
            }
            Ok(Some(Ok(_))) => continue,
            _ => return frames,
        }
    }
}

/// Whether `frame` is about conversation `dm` (or a call ringing in it).
fn about(frame: &ServerFrame, dm: ChannelId) -> bool {
    let text = serde_json::to_string(frame).unwrap();
    text.contains(&dm.to_string())
}

async fn requests_changed(ws: &mut Ws) {
    next_matching(ws, "dm_requests.changed", |f| {
        matches!(f, ServerFrame::DmRequestsChanged).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn by_default_anyone_in_your_workspaces_can_start_a_conversation(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(c.dm_from(&alice).await, DmFrom::Workspaces);
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    assert_eq!(c.directs(&alice).await, vec![dm]);
    assert!(c.requests(&alice).await.requests.is_empty());
    c.said(&alice, dm, "hi bob").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_first_turns_a_new_conversation_into_a_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    assert_eq!(c.dm_from(&alice).await, DmFrom::Requests);

    let dm = c.dm(&bob, &[c.s.alice]).await;
    assert_eq!(c.directs(&bob).await, vec![dm], "bob has it as usual");
    assert!(c.directs(&alice).await.is_empty(), "not in alice's list");
    assert!(
        c.requests(&alice).await.requests.is_empty(),
        "a request with nothing in it isn't shown"
    );

    c.said(&bob, dm, "hi alice, we met at the meetup\nsecond line")
        .await;
    c.said(&bob, dm, "are you there?").await;
    let requests = c.requests(&alice).await.requests;
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.id, dm);
    assert_eq!(request.latest.author_id, c.s.bob);
    assert_eq!(request.latest.text, "are you there?");
    let mut members: Vec<UserId> = request.members.iter().map(|m| m.id).collect();
    members.sort();
    let mut both = vec![c.s.alice, c.s.bob];
    both.sort();
    assert_eq!(members, both);

    assert!(c.directs(&alice).await.is_empty(), "still not in her list");
    let r = c.get(&alice, &format!("/v1/channels/{dm}/messages")).await;
    assert_eq!(r.status(), StatusCode::OK, "she may read it to decide");
    let history: HistoryResponse = r.json().await.unwrap();
    assert_eq!(history.messages.len(), 2);
    assert!(
        c.requests(&bob).await.requests.is_empty(),
        "bob waits on nobody"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_request_shows_its_newest_message_as_one_short_line(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    let long = format!("{}\nand more", "word ".repeat(100));
    c.said(&bob, dm, &long).await;
    let latest = c.requests(&alice).await.requests[0].latest.clone();
    assert!(!latest.text.contains('\n'), "{:?}", latest.text);
    assert!(latest.text.chars().count() <= 141, "{}", latest.text.len());
    assert!(latest.text.starts_with("word word"));
}

#[sqlx::test(migrations = "./migrations")]
async fn accepting_a_request_makes_it_a_conversation(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;

    assert_eq!(c.answer(&alice, dm, "accept").await, StatusCode::NO_CONTENT);
    assert_eq!(c.directs(&alice).await, vec![dm]);
    assert!(c.requests(&alice).await.requests.is_empty());
    c.said(&alice, dm, "hi bob").await;
    assert_eq!(
        c.answer(&alice, dm, "accept").await,
        StatusCode::NOT_FOUND,
        "no longer a request"
    );
    assert_eq!(c.answer(&alice, dm, "ignore").await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn ignoring_a_request_hides_it_and_the_sender_learns_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    let before: Value = c.get(&bob, "/v1/workspaces").await.json().await.unwrap();

    assert_eq!(c.answer(&alice, dm, "ignore").await, StatusCode::NO_CONTENT);
    assert!(c.requests(&alice).await.requests.is_empty());
    assert!(c.directs(&alice).await.is_empty());
    assert_eq!(
        c.history_status(&alice, dm).await,
        StatusCode::NOT_FOUND,
        "an ignored request is gone for her"
    );
    assert_eq!(c.answer(&alice, dm, "accept").await, StatusCode::NOT_FOUND);

    let after: Value = c.get(&bob, "/v1/workspaces").await.json().await.unwrap();
    assert_eq!(before, after, "bob's view didn't change");
    c.said(&bob, dm, "hello?").await;
    assert!(
        c.requests(&alice).await.requests.is_empty(),
        "a new message doesn't bring it back"
    );
    assert_eq!(c.dm(&bob, &[c.s.alice]).await, dm, "the same conversation");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_people_you_already_talk_to_refuses_anyone_new_by_name(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "existing").await;
    let r = c.open_dm(&bob, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let body: ErrorBody = r.json().await.unwrap();
    assert_eq!(
        serde_json::to_value(body.error.code).unwrap(),
        json!("dm_closed")
    );
    assert!(
        body.error.message.contains("Alice"),
        "{}",
        body.error.message
    );
    assert!(c.directs(&bob).await.is_empty(), "nothing was started");
    assert!(c.directs(&alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn people_you_already_talk_to_go_straight_through(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.carol_joins_a().await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    // Alice and bob talk already; then alice closes her door.
    let one_to_one = c.dm(&alice, &[c.s.bob]).await;
    c.set_dm_from(&alice, "existing").await;
    assert_eq!(
        c.dm(&bob, &[c.s.alice]).await,
        one_to_one,
        "opening what exists is never refused"
    );
    let group = c.dm(&bob, &[c.s.alice, c.s.carol]).await;
    c.said(&bob, group, "the three of us").await;
    assert!(c.directs(&alice).await.contains(&group), "straight in");
    c.said(&alice, group, "hi both").await;

    // The same while asking first.
    c.set_dm_from(&alice, "requests").await;
    let carol = c.login("carol").await;
    let opened = c.open_dm(&carol, &[c.s.alice]).await;
    assert_eq!(opened.status(), StatusCode::OK);
    let with_carol = opened.json::<OpenDirectResponse>().await.unwrap().direct.id;
    c.said(&carol, with_carol, "hi alice").await;
    assert!(
        c.directs(&alice).await.contains(&with_carol),
        "a group with carol, where alice is in, counts as talking"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_group_waits_only_on_the_member_who_asks_first(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.carol_joins_a().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.set_dm_from(&alice, "requests").await;
    let group = c.dm(&bob, &[c.s.alice, c.s.carol]).await;
    c.said(&bob, group, "planning the trip").await;
    c.said(&carol, group, "count me in").await;

    assert_eq!(c.directs(&carol).await, vec![group], "carol is in as usual");
    assert!(c.directs(&alice).await.is_empty());
    assert_eq!(c.request_ids(&alice).await, vec![group]);
    let request = &c.requests(&alice).await.requests[0];
    assert_eq!(request.members.len(), 3);
    assert_eq!(request.latest.author_id, c.s.carol);
    let l: ListWorkspacesResponse = c.get(&carol, "/v1/workspaces").await.json().await.unwrap();
    assert_eq!(
        l.direct[0].members.len(),
        3,
        "everyone else sees alice in it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_pending_member_cant_write_react_type_or_join_its_call(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    let hi = c.said(&bob, dm, "hi alice").await;

    let r = c.say(&alice, dm, "hi bob").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .http
        .put(c.url(&format!(
            "/v1/channels/{dm}/messages/{hi}/reactions/{}",
            urlencoding("👍")
        )))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "no reactions");
    let r = c
        .post_json(&alice, &format!("/v1/channels/{dm}/typing"), &json!({}))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "no typing");
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{dm}/voice")))
        .bearer_auth(&alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "no joining its call");
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{dm}/read")))
        .bearer_auth(&alice)
        .json(&json!({ "seq": 1 }))
        .send()
        .await
        .unwrap();
    assert!(
        r.status().is_client_error(),
        "no read marks either: {}",
        r.status()
    );
}

fn urlencoding(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_pending_members_devices_hear_nothing_of_the_conversation(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let mut device = c.gateway_with(&alice, DEVICE).await;
    frames_until_quiet(&mut device).await;
    // Bob is connected, so he can start a call.
    let _bob_device = c.gateway_with(&bob, DEVICE).await;

    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    requests_changed(&mut device).await;
    let r = c
        .post_json(&bob, &format!("/v1/channels/{dm}/typing"), &json!({}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .http
        .put(c.url(&format!("/v1/channels/{dm}/voice")))
        .bearer_auth(&bob)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK, "bob starts a call");
    let heard = frames_until_quiet(&mut device).await;
    assert!(
        !heard.iter().any(|f| about(f, dm)),
        "nothing of it reached alice: {heard:?}"
    );

    // A device connecting now isn't subscribed to it, and replays nothing of it.
    let mut later = c.gateway_with(&alice, DEVICE).await;
    let heard = frames_until_quiet(&mut later).await;
    assert!(!heard.iter().any(|f| about(f, dm)), "{heard:?}");

    // Accepted, it reaches her like any conversation.
    assert_eq!(c.answer(&alice, dm, "accept").await, StatusCode::NO_CONTENT);
    next_matching(&mut device, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    c.said(&bob, dm, "welcome").await;
    let message = next_matching(&mut device, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(message.channel_id, dm);
}

#[sqlx::test(migrations = "./migrations")]
async fn your_devices_hear_when_your_requests_change(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let mut device = c.gateway_with(&alice, DEVICE).await;
    let mut other = c.gateway_with(&alice, DEVICE).await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi").await;
    requests_changed(&mut device).await;
    requests_changed(&mut other).await;
    assert_eq!(c.answer(&alice, dm, "ignore").await, StatusCode::NO_CONTENT);
    requests_changed(&mut other).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_someone_ignores_their_requests(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    let mut device = c.gateway_with(&alice, DEVICE).await;

    c.block(&alice, c.s.bob, true).await;
    requests_changed(&mut device).await;
    assert!(c.requests(&alice).await.requests.is_empty());
    c.block(&alice, c.s.bob, false).await;
    assert!(
        c.requests(&alice).await.requests.is_empty(),
        "unblocking doesn't bring it back"
    );
    assert!(c.directs(&alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_never_sees_a_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let mut old_device = c.gateway_with(&alice, &["resume.v1", "directory.v1"]).await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;

    let l: ListWorkspacesResponse = c.get(&alice, "/v1/workspaces").await.json().await.unwrap();
    assert!(l.direct.is_empty());
    for (method, path) in [
        (reqwest::Method::GET, "/v1/dms/requests".to_owned()),
        (reqwest::Method::GET, "/v1/account/dm-settings".to_owned()),
        (reqwest::Method::PUT, "/v1/account/dm-settings".to_owned()),
        (reqwest::Method::POST, format!("/v1/dms/{dm}/accept")),
        (reqwest::Method::POST, format!("/v1/dms/{dm}/ignore")),
    ] {
        let r = c
            .http
            .request(method, c.url(&path))
            .bearer_auth(&alice)
            .json(&json!({ "from": "workspaces" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(error_code(r).await, "unknown_endpoint", "{path}");
    }
    let heard = frames_until_quiet(&mut old_device).await;
    assert!(heard.is_empty(), "no frame about it at all: {heard:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_can_accept_or_ignore_your_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    c.carol_joins_a().await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    let theirs = c.dm(&bob, &[c.s.carol]).await;

    for how in ["accept", "ignore"] {
        assert_eq!(
            c.answer(&bob, dm, how).await,
            StatusCode::NOT_FOUND,
            "the sender"
        );
        assert_eq!(
            c.answer(&carol, dm, how).await,
            StatusCode::NOT_FOUND,
            "outsider"
        );
        assert_eq!(
            c.answer(&alice, theirs, how).await,
            StatusCode::NOT_FOUND,
            "someone else's conversation"
        );
        assert_eq!(
            c.answer(&carol, theirs, how).await,
            StatusCode::NOT_FOUND,
            "an accepted one"
        );
        assert_eq!(
            c.answer(&alice, ChannelId::new(), how).await,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        c.request_ids(&alice).await,
        vec![dm],
        "still waiting on alice"
    );
    let r = c
        .as_app(reqwest::Method::POST, &alice, "/v1/dms/not-an-id/accept")
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error());
}

#[sqlx::test(migrations = "./migrations")]
async fn writing_to_them_yourself_accepts_their_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    assert_eq!(c.dm(&alice, &[c.s.bob]).await, dm, "the same conversation");
    assert_eq!(c.directs(&alice).await, vec![dm]);
    assert!(c.requests(&alice).await.requests.is_empty());
    c.said(&alice, dm, "hi bob").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn changing_your_choice_moves_no_conversation(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    c.said(&bob, dm, "hi alice").await;
    c.set_dm_from(&alice, "workspaces").await;
    assert_eq!(c.request_ids(&alice).await, vec![dm], "still waiting");
    assert!(c.directs(&alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn your_choice_is_yours_and_must_be_one_the_server_knows(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "existing").await;
    assert_eq!(
        c.dm_from(&bob).await,
        DmFrom::Workspaces,
        "bob's is his own"
    );
    for bad in [
        json!({ "from": "mutuals" }),
        json!({}),
        json!({ "from": 3 }),
    ] {
        let r = c
            .as_app(reqwest::Method::PUT, &alice, "/v1/account/dm-settings")
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(c.dm_from(&alice).await, DmFrom::Existing);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_group_request_shows_you_to_its_strangers_only_once_you_accept(pool: PgPool) {
    // Bob shares a workspace with each of alice and carol; they share nothing.
    let c = Ctx::new(pool).await;
    add_member(&c.pool, c.s.ws_b, c.s.bob, "member").await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.set_dm_from(&alice, "requests").await;
    let group = c.dm(&bob, &[c.s.alice, c.s.carol]).await;
    c.said(&bob, group, "meet carol").await;

    assert_eq!(
        c.get(&carol, &format!("/v1/users/{}/profile", c.s.alice))
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "a stranger doesn't see alice while she decides"
    );
    assert_eq!(
        c.get(&alice, &format!("/v1/users/{}/profile", c.s.carol))
            .await
            .status(),
        StatusCode::OK,
        "alice sees who is in it, to decide"
    );
    assert_eq!(
        c.answer(&alice, group, "accept").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.get(&carol, &format!("/v1/users/{}/profile", c.s.alice))
            .await
            .status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_sent_again_tells_whoever_it_waits_on_again(pool: PgPool) {
    // A replay is published again in case the first attempt never was (chat::send), so
    // the request list must hear of it again too.
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.set_dm_from(&alice, "requests").await;
    let mut device = c.gateway_with(&alice, DEVICE).await;
    let dm = c.dm(&bob, &[c.s.alice]).await;
    let body = json!({ "client_message_id": ClientMessageId::new(), "body": "hi" });
    c.post(&bob, dm, body.clone()).await;
    requests_changed(&mut device).await;
    c.post(&bob, dm, body).await;
    requests_changed(&mut device).await;
}
