//! GIFs from the client (M1.5 slice 6): search and trending through our server, sending
//! one (it arrives in the channel with its GIF, here and for others), and a server
//! without GIF search saying so. A provider that answers from a fixed list stands in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_protocol::http::{GifDto, GifFileDto};
use yapp_server::gifs::{GifPage, GifProvider, Viewer};
use yapp_server::ports::BoxFuture;

const T: Duration = Duration::from_secs(5);

fn gif(id: &str) -> GifDto {
    let file = |px: u32| GifFileDto {
        url: format!("https://media.example.test/{id}/{px}"),
        width: px,
        height: px,
        size: 1000,
    };
    GifDto {
        id: id.into(),
        title: format!("gif {id}"),
        preview: file(220),
        full: file(498),
        still: file(220),
    }
}

#[derive(Debug)]
struct Fixed;

impl GifProvider for Fixed {
    fn name(&self) -> &str {
        "TESTGIFS"
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        page: u32,
        _viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(async move {
            Ok(GifPage {
                gifs: vec![gif(&format!("{}-{page}", query.replace(' ', "-")))],
                has_more: page == 1,
            })
        })
    }

    fn trending<'a>(
        &'a self,
        _page: u32,
        _viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(async move {
            Ok(GifPage {
                gifs: vec![gif("wave")],
                has_more: false,
            })
        })
    }

    fn lookup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, anyhow::Result<Option<GifDto>>> {
        Box::pin(async move { Ok(Some(gif(id))) })
    }

    fn shared<'a>(
        &'a self,
        _id: &'a str,
        _query: Option<&'a str>,
        _viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move { Ok(()) })
    }
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

async fn with_gifs(pool: PgPool) -> Env {
    let config = yapp_server::app::Config {
        gifs: Some(Arc::new(Fixed)),
        ..server_config()
    };
    Env::with_config(pool, config).await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn searching_and_trending_go_through_the_server(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;

    let page = alice
        .search_gifs("happy cat", 1)
        .await
        .unwrap()
        .expect("GIF search");
    assert_eq!(page.provider, "TESTGIFS");
    assert_eq!(page.gifs, vec![gif("happy-cat-1")]);
    assert_eq!(page.next_page, Some(2));
    let trending = alice.trending_gifs(1).await.unwrap().unwrap();
    assert_eq!(trending.gifs, vec![gif("wave")]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sent_gif_shows_in_the_channel_here_and_for_others(pool: PgPool) {
    let env = with_gifs(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;

    alice
        .send_gif(ch, &gif("wave"), Some("hello"), None)
        .await
        .unwrap();
    let shows = |who: &ClientHandle| {
        let who = who.clone();
        async move {
            let Ok(view) = who.open_channel(ch) else {
                return false;
            };
            let rows = view.rows(0..view.len()).unwrap();
            rows.last().is_some_and(|r| r.gif == Some(gif("wave")))
        }
    };
    assert!(
        eventually(T, || shows(&alice)).await,
        "at once for the sender"
    );
    assert!(eventually(T, || shows(&bob)).await, "live for others");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_gif_can_answer_a_message(pool: PgPool) {
    let env = with_gifs(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = alice.send_message(ch, "how was it?").await.unwrap();
    let id = || alice.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let original = id().unwrap();

    bob.send_gif(ch, &gif("wave"), Some("great"), Some(original))
        .await
        .unwrap();
    let answers = |who: &ClientHandle| {
        let who = who.clone();
        async move {
            let Ok(view) = who.open_channel(ch) else {
                return false;
            };
            let rows = view.rows(0..view.len()).unwrap();
            rows.last().is_some_and(|r| {
                r.gif == Some(gif("wave")) && r.reply_to.as_ref().map(|q| q.id) == Some(original)
            })
        }
    };
    assert!(eventually(T, || answers(&bob)).await, "for the sender");
    assert!(
        eventually(T, || answers(&alice)).await,
        "for the one answered"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_gif_search_says_so(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(alice.search_gifs("cat", 1).await.unwrap().is_none());
    assert!(alice.trending_gifs(1).await.unwrap().is_none());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn gif_files_load_only_from_https_addresses(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    let plain = GifFileDto {
        url: format!("{}some.gif", env.origin()),
        width: 1,
        height: 1,
        size: 1,
    };
    assert!(matches!(
        alice.gif_bytes(&plain).await,
        Err(ClientError::Refused(_))
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn favorites_are_kept_newest_first_and_can_be_dropped(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    assert!(alice.favorite_gifs().is_empty());

    alice.set_gif_favorite(&gif("wave"), true).await.unwrap();
    alice.set_gif_favorite(&gif("cat"), true).await.unwrap();
    alice.set_gif_favorite(&gif("wave"), true).await.unwrap();
    assert_eq!(
        alice.favorite_gifs(),
        vec![gif("cat"), gif("wave")],
        "no twice"
    );

    // The same GIF found by another search: another id, the same files.
    let mut again = gif("cat");
    again.id = "cat--other-search".into();
    assert!(alice.is_gif_favorite(&again));
    alice.set_gif_favorite(&again, false).await.unwrap();
    assert_eq!(alice.favorite_gifs(), vec![gif("wave")]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn gifs_sent_become_recent_newest_first(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    assert!(alice.recent_gifs().is_empty());

    alice.send_gif(ch, &gif("wave"), None, None).await.unwrap();
    alice
        .send_gif(ch, &gif("cat"), Some("cat"), None)
        .await
        .unwrap();
    alice.send_gif(ch, &gif("wave"), None, None).await.unwrap();
    assert_eq!(alice.recent_gifs(), vec![gif("wave"), gif("cat")]);
}
