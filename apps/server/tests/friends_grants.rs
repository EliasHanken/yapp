//! What friendship grants (docs/plans/2026-12-20-friends.md, slice 1c): friends see each
//! other's profile and presence and reach each other in conversations, with no workspace
//! in common, and "Who can message me" always lets them in. A block ends all of it at
//! once; ending a friendship ends it too, unless the two still share something.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, DmFrom, Status, UserId};
use yapp_protocol::dm_requests::DmSettingsDto;
use yapp_protocol::gateway::{ClientFrame, Hello, PresenceEntry, ServerFrame};
use yapp_protocol::http::{ListPeopleResponse, OpenDirectResponse, ProfileDto};
use yapp_server::auth::hash_password;

const FEATURES: &str = "friends.v1, dm_requests.v1";
const EXTRAS: &str = "profile_extras.v1";
const QUIET: Duration = Duration::from_millis(400);
const WAIT: Duration = Duration::from_secs(2);

impl Ctx {
    fn as_app(&self, method: Method, token: &str, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .header("yapp-features", FEATURES)
    }

    /// `a` asks `b` by name and `b` accepts, over the API.
    async fn befriend(&self, a: &str, b: &str, b_name: &str, a_id: UserId) {
        let r = self
            .as_app(Method::POST, a, "/v1/friends/requests")
            .json(&json!({ "username": b_name }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let path = format!("/v1/friends/requests/{a_id}/accept");
        let r = self.as_app(Method::POST, b, &path).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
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

    async fn unfriend(&self, token: &str, other: UserId) -> StatusCode {
        let path = format!("/v1/friends/{other}");
        self.as_app(Method::DELETE, token, &path)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn block(&self, token: &str, user: UserId) -> StatusCode {
        self.http
            .put(self.url(&format!("/v1/account/blocks/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn unblock(&self, token: &str, user: UserId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/account/blocks/{user}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    /// A block, as stored: for setting up, not for what blocking does.
    async fn blocked_already(&self, blocker: UserId, blocked: UserId) {
        sqlx::query("INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2)")
            .bind(blocker.as_uuid())
            .bind(blocked.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn friendships(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM friendships")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Change your profile with `profile_extras.v1`; it must work.
    async fn change_profile(&self, token: &str, body: Value) {
        let r = self
            .http
            .patch(self.url("/v1/account/profile"))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{body}");
    }

    async fn profile_with_extras(&self, token: &str, user: UserId) -> ProfileDto {
        let r = self
            .http
            .get(self.url(&format!("/v1/users/{user}/profile")))
            .bearer_auth(token)
            .header("yapp-features", EXTRAS)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn profile_status(&self, token: &str, user: UserId) -> StatusCode {
        self.get(token, &format!("/v1/users/{user}/profile"))
            .await
            .status()
    }

    /// The people `token`'s person may start a conversation with, as an app without
    /// `friends.v1` asks.
    async fn people(&self, token: &str) -> Vec<UserId> {
        let r = self.get(token, "/v1/people").await;
        assert_eq!(r.status(), StatusCode::OK);
        let list: ListPeopleResponse = r.json().await.unwrap();
        list.people.into_iter().map(|u| u.id).collect()
    }

    async fn open_dm(&self, token: &str, users: &[UserId]) -> reqwest::Response {
        self.as_app(Method::POST, token, "/v1/dms")
            .json(&json!({ "user_ids": users }))
            .send()
            .await
            .unwrap()
    }

    async fn set_dm_from(&self, token: &str, from: &str) {
        let r = self
            .as_app(Method::PUT, token, "/v1/account/dm-settings")
            .json(&json!({ "from": from }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "{from}");
        let set: DmSettingsDto = r.json().await.unwrap();
        assert_eq!(set.from.as_str(), from);
    }

    async fn set_presence(&self, token: &str, presence: &str) {
        let r = self
            .http
            .put(self.url("/v1/account/presence"))
            .bearer_auth(token)
            .json(&json!({ "presence": presence }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// Someone new who can sign in, and their token.
    async fn person(&self, name: &str) -> (UserId, String) {
        let id = yapp_server::testing::insert_user(
            &self.pool,
            name,
            &hash_password(support::PW).unwrap(),
        )
        .await;
        (id, self.login(name).await)
    }

    /// A presence connection for `token`, and the snapshot it starts with.
    async fn watch(&self, token: &str) -> (Ws, Vec<PresenceEntry>) {
        self.watch_with(token, &["resume.v1", "presence.v1"]).await
    }

    /// [`Ctx::watch`], naming `features`.
    async fn watch_with(&self, token: &str, features: &[&str]) -> (Ws, Vec<PresenceEntry>) {
        let url = format!("ws://{}/v1/gateway", self.srv.addr);
        let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        let hello = ClientFrame::Hello(Hello {
            protocol: 1,
            token: token.into(),
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            resume: Default::default(),
            revisions: Default::default(),
        });
        ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
        assert!(matches!(
            next_frame(&mut ws, WAIT).await,
            Some(ServerFrame::Ready(_))
        ));
        match next_frame(&mut ws, WAIT).await {
            Some(ServerFrame::PresenceSnapshot { statuses }) => (ws, statuses),
            other => panic!("expected presence.snapshot, got {other:?}"),
        }
    }
}

async fn next_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

/// The presence updates that come until it goes quiet, as (whose, status).
async fn updates(ws: &mut Ws) -> Vec<(UserId, Status)> {
    let mut seen = Vec::new();
    while let Some(frame) = next_frame(ws, QUIET).await {
        if let ServerFrame::PresenceUpdated(e) = frame {
            seen.push((e.user_id, e.status));
        }
    }
    seen
}

fn shows(snapshot: &[PresenceEntry], user: UserId) -> Option<Status> {
    snapshot
        .iter()
        .find(|e| e.user_id == user)
        .map(|e| e.status)
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_see_presence_and_profiles_without_a_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let (mut alices, _) = c.watch(&alice).await;
    let (mut carols, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), None, "strangers see nothing");
    assert_eq!(
        c.profile_status(&carol, c.s.alice).await,
        StatusCode::NOT_FOUND
    );
    updates(&mut alices).await;

    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    // Accepting shows each the other at once: nothing else would until a change.
    assert_eq!(updates(&mut carols).await, [(c.s.alice, Status::Online)]);
    assert_eq!(updates(&mut alices).await, [(c.s.carol, Status::Online)]);
    assert_eq!(c.profile_status(&carol, c.s.alice).await, StatusCode::OK);
    assert_eq!(c.profile_status(&alice, c.s.carol).await, StatusCode::OK);

    c.set_presence(&alice, "do_not_disturb").await;
    assert_eq!(
        updates(&mut carols).await,
        [(c.s.alice, Status::DoNotDisturb)]
    );
    let (_, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), Some(Status::DoNotDisturb));

    // A new name reaches friends too.
    let r = c
        .http
        .patch(c.url("/v1/account/profile"))
        .bearer_auth(&alice)
        .json(&json!({ "display_name": "Alice A." }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let renamed = loop {
        match next_frame(&mut carols, WAIT).await {
            Some(ServerFrame::UserUpdated { user }) => break user,
            Some(_) => continue,
            None => panic!("no user.updated for a friend"),
        }
    };
    assert_eq!(renamed.display_name, "Alice A.");
}

#[sqlx::test(migrations = "./migrations")]
async fn invisible_hides_you_from_friends_too(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.set_presence(&alice, "invisible").await;
    let (_alices, _) = c.watch(&alice).await;
    let (mut carols, _) = c.watch(&carol).await;
    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    assert_eq!(
        updates(&mut carols).await,
        [],
        "invisible shows as offline: nothing"
    );
    let (_, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn removing_a_friend_sends_offline_and_ends_the_grants(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    c.befriend(&alice, &bob, "bob", c.s.alice).await;
    let (mut alices, _) = c.watch(&alice).await;
    let (mut bobs, _) = c.watch(&bob).await;
    let (mut carols, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), Some(Status::Online));
    assert_eq!(c.people(&carol).await, [c.s.alice]);
    updates(&mut alices).await;
    updates(&mut bobs).await;

    assert_eq!(c.unfriend(&alice, c.s.carol).await, StatusCode::NO_CONTENT);
    assert_eq!(updates(&mut carols).await, [(c.s.alice, Status::Offline)]);
    assert_eq!(updates(&mut alices).await, [(c.s.carol, Status::Offline)]);
    assert_eq!(
        c.profile_status(&carol, c.s.alice).await,
        StatusCode::NOT_FOUND
    );
    assert!(c.people(&carol).await.is_empty());
    let r = c.open_dm(&carol, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    c.set_presence(&alice, "do_not_disturb").await;
    assert_eq!(updates(&mut carols).await, [], "nothing after it ends");
    assert_eq!(
        updates(&mut bobs).await,
        [(c.s.alice, Status::DoNotDisturb)]
    );

    // Bob still shares a workspace with her: he keeps seeing her.
    assert_eq!(c.unfriend(&bob, c.s.alice).await, StatusCode::NO_CONTENT);
    assert_eq!(updates(&mut bobs).await, []);
    assert_eq!(c.profile_status(&bob, c.s.alice).await, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_friend_you_share_nothing_with_can_be_blocked_which_ends_it_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    let (mut alices, _) = c.watch(&alice).await;
    let (mut carols, _) = c.watch(&carol).await;
    updates(&mut alices).await;

    assert_eq!(c.block(&carol, c.s.alice).await, StatusCode::NO_CONTENT);
    assert_eq!(
        updates(&mut carols).await,
        [(c.s.alice, Status::Offline)],
        "once"
    );
    assert_eq!(updates(&mut alices).await, [(c.s.carol, Status::Offline)]);
    assert_eq!(c.friendships().await, 0);
    c.set_presence(&alice, "do_not_disturb").await;
    assert_eq!(updates(&mut carols).await, []);
    let r = c.open_dm(&alice, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Unblocking restores nothing, and needs no grant.
    let r = c
        .http
        .delete(c.url(&format!("/v1/account/blocks/{}", c.s.alice)))
        .bearer_auth(&carol)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(updates(&mut carols).await, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_hides_a_friend_even_where_a_row_is_left(pool: PgPool) {
    // A friendship and a block can't both stand; if one ever did, the block wins.
    let c = Ctx::new(pool).await;
    let carol = c.login("carol").await;
    c.friends_already(c.s.alice, c.s.carol).await;
    c.blocked_already(c.s.alice, c.s.carol).await;
    let alice = c.login("alice").await;
    let (_alices, _) = c.watch(&alice).await;
    let (_, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), None);
    assert!(c.people(&carol).await.is_empty());
    let r = c.open_dm(&carol, &[c.s.alice]).await;
    assert_ne!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_are_in_the_people_picker_even_for_an_app_without_friends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    assert_eq!(c.people(&alice).await, [c.s.bob]);
    c.friends_already(c.s.alice, c.s.carol).await;
    c.friends_already(c.s.alice, c.s.bob).await;
    assert_eq!(
        c.people(&alice).await,
        [c.s.bob, c.s.carol],
        "once each, by name"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_reach_each_other_in_conversations_without_a_workspace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let r = c.open_dm(&alice, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    c.friends_already(c.s.alice, c.s.carol).await;
    let r = c.open_dm(&alice, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::OK);
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let r = c.open_dm(&carol, &[c.s.alice]).await;
    assert_eq!(r.json::<OpenDirectResponse>().await.unwrap().direct.id, dm);
    // A group goes by whom the opener reaches: bob (a workspace) and carol (a friend).
    let r = c.open_dm(&alice, &[c.s.bob, c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::OK);
    // Carol reaches alice, not bob.
    let r = c.open_dm(&carol, &[c.s.alice, c.s.bob]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

/// How a new conversation reached its other member.
#[derive(Debug, PartialEq, Eq)]
enum Reached {
    Accepted,
    Pending,
    Closed,
    NotFound,
}

async fn reached(c: &Ctx, opener: &str, target: UserId) -> Reached {
    let r = c.open_dm(opener, &[target]).await;
    match r.status() {
        StatusCode::OK => {
            let dm: ChannelId = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
            let request: Option<String> = sqlx::query_scalar(
                "SELECT request FROM channel_members WHERE channel_id = $1 AND user_id = $2",
            )
            .bind(dm.as_uuid())
            .bind(target.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
            match request {
                None => Reached::Accepted,
                Some(_) => Reached::Pending,
            }
        }
        StatusCode::FORBIDDEN => {
            let body: Value = r.json().await.unwrap();
            assert_eq!(body["error"]["code"], "dm_closed");
            Reached::Closed
        }
        StatusCode::NOT_FOUND => Reached::NotFound,
        other => panic!("opening answered {other}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn who_can_message_me_lets_friends_and_talkers_in_and_friends_only_refuses_the_rest(
    pool: PgPool,
) {
    use Reached::*;
    let c = Ctx::new(pool).await;
    let ws = yapp_server::testing::insert_workspace(&c.pool, "Table").await;
    let (_, friend) = c.person("fred").await;
    let (talker_id, talker) = c.person("tess").await;
    let (wsonly_id, wsonly) = c.person("wes").await;
    let (_, stranger) = c.person("nat").await;
    let (xavier, _) = c.person("xavier").await;
    for u in [talker_id, wsonly_id, xavier] {
        yapp_server::testing::add_member(&c.pool, ws, u, "member").await;
    }
    let fred = sqlx::query_scalar::<_, uuid::Uuid>("SELECT id FROM users WHERE username = 'fred'")
        .fetch_one(&c.pool)
        .await
        .map(UserId::from_uuid)
        .unwrap();

    // The decision table, row by row: M's choice, then friend, talker, workspace only,
    // nothing in common.
    let table = [
        ("workspaces", [Accepted, Accepted, Accepted, NotFound]),
        ("requests", [Accepted, Accepted, Pending, NotFound]),
        ("existing", [Accepted, Accepted, Closed, NotFound]),
        ("friends", [Accepted, Accepted, Closed, NotFound]),
    ];
    for (from, expected) in table {
        let (m, m_token) = c.person(&format!("m-{from}")).await;
        yapp_server::testing::add_member(&c.pool, ws, m, "member").await;
        c.friends_already(fred, m).await;
        // Tess and M already talk: a group with xavier, made while M took anyone.
        let r = c.open_dm(&talker, &[m, xavier]).await;
        assert_eq!(r.status(), StatusCode::OK);
        c.set_dm_from(&m_token, from).await;
        let got = [
            reached(&c, &friend, m).await,
            reached(&c, &talker, m).await,
            reached(&c, &wsonly, m).await,
            reached(&c, &stranger, m).await,
        ];
        assert_eq!(got, expected, "{from}");
    }

    // The refusal under "friends" says so, by name.
    let m: UserId =
        sqlx::query_scalar::<_, uuid::Uuid>("SELECT id FROM users WHERE username = 'm-friends'")
            .fetch_one(&c.pool)
            .await
            .map(UserId::from_uuid)
            .unwrap();
    let (_, other) = c.person("olga").await;
    let olga: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE username = 'olga'")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    yapp_server::testing::add_member(&c.pool, ws, UserId::from_uuid(olga), "member").await;
    let r = c.open_dm(&other, &[m]).await;
    let body: Value = r.json().await.unwrap();
    assert_eq!(
        body["error"]["message"],
        "M-friends only takes messages from friends and people they already talk to"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_only_is_a_choice_the_server_keeps(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.set_dm_from(&alice, "friends").await;
    let r = c
        .as_app(Method::GET, &alice, "/v1/account/dm-settings")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.json::<DmSettingsDto>().await.unwrap().from,
        DmFrom::Friends
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_doesnt_stop_messaging_a_friend(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    assert_eq!(
        c.time_out(&alice, c.s.ws_a, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    // Alice is only reachable through the workspace bob is timed out in.
    let r = c.open_dm(&bob, &[c.s.alice]).await;
    assert_eq!(error_code(r).await, "timed_out");
    // A friend said yes to him directly: one with nothing in common, and alice once
    // she's one.
    c.friends_already(c.s.bob, c.s.carol).await;
    let r = c.open_dm(&bob, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::OK);
    c.friends_already(c.s.alice, c.s.bob).await;
    let r = c.open_dm(&bob, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn unblocking_doesnt_bring_back_a_friendship_left_under_a_block(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    // As if a block had once landed without ending the friendship.
    c.friends_already(c.s.alice, c.s.carol).await;
    c.blocked_already(c.s.alice, c.s.carol).await;
    assert_eq!(c.unblock(&alice, c.s.carol).await, StatusCode::NO_CONTENT);
    assert_eq!(c.friendships().await, 0);
    assert_eq!(
        c.profile_status(&carol, c.s.alice).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.open_dm(&carol, &[c.s.alice]).await.status(),
        StatusCode::NOT_FOUND
    );
    // Where they can reach each other otherwise, "friends only" doesn't count them.
    yapp_server::testing::add_member(&c.pool, c.s.ws_a, c.s.carol, "member").await;
    c.set_dm_from(&alice, "friends").await;
    assert_eq!(reached(&c, &carol, c.s.alice).await, Reached::Closed);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_name_stops_reaching_an_ex_friend(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    assert_eq!(c.unfriend(&carol, c.s.alice).await, StatusCode::NO_CONTENT);
    let (mut carols, _) = c.watch(&carol).await;
    c.change_profile(&alice, json!({ "display_name": "Alice A." }))
        .await;
    while let Some(frame) = next_frame(&mut carols, QUIET).await {
        assert!(
            !matches!(frame, ServerFrame::UserUpdated { .. }),
            "an ex-friend heard of it: {frame:?}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_friend_request_shows_its_sender_to_its_recipient_only(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let r = c
        .as_app(Method::POST, &carol, "/v1/friends/requests")
        .json(&json!({ "username": "alice" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.profile_status(&alice, c.s.carol).await, StatusCode::OK);
    assert_eq!(
        c.profile_status(&carol, c.s.alice).await,
        StatusCode::NOT_FOUND,
        "asking doesn't show you whom you asked"
    );
    // Nor does it grant what friendship does.
    let (_carols, _) = c.watch(&carol).await;
    let (_, snapshot) = c.watch(&alice).await;
    assert_eq!(shows(&snapshot, c.s.carol), None);
    assert_eq!(
        c.open_dm(&alice, &[c.s.carol]).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.open_dm(&carol, &[c.s.alice]).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_friend_sees_your_sentence_but_your_local_time_only_once_you_share_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.friends_already(c.s.alice, c.s.carol).await;
    let (_alices, _) = c.watch(&alice).await;
    let (mut carols, _) = c
        .watch_with(&carol, &["resume.v1", "presence.v1", EXTRAS])
        .await;
    c.change_profile(&alice, json!({ "status_text": "On a train" }))
        .await;
    let entry = loop {
        match next_frame(&mut carols, WAIT).await {
            Some(ServerFrame::PresenceUpdated(e)) if e.status_text.is_some() => break e,
            Some(_) => continue,
            None => panic!("the sentence didn't reach a friend"),
        }
    };
    assert_eq!(entry.user_id, c.s.alice);
    assert_eq!(entry.status_text.unwrap().text, "On a train");
    let seen = c.profile_with_extras(&carol, c.s.alice).await;
    assert_eq!(seen.status_text.unwrap().text, "On a train");
    assert_eq!(
        seen.utc_offset_minutes, None,
        "local time is off by default"
    );

    c.change_profile(
        &alice,
        json!({ "local_time": true, "utc_offset_minutes": 60 }),
    )
    .await;
    let seen = c.profile_with_extras(&carol, c.s.alice).await;
    assert_eq!(seen.utc_offset_minutes, Some(60));
}

#[sqlx::test(migrations = "./migrations")]
async fn unfriending_someone_you_talk_to_keeps_their_presence(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    c.befriend(&alice, &carol, "carol", c.s.alice).await;
    let r = c.open_dm(&alice, &[c.s.carol]).await;
    assert_eq!(r.status(), StatusCode::OK);
    let (_alices, _) = c.watch(&alice).await;
    let (mut carols, snapshot) = c.watch(&carol).await;
    assert_eq!(shows(&snapshot, c.s.alice), Some(Status::Online));

    assert_eq!(c.unfriend(&alice, c.s.carol).await, StatusCode::NO_CONTENT);
    assert_eq!(
        updates(&mut carols).await,
        [],
        "no offline: they still talk"
    );
    c.set_presence(&alice, "do_not_disturb").await;
    assert_eq!(
        updates(&mut carols).await,
        [(c.s.alice, Status::DoNotDisturb)]
    );
    assert_eq!(c.profile_status(&carol, c.s.alice).await, StatusCode::OK);
}

/// Moderation is a workspace's: a ban doesn't cut a friendship, only a block does
/// (an open product question; this keeps a change to it deliberate).
#[sqlx::test(migrations = "./migrations")]
async fn a_banned_friend_can_still_message_you_until_you_block_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    c.friends_already(c.s.alice, c.s.bob).await;
    let r = c
        .http
        .put(c.url(&format!("/v1/workspaces/{}/bans/{}", c.s.ws_a, c.s.bob)))
        .bearer_auth(&alice)
        .json(&json!({ "reason": "spam" }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "ban: {}", r.status());
    let r = c.open_dm(&bob, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::OK);

    assert_eq!(c.block(&alice, c.s.bob).await, StatusCode::NO_CONTENT);
    let r = c.open_dm(&bob, &[c.s.alice]).await;
    assert_ne!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_lockdown_doesnt_stop_messaging_a_friend(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    // Nina joined just now, so a lockdown makes her read-only.
    let (nina, nina_token) = c.joined("nina", c.s.ws_a, "member").await;
    assert!(c.lock_down(&alice, c.s.ws_a).await.status().is_success());
    let r = c.open_dm(&nina_token, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    c.friends_already(c.s.alice, nina).await;
    let r = c.open_dm(&nina_token, &[c.s.alice]).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn unblocking_someone_never_blocked_leaves_requests_alone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let r = c
        .as_app(Method::POST, &carol, "/v1/friends/requests")
        .json(&json!({ "username": "alice" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.unblock(&alice, c.s.carol).await, StatusCode::NO_CONTENT);
    let (state, withdrawn): (String, bool) =
        sqlx::query_as("SELECT state, withdrawn FROM friend_requests WHERE from_id = $1")
            .bind(c.s.carol.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!((state.as_str(), withdrawn), ("pending", false));
}
