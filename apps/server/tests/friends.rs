//! Friends (`friends.v1`, docs/plans/2026-12-20-friends.md, slice 1b): friend requests
//! by exact username, and the friends list. Nothing happens until the other person
//! accepts; a sender never learns that they were declined, blocked or held back; a block
//! ends a friendship and every request between the two; changes reach only the two
//! people's own devices. What friendship grants comes in slice 1c.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{
    FriendRequestId, FriendRequestsFrom, MAX_FRIENDS, MAX_INCOMING_FRIEND_REQUESTS,
    MAX_OUTGOING_FRIEND_REQUESTS, UserId,
};
use yapp_protocol::account::{AccountExportResponse, ExportDto};
use yapp_protocol::friends::{
    FriendRequestOutcome, FriendSettingsDto, FriendsResponse, SendFriendRequestResponse,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ErrorBody, ErrorCode, RateLimitKind};
use yapp_protocol::reports::ReportsResponse;
use yapp_server::app::Config;

const FEATURE: &str = "friends.v1";
/// A current app's connection: it speaks friends.
const DEVICE: &[&str] = &["resume.v1", FEATURE];

impl Ctx {
    /// A request as a current app sends it.
    fn as_app(&self, method: Method, token: &str, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .header("yapp-features", format!("{FEATURE}, account.v1"))
    }

    async fn send_to(&self, token: &str, body: Value) -> reqwest::Response {
        self.as_app(Method::POST, token, "/v1/friends/requests")
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn ask(&self, token: &str, username: &str) -> reqwest::Response {
        self.send_to(token, json!({ "username": username })).await
    }

    /// Ask `username`, expecting `outcome`.
    async fn asked(&self, token: &str, username: &str) -> FriendRequestOutcome {
        let r = self.ask(token, username).await;
        assert_eq!(r.status(), StatusCode::OK, "asking {username}");
        r.json::<SendFriendRequestResponse>().await.unwrap().outcome
    }

    async fn friends(&self, token: &str) -> FriendsResponse {
        let r = self
            .as_app(Method::GET, token, "/v1/friends")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn friend_ids(&self, token: &str) -> Vec<UserId> {
        let list = self.friends(token).await;
        list.friends.iter().map(|f| f.user.id).collect()
    }

    async fn incoming_ids(&self, token: &str) -> Vec<UserId> {
        let list = self.friends(token).await;
        list.incoming.iter().map(|r| r.user.id).collect()
    }

    /// The names `token`'s person asked for, newest first.
    async fn outgoing_names(&self, token: &str) -> Vec<String> {
        let list = self.friends(token).await;
        list.outgoing.into_iter().map(|r| r.username).collect()
    }

    async fn act(&self, token: &str, method: Method, path: &str) -> reqwest::Response {
        self.as_app(method, token, path).send().await.unwrap()
    }

    async fn answer(&self, token: &str, from: UserId, how: &str) -> StatusCode {
        let path = format!("/v1/friends/requests/{from}/{how}");
        self.act(token, Method::POST, &path).await.status()
    }

    /// The id of `from`'s request to `to`, or a fresh one if there's none.
    async fn request_id(&self, from: UserId, to: UserId) -> FriendRequestId {
        let id: Option<uuid::Uuid> =
            sqlx::query_scalar("SELECT id FROM friend_requests WHERE from_id = $1 AND to_id = $2")
                .bind(from.as_uuid())
                .bind(to.as_uuid())
                .fetch_optional(&self.pool)
                .await
                .unwrap();
        id.map_or_else(FriendRequestId::new, FriendRequestId::from_uuid)
    }

    /// `token` cancels `from`'s request to `to`, by its id.
    async fn cancel(&self, token: &str, from: UserId, to: UserId) -> StatusCode {
        let id = self.request_id(from, to).await;
        let path = format!("/v1/friends/requests/{id}");
        self.act(token, Method::DELETE, &path).await.status()
    }

    async fn unfriend(&self, token: &str, other: UserId) -> StatusCode {
        let path = format!("/v1/friends/{other}");
        self.act(token, Method::DELETE, &path).await.status()
    }

    /// `a` asks `b` by name and `b` accepts.
    async fn befriend(&self, a: &str, a_id: UserId, b: &str, b_name: &str) {
        assert_eq!(self.asked(a, b_name).await, FriendRequestOutcome::Sent);
        assert_eq!(self.answer(b, a_id, "accept").await, StatusCode::NO_CONTENT);
    }

    async fn set_requests_from(&self, token: &str, from: &str) -> reqwest::Response {
        self.as_app(Method::PUT, token, "/v1/account/friend-settings")
            .json(&json!({ "requests_from": from }))
            .send()
            .await
            .unwrap()
    }

    async fn block(&self, token: &str, user: UserId, on: bool) {
        let method = if on { Method::PUT } else { Method::DELETE };
        let r = self
            .http
            .request(method, self.url(&format!("/v1/account/blocks/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn sql(&self, sql: &'static str, user: UserId) {
        sqlx::query(sql)
            .bind(user.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn count(&self, sql: &'static str, user: UserId) -> i64 {
        sqlx::query_scalar(sql)
            .bind(user.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// `n` people with unusable passwords, named `{prefix}-{i}`.
    async fn many_people(&self, prefix: &str, n: u32) -> Vec<UserId> {
        let ids: Vec<uuid::Uuid> = sqlx::query_scalar(
            "INSERT INTO users (id, username, display_name, password_hash) \
             SELECT gen_random_uuid(), $1 || '-' || i, $1 || ' ' || i, '!' \
             FROM generate_series(1, $2) i RETURNING id",
        )
        .bind(prefix)
        .bind(i32::try_from(n).unwrap())
        .fetch_all(&self.pool)
        .await
        .unwrap();
        ids.into_iter().map(UserId::from_uuid).collect()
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

/// How many `friends.changed` came until it went quiet.
async fn changes(ws: &mut Ws) -> usize {
    frames_until_quiet(ws)
        .await
        .iter()
        .filter(|f| matches!(f, ServerFrame::FriendsChanged))
        .count()
}

/// An error's whole body, to compare answers byte for byte.
async fn body_of(r: reqwest::Response) -> (StatusCode, Value) {
    (r.status(), r.json().await.unwrap())
}

#[sqlx::test(migrations = "./migrations")]
async fn you_can_add_someone_by_exact_username_and_they_accept(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    // Alice and carol share nothing; case doesn't matter.
    assert_eq!(c.asked(&alice, "CaRoL").await, FriendRequestOutcome::Sent);

    let mine = c.friends(&alice).await;
    assert!(mine.friends.is_empty() && mine.incoming.is_empty());
    assert_eq!(mine.outgoing.len(), 1);
    let sent = &mine.outgoing[0];
    assert_eq!(sent.username, "CaRoL", "the name as she asked for it");
    assert_eq!(
        (sent.user_id, &sent.user),
        (None, &None),
        "a request doesn't show a stranger's id, display name or picture"
    );

    let theirs = c.friends(&carol).await;
    assert_eq!(theirs.incoming.len(), 1);
    assert_eq!(theirs.incoming[0].user.id, c.s.alice);
    assert_eq!(theirs.incoming[0].user.display_name, "Alice");
    assert!(theirs.outgoing.is_empty() && theirs.friends.is_empty());
    // Whoever asks can be seen by the one they ask, so they can decide, block or report.
    let r = c
        .get(&carol, &format!("/v1/users/{}/profile", c.s.alice))
        .await;
    assert_eq!(r.status(), StatusCode::OK);

    assert_eq!(
        c.answer(&carol, c.s.alice, "accept").await,
        StatusCode::NO_CONTENT
    );
    for (token, other) in [(&alice, c.s.carol), (&carol, c.s.alice)] {
        let list = c.friends(token).await;
        assert_eq!(list.friends.len(), 1);
        assert_eq!(list.friends[0].user.id, other);
        assert!(list.incoming.is_empty() && list.outgoing.is_empty());
    }
    let r = c.ask(&alice, "carol").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "already_friends");

    // Either side ends it; then it's gone for both.
    assert_eq!(c.unfriend(&carol, c.s.alice).await, StatusCode::NO_CONTENT);
    assert!(c.friend_ids(&alice).await.is_empty());
    assert!(c.friend_ids(&carol).await.is_empty());
    assert_eq!(c.unfriend(&alice, c.s.carol).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_someone_who_asked_you_makes_you_friends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    assert_eq!(c.asked(&carol, "alice").await, FriendRequestOutcome::Sent);
    assert_eq!(
        c.asked(&alice, "carol").await,
        FriendRequestOutcome::Friends
    );
    assert_eq!(c.friend_ids(&alice).await, vec![c.s.carol]);
    assert_eq!(c.friend_ids(&carol).await, vec![c.s.alice]);
    assert!(c.friends(&carol).await.outgoing.is_empty());
    assert!(c.friends(&alice).await.incoming.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn no_name_a_bot_a_deleted_account_and_a_closed_setting_get_one_answer(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let refused = body_of(c.ask(&alice, "nobody-here").await).await;
    assert_eq!(refused.0, StatusCode::NOT_FOUND);
    let body: ErrorBody = serde_json::from_value(refused.1.clone()).unwrap();
    assert_eq!(body.error.code, ErrorCode::FriendRequestRefused);

    // A prefix is no name: no search, no list.
    assert_eq!(body_of(c.ask(&alice, "car").await).await, refused);
    assert_eq!(body_of(c.ask(&alice, "carol%").await).await, refused);

    let robot = yapp_server::testing::insert_user(&c.pool, "robot", "!").await;
    c.sql("UPDATE users SET kind = 'bot' WHERE id = $1", robot)
        .await;
    assert_eq!(body_of(c.ask(&alice, "robot").await).await, refused);

    let gone = yapp_server::testing::insert_user(&c.pool, "gone", "!").await;
    c.sql("UPDATE users SET deleted_at = now() WHERE id = $1", gone)
        .await;
    assert_eq!(body_of(c.ask(&alice, "gone").await).await, refused);

    // Carol takes requests from nobody: she can't be told apart from a name nobody has.
    let r = c.set_requests_from(&carol, "nobody").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(body_of(c.ask(&alice, "carol").await).await, refused);
    // Only from people in her workspaces: alice shares none.
    c.set_requests_from(&carol, "workspaces").await;
    assert_eq!(body_of(c.ask(&alice, "carol").await).await, refused);
    assert!(c.incoming_ids(&carol).await.is_empty());
    assert!(c.outgoing_names(&alice).await.is_empty());
    // Bob does share one with alice.
    c.set_requests_from(&bob, "workspaces").await;
    assert_eq!(c.asked(&alice, "bob").await, FriendRequestOutcome::Sent);

    // By id, only someone you can already see; anyone else isn't there.
    let r = c.send_to(&alice, json!({ "user_id": c.s.carol })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "not_found");
    let r = c.send_to(&alice, json!({ "user_id": UserId::new() })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "not_found");

    // Yourself, both, neither, or something else: the request is wrong.
    for body in [
        json!({ "username": "alice" }),
        json!({ "user_id": c.s.alice }),
        json!({ "username": "bob", "user_id": c.s.bob }),
        json!({}),
        json!({ "username": "bob", "note": "hi" }),
    ] {
        let r = c.send_to(&alice, body.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_or_a_decline_looks_like_sent_and_never_reaches_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    // Bob blocked alice. Her request looks like any other, and he never sees it.
    c.block(&bob, c.s.alice, true).await;
    assert_eq!(c.asked(&alice, "bob").await, FriendRequestOutcome::Sent);
    assert_eq!(c.outgoing_names(&alice).await, ["bob"]);
    assert!(c.incoming_ids(&bob).await.is_empty());
    assert_eq!(
        c.answer(&bob, c.s.alice, "accept").await,
        StatusCode::NOT_FOUND
    );

    // Carol's request is declined: her list doesn't change at all, and a resend is held.
    c.asked(&carol, "bob").await;
    let before = c.friends(&carol).await;
    assert_eq!(
        c.answer(&bob, c.s.carol, "decline").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(c.friends(&carol).await, before, "nothing tells her");
    assert!(c.incoming_ids(&bob).await.is_empty());
    assert_eq!(c.asked(&carol, "bob").await, FriendRequestOutcome::Sent);
    assert_eq!(c.friends(&carol).await, before);
    // Cancelling and asking again is held back too, for the rest of the cool-down.
    assert_eq!(
        c.cancel(&carol, c.s.carol, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert!(c.outgoing_names(&carol).await.is_empty());
    assert_eq!(c.asked(&carol, "bob").await, FriendRequestOutcome::Sent);
    assert_eq!(c.outgoing_names(&carol).await, ["bob"]);
    assert!(c.incoming_ids(&bob).await.is_empty(), "still cooling down");
    // Once 90 days have passed since the decline, it reaches him again.
    c.cancel(&carol, c.s.carol, c.s.bob).await;
    c.sql(
        "UPDATE friend_requests SET declined_at = now() - interval '91 days' WHERE to_id = $1",
        c.s.bob,
    )
    .await;
    c.asked(&carol, "bob").await;
    assert_eq!(c.incoming_ids(&bob).await, vec![c.s.carol]);

    // A setting that refuses is checked before the block: someone blocked gets the same
    // answer as anyone else the setting refuses.
    assert_eq!(
        c.cancel(&alice, c.s.alice, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    c.set_requests_from(&bob, "nobody").await;
    let r = c.ask(&alice, "bob").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "friend_request_refused");
}

/// A server whose friend request limit doesn't get in a long test's way.
fn roomy() -> Config {
    Config {
        friend_requests_per_user: (100, Duration::from_secs(3600)),
        ..Config::default()
    }
}

fn hash() -> String {
    yapp_server::auth::hash_password(PW).unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn sends_are_counted_before_the_lookup(pool: PgPool) {
    let config = Config {
        friend_requests_per_user: (3, Duration::from_secs(3600)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    for name in ["nope-1", "nope-2", "nope-3"] {
        assert_eq!(c.ask(&alice, name).await.status(), StatusCode::NOT_FOUND);
    }
    let r = c.ask(&alice, "carol").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().get("retry-after").is_some());
    let body: ErrorBody = r.json().await.unwrap();
    assert_eq!(body.error.limit, Some(RateLimitKind::FriendRequests));
    let carol = c.login("carol").await;
    assert!(c.incoming_ids(&carol).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn caps_on_requests_out_requests_in_and_friends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );

    // Alice has 100 requests waiting: the 101st is refused, hers to know.
    c.many_people("out", MAX_OUTGOING_FRIEND_REQUESTS).await;
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as) \
         SELECT gen_random_uuid(), $1, id, username FROM users WHERE username LIKE 'out-%'",
        c.s.alice,
    )
    .await;
    let r = c.ask(&alice, "carol").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "too_many_requests_out");
    // Expired ones don't count.
    c.sql(
        "UPDATE friend_requests SET sent_at = now() - interval '31 days' \
         WHERE from_id = $1 AND to_id IN (SELECT id FROM users WHERE username = 'out-1')",
        c.s.alice,
    )
    .await;
    assert_eq!(c.asked(&alice, "carol").await, FriendRequestOutcome::Sent);

    // Bob has 500 waiting on him: a new one is held back, and carol can't tell.
    c.many_people("in", MAX_INCOMING_FRIEND_REQUESTS).await;
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as) \
         SELECT gen_random_uuid(), id, $1, 'bob' FROM users WHERE username LIKE 'in-%'",
        c.s.bob,
    )
    .await;
    assert_eq!(c.asked(&carol, "bob").await, FriendRequestOutcome::Sent);
    assert_eq!(c.outgoing_names(&carol).await, ["bob"]);
    let incoming = c.incoming_ids(&bob).await;
    assert_eq!(incoming.len(), MAX_INCOMING_FRIEND_REQUESTS as usize);
    assert!(!incoming.contains(&c.s.carol));

    // Carol has 1,000 friends: she can't accept another, or ask anyone new (asking bob
    // again changes nothing, as ever), and someone she asked before can't accept hers.
    yapp_server::testing::insert_user(&c.pool, "dave", &hash()).await;
    let dave = c.login("dave").await;
    assert_eq!(c.asked(&carol, "dave").await, FriendRequestOutcome::Sent);
    let friends = c.many_people("friend", MAX_FRIENDS).await;
    sqlx::query(
        "INSERT INTO friendships (user_lo, user_hi) \
         SELECT least($1, f), greatest($1, f) FROM unnest($2::uuid[]) f",
    )
    .bind(c.s.carol.as_uuid())
    .bind(friends.iter().map(|f| f.as_uuid()).collect::<Vec<_>>())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c
        .act(
            &carol,
            Method::POST,
            &format!("/v1/friends/requests/{}/accept", c.s.alice),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "friends_full");
    assert_eq!(
        c.incoming_ids(&carol).await,
        vec![c.s.alice],
        "still waiting"
    );
    assert_eq!(c.asked(&carol, "bob").await, FriendRequestOutcome::Sent);
    let r = c.ask(&carol, "out-2").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "friends_full");
    let r = c
        .act(
            &dave,
            Method::POST,
            &format!("/v1/friends/requests/{}/accept", c.s.carol),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "friends_full");
}

#[sqlx::test(migrations = "./migrations")]
async fn cancel_and_resend_notifies_once_a_week(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let mut carols = c.gateway_with(&carol, DEVICE).await;
    let mut alices = c.gateway_with(&alice, DEVICE).await;

    c.asked(&alice, "carol").await;
    assert_eq!(changes(&mut carols).await, 1, "told of a new request");
    assert_eq!(
        changes(&mut alices).await,
        1,
        "her other devices hear of it"
    );
    assert_eq!(
        c.cancel(&alice, c.s.alice, c.s.carol).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(changes(&mut carols).await, 1, "it went from her list");
    assert!(c.incoming_ids(&carol).await.is_empty());

    // Asking again within the week comes back quietly: listed, but no buzz.
    c.asked(&alice, "carol").await;
    assert_eq!(changes(&mut carols).await, 0);
    assert_eq!(c.incoming_ids(&carol).await, vec![c.s.alice]);
    // Asking while it waits changes nothing for anyone.
    c.asked(&alice, "carol").await;
    assert_eq!(changes(&mut carols).await, 0);

    // A week after the last notification, she's told again.
    c.cancel(&alice, c.s.alice, c.s.carol).await;
    assert_eq!(changes(&mut carols).await, 1);
    c.sql(
        "UPDATE friend_requests SET notified_at = now() - interval '8 days' WHERE from_id = $1",
        c.s.alice,
    )
    .await;
    c.asked(&alice, "carol").await;
    assert_eq!(changes(&mut carols).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn blocking_ends_a_friendship_and_hides_requests(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.befriend(&alice, c.s.alice, &bob, "bob").await;
    let mut bobs = c.gateway_with(&bob, DEVICE).await;
    let mut alices = c.gateway_with(&alice, DEVICE).await;

    c.block(&alice, c.s.bob, true).await;
    assert!(c.friend_ids(&alice).await.is_empty());
    assert!(c.friend_ids(&bob).await.is_empty());
    assert_eq!(
        changes(&mut bobs).await,
        1,
        "his list lost her, as on removal"
    );
    assert_eq!(changes(&mut alices).await, 1);

    // While blocked, his requests are held back, and she can't ask him.
    assert_eq!(c.asked(&bob, "alice").await, FriendRequestOutcome::Sent);
    assert!(c.incoming_ids(&alice).await.is_empty());
    assert_eq!(changes(&mut alices).await, 0, "she isn't told");
    let r = c.ask(&alice, "bob").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        error_code(r).await,
        "you_blocked_them",
        "a code of its own: only this 403 says it's your block"
    );
    // Unblocking restores nothing.
    c.block(&alice, c.s.bob, false).await;
    assert!(c.friend_ids(&alice).await.is_empty());
    assert!(c.incoming_ids(&alice).await.is_empty());
    assert_eq!(c.outgoing_names(&bob).await, ["alice"], "still just sent");

    // Requests both ways when a block lands: hers to carol is withdrawn, carol's to her
    // hidden (carol still sees it as sent).
    c.asked(&carol, "alice").await;
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as) \
         SELECT gen_random_uuid(), $1, id, username FROM users WHERE username = 'carol'",
        c.s.alice,
    )
    .await;
    let mut carols = c.gateway_with(&carol, DEVICE).await;
    c.block(&alice, c.s.carol, true).await;
    assert!(c.incoming_ids(&alice).await.is_empty());
    assert!(c.outgoing_names(&alice).await.is_empty());
    assert!(c.incoming_ids(&carol).await.is_empty());
    assert_eq!(c.outgoing_names(&carol).await, ["alice"]);
    assert_eq!(
        changes(&mut carols).await,
        1,
        "alice's request left her list"
    );

    // Blocked by them: the friendship goes the same way.
    c.sql("DELETE FROM friend_requests WHERE from_id = $1", c.s.bob)
        .await;
    c.befriend(&alice, c.s.alice, &bob, "bob").await;
    c.block(&bob, c.s.alice, true).await;
    assert!(c.friend_ids(&alice).await.is_empty());
    assert!(c.friend_ids(&bob).await.is_empty());
    assert_eq!(c.asked(&alice, "bob").await, FriendRequestOutcome::Sent);
    assert!(c.incoming_ids(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn changes_reach_only_the_two_people(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mut alices = c.gateway_with(&alice, DEVICE).await;
    let mut bobs = c.gateway_with(&bob, DEVICE).await;
    let mut carols = c.gateway_with(&carol, DEVICE).await;
    // An older app of bob's hears none of it.
    let mut old = c.gateway_with(&bob, &["resume.v1"]).await;

    c.asked(&alice, "bob").await;
    assert_eq!(changes(&mut bobs).await, 1);
    assert_eq!(changes(&mut alices).await, 1);
    c.answer(&bob, c.s.alice, "accept").await;
    assert_eq!(changes(&mut bobs).await, 1);
    assert_eq!(changes(&mut alices).await, 1);
    c.unfriend(&alice, c.s.bob).await;
    assert_eq!(changes(&mut bobs).await, 1);
    assert_eq!(changes(&mut alices).await, 1);

    // A decline tells only whoever declined.
    c.asked(&alice, "bob").await;
    changes(&mut bobs).await;
    changes(&mut alices).await;
    c.answer(&bob, c.s.alice, "decline").await;
    assert_eq!(changes(&mut bobs).await, 1);
    assert_eq!(changes(&mut alices).await, 0, "never told she was declined");

    assert_eq!(changes(&mut carols).await, 0, "carol hears nothing of it");
    assert_eq!(changes(&mut old).await, 0);
}

impl Ctx {
    async fn wave(&self, token: &str, at: UserId) -> StatusCode {
        let path = format!("/v1/friends/{at}/wave");
        self.act(token, Method::POST, &path).await.status()
    }

    async fn show_as(&self, token: &str, presence: &str) {
        let r = self
            .as_app(Method::PUT, token, "/v1/account/presence")
            .json(&json!({ "presence": presence }))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{presence}");
    }
}

/// Who waved, until it went quiet.
async fn waves(ws: &mut Ws) -> Vec<UserId> {
    let frames = frames_until_quiet(ws).await;
    let waved = frames.iter().filter_map(|f| match f {
        ServerFrame::FriendWaved { from } => Some(*from),
        _ => None,
    });
    waved.collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_wave_reaches_a_friend_once_until_they_wave_back(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.befriend(&alice, c.s.alice, &bob, "bob").await;
    let mut alices = c.gateway_with(&alice, DEVICE).await;
    let mut bobs = c.gateway_with(&bob, DEVICE).await;
    let mut carols = c.gateway_with(&carol, DEVICE).await;

    assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NO_CONTENT);
    assert_eq!(waves(&mut bobs).await, [c.s.alice]);
    let path = format!("/v1/friends/{}/wave", c.s.bob);
    let (status, again) = body_of(c.act(&alice, Method::POST, &path).await).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(again["error"]["limit"], "waves", "its own: {again}");
    assert_eq!(waves(&mut bobs).await, [], "one at a time");
    assert_eq!(c.wave(&bob, c.s.alice).await, StatusCode::NO_CONTENT);
    assert_eq!(waves(&mut alices).await, [c.s.bob]);
    assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NO_CONTENT);

    // Only a friend; anyone else is as good as nobody.
    let mut answers = Vec::new();
    for whom in [c.s.bob, UserId::new()] {
        let path = format!("/v1/friends/{whom}/wave");
        answers.push(body_of(c.act(&carol, Method::POST, &path).await).await);
    }
    assert_eq!(answers[0].0, StatusCode::NOT_FOUND);
    assert_eq!(answers[0], answers[1]);
    c.block(&bob, c.s.alice, true).await;
    assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NOT_FOUND);
    assert_eq!(waves(&mut carols).await, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_wave_kept_back_looks_like_one_that_arrived(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.befriend(&alice, c.s.alice, &bob, "bob").await;
    // Bob isn't here at all.
    assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NO_CONTENT);
    assert_eq!(c.wave(&bob, c.s.alice).await, StatusCode::NO_CONTENT);
    let mut bobs = c.gateway_with(&bob, DEVICE).await;
    assert_eq!(waves(&mut bobs).await, [], "a wave is for now");
    for presence in ["do_not_disturb", "invisible"] {
        c.show_as(&bob, presence).await;
        assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NO_CONTENT);
        assert_eq!(waves(&mut bobs).await, [], "{presence}");
        assert_eq!(c.wave(&bob, c.s.alice).await, StatusCode::NO_CONTENT);
    }
    c.show_as(&bob, "online").await;
    assert_eq!(c.wave(&alice, c.s.bob).await, StatusCode::NO_CONTENT);
    assert_eq!(waves(&mut bobs).await, [c.s.alice]);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_sees_none_of_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let id = c.s.bob;
    for (method, path) in [
        (Method::GET, "/v1/friends".to_owned()),
        (Method::POST, "/v1/friends/requests".to_owned()),
        (Method::POST, format!("/v1/friends/requests/{id}/accept")),
        (Method::POST, format!("/v1/friends/requests/{id}/decline")),
        (Method::DELETE, format!("/v1/friends/requests/{id}")),
        (Method::DELETE, format!("/v1/friends/{id}")),
        (Method::GET, "/v1/account/friend-settings".to_owned()),
    ] {
        let r = c
            .http
            .request(method.clone(), c.url(&path))
            .bearer_auth(&alice)
            .json(&json!({ "username": "bob" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(error_code(r).await, "unknown_endpoint", "{method} {path}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_can_answer_or_cancel_your_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.asked(&alice, "bob").await;
    // Carol can't answer a request that isn't hers, and alice can't answer her own.
    for (token, from) in [(&carol, c.s.alice), (&alice, c.s.alice), (&alice, c.s.bob)] {
        for how in ["accept", "decline"] {
            assert_eq!(c.answer(token, from, how).await, StatusCode::NOT_FOUND);
        }
    }
    // Only alice cancels it.
    for token in [&carol, &bob] {
        let status = c.cancel(token, c.s.alice, c.s.bob).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert_eq!(c.incoming_ids(&bob).await, vec![c.s.alice]);
    assert_eq!(
        c.cancel(&alice, c.s.alice, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    assert!(c.incoming_ids(&bob).await.is_empty());
    // Declined is final: it can't be accepted later, nor declined twice.
    c.asked(&carol, "bob").await;
    assert_eq!(
        c.answer(&bob, c.s.carol, "decline").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.answer(&bob, c.s.carol, "accept").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.answer(&bob, c.s.carol, "decline").await,
        StatusCode::NOT_FOUND
    );
    let r = c
        .act(&bob, Method::POST, "/v1/friends/requests/not-an-id/accept")
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn reporting_a_request_sends_it_to_the_admins_and_declines_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.sql(
        "UPDATE users SET instance_admin = true WHERE id = $1",
        c.s.bob,
    )
    .await;
    let report = |from: UserId| json!({ "friend_request": { "user_id": from }, "reason": "harassment", "note": "again" });
    // Nothing to report until carol asks.
    let r = c.post_json(&alice, "/v1/reports", &report(c.s.carol)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    c.asked(&carol, "alice").await;
    let before = c.friends(&carol).await;
    let r = c.post_json(&alice, "/v1/reports", &report(c.s.carol)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(
        c.incoming_ids(&alice).await.is_empty(),
        "reporting declines it"
    );
    assert_eq!(c.friends(&carol).await, before, "carol isn't told");
    // Declined: it can't be reported twice or come back.
    let r = c.post_json(&alice, "/v1/reports", &report(c.s.carol)).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let r = c.get(&bob, "/v1/admin/reports").await;
    assert_eq!(r.status(), StatusCode::OK);
    let queue: ReportsResponse = r.json().await.unwrap();
    assert_eq!(queue.groups.len(), 1);
    let group = &queue.groups[0];
    assert_eq!(group.workspace_id, None);
    assert_eq!(group.target.as_ref().map(|t| t.id), Some(c.s.carol));
    assert_eq!(group.reports.len(), 1);
    let entry = &group.reports[0];
    assert_eq!(entry.reporter.as_ref().map(|r| r.id), Some(c.s.alice));
    assert_eq!(entry.note, "again");
    assert!(entry.friend_request_sent_at.is_some(), "who and when");

    // Only exactly one thing is reported at a time.
    let r = c
        .post_json(
            &alice,
            "/v1/reports",
            &json!({
                "friend_request": { "user_id": c.s.carol },
                "user": { "user_id": c.s.bob, "workspace_id": c.s.ws_a },
                "reason": "spam",
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_asks_can_be_blocked_and_then_cant_be_seen(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let profile = format!("/v1/users/{}/profile", c.s.carol);
    assert_eq!(
        c.get(&alice, &profile).await.status(),
        StatusCode::NOT_FOUND
    );
    c.asked(&carol, "alice").await;
    assert_eq!(c.get(&alice, &profile).await.status(), StatusCode::OK);
    // Seeing someone who asks is one way: carol still can't see alice.
    let back = format!("/v1/users/{}/profile", c.s.alice);
    assert_eq!(c.get(&carol, &back).await.status(), StatusCode::NOT_FOUND);

    c.block(&alice, c.s.carol, true).await;
    assert!(c.incoming_ids(&alice).await.is_empty());
    assert_eq!(c.outgoing_names(&carol).await, ["alice"]);
    assert_eq!(
        c.get(&alice, &profile).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_requests_leave_both_lists_and_the_sweep_forgets_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.asked(&alice, "carol").await;
    c.asked(&bob, "carol").await;
    c.answer(&carol, c.s.bob, "decline").await;
    c.sql(
        "UPDATE friend_requests SET sent_at = now() - interval '31 days', \
         declined_at = CASE WHEN state = 'declined' THEN now() - interval '31 days' END \
         WHERE to_id = $1",
        c.s.carol,
    )
    .await;
    assert!(c.incoming_ids(&carol).await.is_empty());
    assert!(c.outgoing_names(&alice).await.is_empty());
    assert!(c.outgoing_names(&bob).await.is_empty());
    let r = c
        .act(
            &carol,
            Method::POST,
            &format!("/v1/friends/requests/{}/accept", c.s.alice),
        )
        .await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "an expired request is gone"
    );

    // Not how many it took: the server's own first pass may only come now, and take them.
    yapp_server::friends::sweep(&c.pool).await.unwrap();
    let left = "SELECT count(*) FROM friend_requests WHERE to_id = $1";
    assert_eq!(
        c.count(left, c.s.carol).await,
        1,
        "alice's went; bob's decline is kept for the cool-down"
    );
    assert_eq!(c.asked(&bob, "carol").await, FriendRequestOutcome::Sent);
    assert!(
        c.incoming_ids(&carol).await.is_empty(),
        "still cooling down"
    );

    c.sql(
        "UPDATE friend_requests SET sent_at = now() - interval '31 days', \
         declined_at = now() - interval '91 days' WHERE to_id = $1",
        c.s.carol,
    )
    .await;
    yapp_server::friends::sweep(&c.pool).await.unwrap();
    assert_eq!(c.count(left, c.s.carol).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn your_setting_is_yours_and_must_be_one_the_server_knows(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .act(&alice, Method::GET, "/v1/account/friend-settings")
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let set: FriendSettingsDto = r.json().await.unwrap();
    assert_eq!(
        set.requests_from,
        FriendRequestsFrom::Everyone,
        "the default"
    );
    let r = c.set_requests_from(&alice, "workspaces").await;
    assert_eq!(r.status(), StatusCode::OK);
    let set: FriendSettingsDto = r.json().await.unwrap();
    assert_eq!(set.requests_from, FriendRequestsFrom::Workspaces);
    for bad in ["friends", "unknown", ""] {
        let r = c.set_requests_from(&alice, bad).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = c
        .act(&alice, Method::GET, "/v1/account/friend-settings")
        .await;
    let set: FriendSettingsDto = r.json().await.unwrap();
    assert_eq!(set.requests_from, FriendRequestsFrom::Workspaces);
    let bob = c.login("bob").await;
    let r = c
        .act(&bob, Method::GET, "/v1/account/friend-settings")
        .await;
    let set: FriendSettingsDto = r.json().await.unwrap();
    assert_eq!(set.requests_from, FriendRequestsFrom::Everyone, "bob's own");
}

// ---- export and deletion ----------------------------------------------------------------

type Zip = BTreeMap<String, Vec<u8>>;

fn unzip(bytes: &[u8]) -> Zip {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = Zip::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        out.insert(String::from_utf8_lossy(entry.name_raw()).into_owned(), data);
    }
    out
}

impl Ctx {
    /// Ask for an export and wait until it's ready.
    async fn exported(&self, token: &str) -> Zip {
        let r = self
            .as_app(Method::POST, token, "/v1/account/export")
            .json(&json!({ "password": PW }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let r = self
                .as_app(Method::GET, token, "/v1/account/export")
                .send()
                .await
                .unwrap();
            match r.json::<AccountExportResponse>().await.unwrap().export {
                Some(ExportDto::Ready { .. }) => break,
                Some(ExportDto::Building { .. }) => {}
                other => panic!("not building or ready: {other:?}"),
            }
            assert!(tokio::time::Instant::now() < deadline, "not ready in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let r = self
            .as_app(Method::GET, token, "/v1/account/export/download")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        unzip(&r.bytes().await.unwrap())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_holds_your_friends_and_requests_but_never_their_state(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        exports: yapp_server::account::export::ExportConfig {
            dir: dir.path().to_owned(),
            every: Duration::from_millis(50),
            sweep_every: Duration::from_millis(100),
            ..Default::default()
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let dave_id = yapp_server::testing::insert_user(&c.pool, "dave", &hash()).await;
    yapp_server::testing::insert_user(&c.pool, "erin", &hash()).await;
    let (dave, erin) = (c.login("dave").await, c.login("erin").await);
    c.befriend(&alice, c.s.alice, &bob, "bob").await;
    c.asked(&carol, "alice").await;
    c.asked(&dave, "alice").await;
    c.answer(&alice, dave_id, "decline").await;
    c.set_requests_from(&alice, "workspaces").await;
    // Alice's request to erin was held back (as when erin has blocked her): to alice it's
    // just "sent".
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as, state) \
         SELECT gen_random_uuid(), $1, id, username, 'hidden' FROM users WHERE username = 'erin'",
        c.s.alice,
    )
    .await;
    // Erin renames since: the export keeps the name alice asked for.
    c.sql(
        "UPDATE users SET username = 'erin-renamed' WHERE username = 'erin' AND id <> $1",
        c.s.alice,
    )
    .await;

    let zip = c.exported(&alice).await;
    let account: Value = serde_json::from_slice(zip.get("account.json").unwrap()).unwrap();
    let account = &account["account"];
    assert_eq!(account["friend_requests_from"], "workspaces");
    let friends = &account["friends"];
    assert_eq!(friends["friends"].as_array().unwrap().len(), 1);
    assert_eq!(friends["friends"][0]["username"], "bob");
    assert!(friends["friends"][0]["since"].is_string());
    assert_eq!(friends["incoming"].as_array().unwrap().len(), 1);
    assert_eq!(friends["incoming"][0]["username"], "carol");
    assert!(friends["incoming"][0]["sent_at"].is_string());
    assert_eq!(friends["declined"].as_array().unwrap().len(), 1);
    assert_eq!(friends["declined"][0]["username"], "dave");
    assert!(friends["declined"][0]["declined_at"].is_string());
    let outgoing = friends["outgoing"].as_array().unwrap();
    assert_eq!(outgoing.len(), 1);
    let sent = outgoing[0].as_object().unwrap();
    assert_eq!(sent["username"], "erin");
    let mut keys: Vec<&str> = sent.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["sent_at", "username"],
        "a date only, never its state"
    );
    assert!(!account.to_string().contains("hidden"));

    // Erin's export never lists what was held back from her.
    let zip = c.exported(&erin).await;
    let account: Value = serde_json::from_slice(zip.get("account.json").unwrap()).unwrap();
    assert_eq!(account["account"]["friends"]["incoming"], json!([]));
    assert!(!account.to_string().contains("alice"));
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_account_ends_its_friendships_and_requests(pool: PgPool) {
    let config = Config {
        account_every: Duration::from_millis(50),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    yapp_server::testing::insert_user(&c.pool, "dave", &hash()).await;
    let dave = c.login("dave").await;
    c.befriend(&bob, c.s.bob, &alice, "alice").await;
    c.asked(&bob, "carol").await;
    c.asked(&dave, "bob").await;
    c.set_requests_from(&bob, "nobody").await;
    let mut alices = c.gateway_with(&alice, DEVICE).await;
    let mut carols = c.gateway_with(&carol, DEVICE).await;
    let mut daves = c.gateway_with(&dave, DEVICE).await;

    let r = c
        .as_app(Method::POST, &bob, "/v1/account/delete")
        .json(&json!({ "password": PW, "username": "bob" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    c.sql(
        "UPDATE account_deletions SET requested_at = now() - interval '8 days' \
         WHERE user_id = $1",
        c.s.bob,
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while c
        .count(
            "SELECT count(*) FROM users WHERE id = $1 AND deleted_at IS NULL",
            c.s.bob,
        )
        .await
        > 0
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "not deleted in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (what, sql) in [
        (
            "friendships",
            "SELECT count(*) FROM friendships WHERE user_lo = $1 OR user_hi = $1",
        ),
        (
            "requests",
            "SELECT count(*) FROM friend_requests WHERE from_id = $1 OR to_id = $1",
        ),
        (
            "who can send requests",
            "SELECT count(*) FROM users WHERE id = $1 AND friend_requests_from <> 'everyone'",
        ),
    ] {
        assert_eq!(c.count(sql, c.s.bob).await, 0, "{what}");
    }
    assert!(c.friend_ids(&alice).await.is_empty());
    assert!(c.incoming_ids(&carol).await.is_empty());
    assert!(c.outgoing_names(&dave).await.is_empty());
    for (who, ws) in [
        ("alice", &mut alices),
        ("carol", &mut carols),
        ("dave", &mut daves),
    ] {
        let frames = frames_until_quiet(ws).await;
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, ServerFrame::FriendsChanged)),
            "{who} is told"
        );
    }
}

// ---- audit: answers that mustn't leak, and changes that race ----------------------------

impl Ctx {
    /// A transaction holding `users`' rows, as a change in flight would.
    async fn hold(&self, users: &[UserId]) -> sqlx::Transaction<'static, sqlx::Postgres> {
        let mut tx = self.pool.begin().await.unwrap();
        let ids: Vec<uuid::Uuid> = users.iter().map(|u| u.as_uuid()).collect();
        sqlx::query("SELECT 1 FROM users WHERE id = ANY($1) ORDER BY id FOR UPDATE")
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    }

    /// Whether some query waits on a row lock within three seconds.
    async fn someone_waits(&self) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if waiting > 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    async fn friendships(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM friendships")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn start_over(&self) {
        for sql in [
            "DELETE FROM friendships",
            "DELETE FROM friend_requests",
            "DELETE FROM user_blocks",
        ] {
            sqlx::query(sql).execute(&self.pool).await.unwrap();
        }
    }

    /// Someone new who can sign in, and their token.
    async fn person(&self, name: &str) -> (UserId, String) {
        let id = yapp_server::testing::insert_user(&self.pool, name, &hash()).await;
        (id, self.login(name).await)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn at_your_caps_a_closed_setting_still_looks_like_no_such_name(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let (dave, _) = c.person("dave").await;
    c.sql(
        "UPDATE users SET friend_requests_from = 'nobody' WHERE id = $1",
        dave,
    )
    .await;

    // Alice has 100 requests waiting.
    c.many_people("out", MAX_OUTGOING_FRIEND_REQUESTS).await;
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as) \
         SELECT gen_random_uuid(), $1, id, username FROM users WHERE username LIKE 'out-%'",
        c.s.alice,
    )
    .await;
    let missing = body_of(c.ask(&alice, "nobody-here").await).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(body_of(c.ask(&alice, "dave").await).await, missing);

    // Carol has 1,000 friends.
    let friends = c.many_people("friend", MAX_FRIENDS).await;
    sqlx::query(
        "INSERT INTO friendships (user_lo, user_hi) \
         SELECT least($1, f), greatest($1, f) FROM unnest($2::uuid[]) f",
    )
    .bind(c.s.carol.as_uuid())
    .bind(friends.iter().map(|f| f.as_uuid()).collect::<Vec<_>>())
    .execute(&c.pool)
    .await
    .unwrap();
    let missing = body_of(c.ask(&carol, "nobody-here").await).await;
    assert_eq!(body_of(c.ask(&carol, "dave").await).await, missing);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deletion_or_a_closed_setting_while_it_waits_stops_the_request(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let requests = "SELECT count(*) FROM friend_requests WHERE from_id = $1";

    // Carol's account is emptied while alice's request waits for her row.
    let hold = c.hold(&[c.s.carol]).await;
    let (r, ()) = tokio::join!(c.ask(&alice, "carol"), async {
        assert!(c.someone_waits().await, "the request waits for carol's row");
        let mut hold = hold;
        sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
            .bind(c.s.carol.as_uuid())
            .execute(&mut *hold)
            .await
            .unwrap();
        hold.commit().await.unwrap();
    });
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "friend_request_refused");
    assert_eq!(c.count(requests, c.s.alice).await, 0);

    // Bob closes his setting meanwhile.
    let hold = c.hold(&[c.s.bob]).await;
    let (r, ()) = tokio::join!(c.ask(&alice, "bob"), async {
        assert!(c.someone_waits().await, "the request waits for bob's row");
        let mut hold = hold;
        sqlx::query("UPDATE users SET friend_requests_from = 'nobody' WHERE id = $1")
            .bind(c.s.bob.as_uuid())
            .execute(&mut *hold)
            .await
            .unwrap();
        hold.commit().await.unwrap();
    });
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "friend_request_refused");
    assert_eq!(c.count(requests, c.s.alice).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_back_while_a_block_stands_doesnt_make_friends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.asked(&carol, "alice").await;
    // Carol's block landed, but its cleanup hasn't run yet.
    c.sql(
        "INSERT INTO user_blocks (blocker_id, blocked_id) \
         SELECT id, $1 FROM users WHERE username = 'carol'",
        c.s.alice,
    )
    .await;
    assert_eq!(c.asked(&alice, "carol").await, FriendRequestOutcome::Sent);
    assert_eq!(c.friendships().await, 0);
    assert!(c.friend_ids(&carol).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn crossing_requests_make_exactly_one_friendship(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    for _ in 0..10 {
        c.start_over().await;
        let (a, b) = tokio::join!(c.asked(&alice, "carol"), c.asked(&carol, "alice"));
        let mut outcomes = [a, b];
        outcomes.sort_by_key(|o| *o == FriendRequestOutcome::Sent);
        assert_eq!(
            outcomes,
            [FriendRequestOutcome::Friends, FriendRequestOutcome::Sent]
        );
        assert_eq!(c.friendships().await, 1);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn caps_hold_under_parallel_sends(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.many_people("out", MAX_OUTGOING_FRIEND_REQUESTS - 1).await;
    c.sql(
        "INSERT INTO friend_requests (id, from_id, to_id, asked_as) \
         SELECT gen_random_uuid(), $1, id, username FROM users WHERE username LIKE 'out-%'",
        c.s.alice,
    )
    .await;
    c.many_people("p", 5).await;
    let (cr, alice_ref) = (&c, &alice);
    let sends = (1..=5).map(|i| {
        let name = format!("p-{i}");
        let (c, alice) = (cr, alice_ref);
        async move { c.ask(alice, &name).await.status() }
    });
    let mut statuses = futures_util::future::join_all(sends).await;
    statuses.sort();
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT
        ]
    );
    let live = "SELECT count(*) FROM friend_requests WHERE from_id = $1 AND NOT withdrawn";
    assert_eq!(c.count(live, c.s.alice).await, 100);

    // Carol has 999 friends, and three requests she accepts at once: one fits.
    let friends = c.many_people("friend", MAX_FRIENDS - 1).await;
    sqlx::query(
        "INSERT INTO friendships (user_lo, user_hi) \
         SELECT least($1, f), greatest($1, f) FROM unnest($2::uuid[]) f",
    )
    .bind(c.s.carol.as_uuid())
    .bind(friends.iter().map(|f| f.as_uuid()).collect::<Vec<_>>())
    .execute(&c.pool)
    .await
    .unwrap();
    for name in ["q1", "q2", "q3"] {
        let (_, token) = c.person(name).await;
        c.asked(&token, "carol").await;
    }
    let ids = c.incoming_ids(&carol).await;
    assert_eq!(ids.len(), 3);
    let accepts = ids.iter().map(|id| c.accept_status(&carol, *id));
    let mut statuses = futures_util::future::join_all(accepts).await;
    statuses.sort();
    assert_eq!(
        statuses,
        [
            StatusCode::NO_CONTENT,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT
        ]
    );
    let theirs = "SELECT count(*) FROM friendships WHERE user_lo = $1 OR user_hi = $1";
    assert_eq!(c.count(theirs, c.s.carol).await, i64::from(MAX_FRIENDS));
}

impl Ctx {
    async fn accept_status(&self, token: &str, from: UserId) -> StatusCode {
        self.answer(token, from, "accept").await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn cancel_and_decline_wait_for_the_pair(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.asked(&alice, "bob").await;
    let hold = c.hold(&[c.s.alice, c.s.bob]).await;
    let (status, waited) = tokio::join!(c.cancel(&alice, c.s.alice, c.s.bob), async {
        let waited = c.someone_waits().await;
        hold.commit().await.unwrap();
        waited
    });
    assert!(
        waited,
        "a cancel waits for a change between the two in flight"
    );
    assert_eq!(status, StatusCode::NO_CONTENT);

    c.asked(&carol, "bob").await;
    let hold = c.hold(&[c.s.carol, c.s.bob]).await;
    let (status, waited) = tokio::join!(c.answer(&bob, c.s.carol, "decline"), async {
        let waited = c.someone_waits().await;
        hold.commit().await.unwrap();
        waited
    });
    assert!(waited, "a decline waits too");
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn accept_racing_a_cancel_is_one_or_the_other(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for _ in 0..10 {
        c.start_over().await;
        c.asked(&bob, "alice").await;
        let (accepted, cancelled) = tokio::join!(
            c.accept_status(&alice, c.s.bob),
            c.cancel(&bob, c.s.bob, c.s.alice)
        );
        let accepted = accepted == StatusCode::NO_CONTENT;
        let cancelled = cancelled == StatusCode::NO_CONTENT;
        assert!(
            accepted != cancelled,
            "accepted {accepted}, cancelled {cancelled}"
        );
        assert_eq!(c.friendships().await, i64::from(accepted));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn accept_racing_a_block_leaves_no_friendship(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for _ in 0..10 {
        c.start_over().await;
        c.asked(&bob, "alice").await;
        let block = c
            .http
            .put(c.url(&format!("/v1/account/blocks/{}", c.s.bob)))
            .bearer_auth(&alice)
            .send();
        let (_, blocked) = tokio::join!(c.accept_status(&alice, c.s.bob), block);
        assert_eq!(blocked.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(c.friendships().await, 0, "a block always ends it");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_rename_isnt_followed_by_whoever_asked(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.asked(&alice, "carol").await;
    c.sql(
        "UPDATE users SET username = 'carol-renamed' WHERE id = $1",
        c.s.carol,
    )
    .await;
    let list = c.friends(&alice).await;
    let sent = &list.outgoing[0];
    assert_eq!(sent.username, "carol");
    assert_eq!(
        sent.user_id, None,
        "nor her id, which would find the new name"
    );
    let raw = serde_json::to_string(&list).unwrap();
    assert!(!raw.contains("carol-renamed") && !raw.contains(&c.s.carol.to_string()));

    // Someone she could see anyway shows as they are now.
    c.asked(&alice, "bob").await;
    let bob = c
        .friends(&alice)
        .await
        .outgoing
        .into_iter()
        .find(|r| r.username == "bob")
        .unwrap();
    assert_eq!(bob.user_id, Some(c.s.bob));
}

#[sqlx::test(migrations = "./migrations")]
async fn answering_a_request_that_isnt_there_holds_no_ones_row(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let carol = c.login("carol").await;
    // Bob's row is busy; carol answers requests that don't exist, from bob and from
    // herself. Neither may wait on (and so hold up) anyone.
    let hold = c.hold(&[c.s.bob, c.s.carol]).await;
    for from in [c.s.bob, c.s.carol] {
        for how in ["accept", "decline"] {
            let answer = tokio::time::timeout(Duration::from_secs(2), c.answer(&carol, from, how));
            assert_eq!(answer.await.ok(), Some(StatusCode::NOT_FOUND), "{how}");
        }
    }
    hold.commit().await.unwrap();
}
