//! Server-side search from the client (M1 slice 8): find messages beyond the cache, and
//! bring one into view by loading history back to it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ConnectionState, Revealed, SearchScope};
use yapp_domain::{ChannelId, ClientMessageId, MessageBody, UserId};
use yapp_protocol::http::SearchResponse;
use yapp_server::testing::{add_member, insert_channel, insert_workspace};

const T: Duration = Duration::from_secs(5);

async fn post(env: &Env, author: UserId, text: &str) {
    post_in(env, env.s.a_general, author, text).await;
}

async fn post_in(env: &Env, channel: ChannelId, author: UserId, text: &str) {
    yapp_server::messaging::post_message(
        &env.pool,
        author,
        channel,
        ClientMessageId::new(),
        MessageBody::parse(text).unwrap(),
    )
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_old_message_is_found_and_brought_into_view(pool: PgPool) {
    let env = Env::new(pool).await;
    post(&env, env.s.alice, "the treasure map is under the stairs").await;
    for i in 0..150 {
        post(&env, env.s.alice, &format!("filler {i}")).await;
    }
    let bob = env.client("bob").await;
    let online = || async { bob.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    let ch = env.s.a_general;

    assert!(bob.search("treasure", 10).unwrap().is_empty(), "not cached");
    let page = bob
        .search_messages("treas map", SearchScope::default(), None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    let hit = &page.messages[0];
    assert_eq!(hit.body, "the treasure map is under the stairs");

    let Revealed::Here(local) = bob.reveal(ch, hit.id, hit.seq.unwrap()).await.unwrap() else {
        panic!("loaded back to it");
    };
    let view = bob.open_channel(ch).unwrap();
    let ix = view
        .position_of(local)
        .unwrap()
        .expect("in the channel view");
    assert_eq!(ix, 0, "the oldest message, with all after it");
    assert_eq!(view.len(), 151, "no gap between it and the newest");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn search_can_be_narrowed_to_a_channel(pool: PgPool) {
    let env = Env::new(pool).await;
    post(&env, env.s.alice, "picnic on sunday").await;
    let alice = env.client("alice").await;
    let online = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    let elsewhere = SearchScope {
        channel: Some(env.s.a_private),
        ..Default::default()
    };
    let page = alice
        .search_messages("picnic", elsewhere, None)
        .await
        .unwrap();
    assert!(page.messages.is_empty());
    let here = SearchScope {
        channel: Some(env.s.a_general),
        ..Default::default()
    };
    let page = alice.search_messages("picnic", here, None).await.unwrap();
    assert_eq!(page.messages.len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn from_and_in_narrow_both_searches(pool: PgPool) {
    let env = Env::new(pool).await;
    post(&env, env.s.alice, "release notes from alice").await;
    post(&env, env.s.bob, "release notes from bob").await;
    let bob = env.client("bob").await;
    let cached = || async { bob.search("release", 10).unwrap().len() == 2 };
    assert!(eventually(T, cached).await);

    let author_of = |local: i64| {
        let view = bob.open_channel(env.s.a_general).unwrap();
        let ix = view.position_of(local).unwrap().unwrap();
        view.rows(ix..ix + 1).unwrap()[0].author.id
    };
    let hits = bob.search("release from:@Alice", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(author_of(hits[0].local_id), env.s.alice);
    assert_eq!(bob.search("release in:#general", 10).unwrap().len(), 2);
    assert!(bob.search("release in:nowhere", 10).unwrap().is_empty());
    assert!(bob.search("release from:nobody", 10).unwrap().is_empty());
    let only_filter = bob.search("from:alice", 10).unwrap();
    assert_eq!(only_filter.len(), 1, "a filter alone lists what matches");
    assert!(only_filter[0].snippet.contains("from alice"));
    let short = bob.search("no from:bob", 10).unwrap();
    assert_eq!(short.len(), 1, "short words match inside the text");
    assert!(bob.search("no", 10).unwrap().is_empty(), "but not alone");

    let page = bob
        .search_messages("release from:alice", SearchScope::default(), None)
        .await
        .unwrap();
    let bodies: Vec<_> = page.messages.iter().map(|m| m.body.as_str()).collect();
    assert_eq!(bodies, ["release notes from alice"]);
    let page = bob
        .search_messages("release in:general", SearchScope::default(), None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    let page = bob
        .search_messages("release in:nowhere", SearchScope::default(), None)
        .await
        .unwrap();
    assert!(page.messages.is_empty());
}

fn bodies(page: &SearchResponse) -> Vec<&str> {
    page.messages.iter().map(|m| m.body.as_str()).collect()
}

/// `in:general` with a #general in several workspaces means them all.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn in_a_name_several_workspaces_have_searches_them_all(pool: PgPool) {
    let env = Env::new(pool).await;
    add_member(&env.pool, env.s.ws_b, env.s.bob, "member").await;
    post_in(&env, env.s.a_general, env.s.alice, "plan one").await;
    post_in(&env, env.s.b_general, env.s.carol, "plan two").await;
    post_in(&env, env.s.a_general, env.s.alice, "plan three").await;
    let bob = env.client("bob").await;
    assert!(eventually(T, || async { bob.workspaces().unwrap().len() == 2 }).await);
    let search = |query: &'static str, scope| bob.search_messages(query, scope, None);

    let page = search("plan in:general", SearchScope::default())
        .await
        .unwrap();
    assert_eq!(bodies(&page), ["plan three", "plan two", "plan one"]);
    let in_b = SearchScope {
        workspace: Some(env.s.ws_b),
        ..Default::default()
    };
    let page = search("plan in:general", in_b).await.unwrap();
    assert_eq!(bodies(&page), ["plan two"], "unless one is chosen");

    let before = Some(page.messages[0].id);
    let page = bob
        .search_messages("plan in:general", SearchScope::default(), before)
        .await
        .unwrap();
    assert_eq!(bodies(&page), ["plan one"], "paging back goes on in both");
}

/// More workspaces with a #general than one search may ask one by one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn in_a_name_very_many_workspaces_have_still_searches_them_all(pool: PgPool) {
    let env = Env::new(pool).await;
    let mut named = vec![env.s.a_general];
    for i in 0..7 {
        let ws = insert_workspace(&env.pool, &format!("ws {i}")).await;
        add_member(&env.pool, ws, env.s.bob, "owner").await;
        named.push(insert_channel(&env.pool, ws, "general", "public").await);
        let other = insert_channel(&env.pool, ws, "other", "public").await;
        post_in(&env, other, env.s.bob, "plan elsewhere").await;
    }
    for channel in &named {
        post_in(&env, *channel, env.s.bob, "plan here").await;
    }
    let bob = env.client("bob").await;
    assert!(eventually(T, || async { bob.workspaces().unwrap().len() == 8 }).await);
    let page = bob
        .search_messages("plan in:general", SearchScope::default(), None)
        .await
        .unwrap();
    assert_eq!(bodies(&page), ["plan here"; 8]);
    assert!(!page.has_more);
}

/// Someone whose messages this device never held isn't in its cache, but the app can
/// know them from the list of people.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn from_someone_this_device_never_saw_asks_with_their_id(pool: PgPool) {
    let env = Env::new(pool).await;
    add_member(&env.pool, env.s.ws_b, env.s.bob, "member").await;
    post_in(&env, env.s.b_general, env.s.carol, "treasure map").await;
    for i in 0..150 {
        post_in(&env, env.s.b_general, env.s.bob, &format!("filler {i}")).await;
    }
    let bob = env.client("bob").await;
    let online = || async { bob.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    let people = bob.people().await.unwrap();
    let carol = people.iter().find(|p| p.username == "carol").unwrap();
    let from_carol = SearchScope {
        author: Some(carol.id),
        ..Default::default()
    };
    let page = bob
        .search_messages("treasure from:carol", from_carol, None)
        .await
        .unwrap();
    assert_eq!(bodies(&page), ["treasure map"]);
}
