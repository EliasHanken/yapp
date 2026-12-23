//! GIFs from the client (M1.5 slice 6): search and trending through our server, sending
//! one (it arrives in the channel with its GIF, here and for others), and a server
//! without GIF search saying so. A provider that answers from a fixed list stands in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::gifs::GifMessage;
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
        .send_gif(ch, GifMessage::new(gif("wave"), Some("hello".into())))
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

    let answer = GifMessage {
        reply_to: Some(original),
        ..GifMessage::new(gif("wave"), Some("great".into()))
    };
    bob.send_gif(ch, answer).await.unwrap();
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
async fn a_gif_goes_with_text_files_and_a_reply_in_one_message(pool: PgPool) {
    let env = with_gifs(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "what's the plan?").await.unwrap();
    let id = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let question = id().unwrap();
    let path = env.dir.path().join("plan.txt");
    std::fs::write(&path, b"step one").unwrap();
    let file = alice.upload_attachment(ch, &path).await.unwrap();

    let message = GifMessage {
        text: "@bob this, all week".into(),
        attachments: vec![file.clone()],
        reply_to: Some(question),
        ..GifMessage::new(gif("party"), Some("party".into()))
    };
    alice.send_gif(ch, message).await.unwrap();

    let arrived = |who: &ClientHandle| {
        let who = who.clone();
        let file = file.id;
        async move {
            let Ok(view) = who.open_channel(ch) else {
                return false;
            };
            let rows = view.rows(0..view.len()).unwrap();
            rows.last().is_some_and(|r| {
                r.body == "@bob this, all week"
                    && r.gif == Some(gif("party"))
                    && r.attachments.iter().map(|a| a.id).collect::<Vec<_>>() == [file]
                    && r.reply_to.as_ref().map(|q| q.id) == Some(question)
            })
        }
    };
    assert!(eventually(T, || arrived(&alice)).await, "one message, here");
    assert!(eventually(T, || arrived(&bob)).await, "and for others");
    assert!(
        eventually(T, || async {
            bob.mentions(10)
                .unwrap()
                .iter()
                .any(|m| m.message.gif == Some(gif("party")))
        })
        .await,
        "the text's mention reaches bob"
    );
    assert_eq!(alice.recent_gifs(), vec![gif("party")]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_text_with_a_gif_is_checked_before_it_goes(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let message = GifMessage {
        text: "a".repeat(yapp_domain::MAX_BODY_CHARS + 1),
        ..GifMessage::new(gif("wave"), None)
    };
    assert!(matches!(
        alice.send_gif(env.s.a_general, message).await,
        Err(ClientError::InvalidMessage(_))
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_gif_needs_a_connection_and_isnt_queued_without_one(pool: PgPool) {
    let mut env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let before = alice.open_channel(ch).unwrap().len();
    env.stop_server().await;

    let message = GifMessage {
        text: "on my way".into(),
        ..GifMessage::new(gif("wave"), None)
    };
    let sent = alice.send_gif(ch, message).await;
    assert!(sent.is_err(), "says so, so the app keeps the draft");
    assert_eq!(
        alice.open_channel(ch).unwrap().len(),
        before,
        "nothing waits in the outbox to go later"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sending_the_same_gif_message_again_posts_it_once(pool: PgPool) {
    let env = with_gifs(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ch = env.s.a_general;
    let before = alice.open_channel(ch).unwrap().len();
    // A retry after an answer that never came: the message may already be there.
    let message = GifMessage {
        text: "again?".into(),
        ..GifMessage::new(gif("wave"), None)
    };
    alice.send_gif(ch, message.clone()).await.unwrap();
    alice.send_gif(ch, message).await.unwrap();
    assert_eq!(alice.open_channel(ch).unwrap().len(), before + 1);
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

    for (id, query) in [("wave", None), ("cat", Some("cat")), ("wave", None)] {
        let sent = GifMessage::new(gif(id), query.map(str::to_owned));
        alice.send_gif(ch, sent).await.unwrap();
    }
    assert_eq!(alice.recent_gifs(), vec![gif("wave"), gif("cat")]);
}

/// A GIF picked in a thread's composer goes there with its text, files and quote as one
/// reply (threads slice 4): in the thread, for both, and not in the channel.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_gif_goes_into_a_thread_with_text_files_and_a_quote(pool: PgPool) {
    let env = with_gifs(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let key = bob.send_message(ch, "weekend?").await.unwrap();
    let id = || bob.sent_message(key).unwrap().and_then(|m| m.id);
    assert!(eventually(T, || async { id().is_some() }).await);
    let root = id().unwrap();
    let path = env.dir.path().join("route.txt");
    std::fs::write(&path, b"up the hill").unwrap();
    let file = alice.upload_attachment(ch, &path).await.unwrap();

    let message = GifMessage {
        text: "this".into(),
        attachments: vec![file.clone()],
        reply_to: Some(root),
        thread_root: Some(root),
        ..GifMessage::new(gif("hike"), Some("hike".into()))
    };
    alice.send_gif(ch, message).await.unwrap();

    let in_thread = |who: &ClientHandle| {
        let who = who.clone();
        let file = file.id;
        async move {
            let _ = who.refresh_thread(ch, root).await;
            let Ok(view) = who.open_thread(ch, root) else {
                return false;
            };
            let rows = view.rows(0..view.len()).unwrap();
            rows.len() == 1
                && rows[0].body == "this"
                && rows[0].gif == Some(gif("hike"))
                && rows[0].attachments.iter().map(|a| a.id).collect::<Vec<_>>() == [file]
                && rows[0].reply_to.as_ref().map(|q| q.id) == Some(root)
        }
    };
    assert!(eventually(T, || in_thread(&alice)).await, "here");
    assert!(eventually(T, || in_thread(&bob)).await, "and for others");
    let channel = alice.open_channel(ch).unwrap();
    let bodies: Vec<String> = (channel.rows(0..channel.len()).unwrap())
        .into_iter()
        .map(|r| r.body)
        .collect();
    assert_eq!(bodies, ["weekend?"], "not in the channel");
}

/// Undo Send holds text, but a GIF goes at once: one sent during a hold must still
/// arrive after the text written before it, which can't be taken back from then on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_gif_sent_during_a_hold_arrives_after_the_held_text(pool: PgPool) {
    let env = with_gifs(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    let held = yapp_client_core::SendOptions {
        hold: Some(Duration::from_secs(30)),
        ..Default::default()
    };
    let first = alice
        .send_with(ch, "look at this", Vec::new(), held)
        .await
        .unwrap()
        .message;
    alice
        .send_gif(ch, GifMessage::new(gif("wave"), None))
        .await
        .unwrap();
    let order = |who: &ClientHandle| {
        let view = who.open_channel(ch).unwrap();
        let rows = view.rows(0..view.len()).unwrap();
        rows.into_iter()
            .filter(|r| r.seq.is_some())
            .map(|r| {
                if r.gif.is_some() {
                    "gif".into()
                } else {
                    r.body
                }
            })
            .collect::<Vec<String>>()
    };
    let both = vec!["look at this".to_string(), "gif".to_string()];
    assert!(
        eventually(T, || async { order(&bob) == both }).await,
        "{:?}",
        order(&bob)
    );
    assert_eq!(
        alice.take_back(ch, first).await.unwrap(),
        yapp_client_core::TakeBack::TooLate
    );
}
