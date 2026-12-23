//! Forums from the app (forum slice 1b), against the real server: a post goes out with
//! its title and reaches the others live; a reply moves it up their lists; and a forum's
//! list fills from the server a page at a time.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::PostView;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, ClientMessageId, PostTitle};
use yapp_protocol::forum::ForumSort;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn titles(posts: &[PostView]) -> Vec<String> {
    posts.iter().filter_map(|p| p.title.clone()).collect()
}

fn listed(c: &ClientHandle, forum: ChannelId) -> Vec<String> {
    titles(&c.forum_posts(forum, ForumSort::Activity, 50).unwrap())
}

/// A forum alice makes, once bob's directory has it.
async fn forum(env: &Env, alice: &ClientHandle, bob: &ClientHandle) -> ChannelId {
    let forum = alice
        .create_channel(
            env.s.ws_a,
            "help",
            ChannelKind::Public,
            ChannelMedium::Forum,
        )
        .await
        .unwrap();
    let shown = || {
        bob.workspaces()
            .unwrap()
            .iter()
            .flat_map(|w| w.channels.clone())
            .any(|c| c.id == forum && c.medium == ChannelMedium::Forum)
    };
    assert!(
        eventually(T, || async { shown() }).await,
        "bob has the forum"
    );
    forum
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_post_reaches_the_others_and_a_reply_moves_it_up(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let help = forum(&env, &alice, &bob).await;
    alice
        .create_post(help, "  ALSA crackles ", "since the update", Vec::new())
        .await
        .unwrap();
    assert_eq!(listed(&alice, help), ["ALSA crackles"], "at once, pending");
    alice
        .create_post(help, "Fan noise", "loud", Vec::new())
        .await
        .unwrap();
    let both = || listed(&bob, help) == ["Fan noise", "ALSA crackles"];
    assert!(
        eventually(T, || async { both() }).await,
        "bob sees both, newest active first"
    );
    // bob answers the older one: it moves to the top for both of them.
    let older = bob.forum_posts(help, ForumSort::Activity, 50).unwrap()[1]
        .root
        .id
        .unwrap();
    bob.send_in_thread(help, older, "me too", None)
        .await
        .unwrap();
    for c in [&alice, &bob] {
        let moved = || listed(c, help) == ["ALSA crackles", "Fan noise"];
        assert!(
            eventually(T, || async { moved() }).await,
            "the reply moved it up"
        );
    }
    let top = &alice.forum_posts(help, ForumSort::Activity, 50).unwrap()[0];
    assert_eq!(top.root.thread.as_ref().map(|t| t.reply_count), Some(1));
    // A title that isn't one is refused before anything is queued.
    assert!(
        alice
            .create_post(help, "  ", "x", Vec::new())
            .await
            .is_err()
    );
    assert!(
        alice
            .create_post(help, "Title", "", Vec::new())
            .await
            .is_err()
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_forum_fills_from_the_server_a_page_at_a_time(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let help = alice
        .create_channel(
            env.s.ws_a,
            "help",
            ChannelKind::Public,
            ChannelMedium::Forum,
        )
        .await
        .unwrap();
    // 60 posts made before bob ever looks (more than a page).
    for n in 0..60 {
        let content = yapp_server::messaging::Content::new(&format!("post {n}"), Vec::new())
            .unwrap()
            .as_post(PostTitle::parse(&format!("P{n}")).unwrap());
        yapp_server::messaging::post_message(
            &env.pool,
            env.s.alice,
            help,
            ClientMessageId::new(),
            content,
        )
        .await
        .unwrap();
    }
    let bob = env.client("bob").await;
    online(&bob).await;
    let page = bob
        .load_forum_page(help, ForumSort::Activity, None)
        .await
        .unwrap();
    assert_eq!(page.posts, 50);
    let first = bob.forum_posts(help, ForumSort::Activity, 3).unwrap();
    assert_eq!(titles(&first), ["P59", "P58", "P57"]);
    let cursor = page.next_cursor.expect("more to come");
    let rest = bob
        .load_forum_page(help, ForumSort::Activity, Some(&cursor))
        .await
        .unwrap();
    assert_eq!((rest.posts, rest.next_cursor), (10, None));
    let all = bob.forum_posts(help, ForumSort::Activity, 100).unwrap();
    assert_eq!(all.len(), 60);
    assert_eq!(all.last().unwrap().title.as_deref(), Some("P0"));
}
