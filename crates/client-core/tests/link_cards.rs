//! Link cards from the client (docs/plans/2026-12-22-github-cards.md, slice 2): a card
//! comes to a message already held, live and after being away; taking it off, a deleted
//! message and a workspace's switch show at once on every device; an old card is looked at
//! again when its channel is opened. A stand-in on this machine answers for GitHub.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, back_online, cut_off, eventually, server_config};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yapp_client_core::cache::MessageView;
use yapp_client_core::link_cards::Site;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, Repository};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::plain;
use yapp_protocol::link_cards::{LinkCardKind, LinkCardState};
use yapp_server::app::Config;
use yapp_server::link_cards::{LinkCards, LinkCardsConfig, YouTubeConfig};

const PATIENCE: Duration = support::PATIENCE;
const PULL: &str = "https://github.com/acme/app/pull/412";

/// A stand-in for GitHub: it has pull request 412, in `state`, and counts requests.
#[derive(Clone)]
struct GitHub {
    url: String,
    state: Arc<Mutex<&'static str>>,
    asked: Arc<AtomicUsize>,
}

impl GitHub {
    async fn start() -> GitHub {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let github = GitHub {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::new(Mutex::new("open")),
            asked: Arc::default(),
        };
        let answering = github.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut asked = [0; 4096];
                let _ = stream.read(&mut asked).await;
                answering.asked.fetch_add(1, Ordering::SeqCst);
                let body = format!(
                    r#"{{"number": 412, "title": "Make the login faster", "state": "{}",
                    "draft": false, "merged_at": null, "assignees": [],
                    "html_url": "{PULL}",
                    "base": {{"repo": {{"full_name": "acme/app", "private": false}}}}}}"#,
                    answering.state.lock().unwrap()
                );
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n";
                let reply = format!(
                    "{head}connection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        github
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn linked(pool: PgPool) -> (Env, GitHub) {
    let github = GitHub::start().await;
    let cards = LinkCards::new(LinkCardsConfig {
        api_url: github.url.clone(),
        every: Duration::from_millis(50),
        ..Default::default()
    });
    let config = Config {
        link_cards: Some(Arc::new(cards.unwrap())),
        ..server_config()
    };
    (Env::with_config(pool, config).await, github)
}

/// A server that asks a stand-in for YouTube, where every video is this one.
async fn with_youtube(pool: PgPool) -> Env {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = [0; 4096];
            let n = stream.read(&mut asked).await.unwrap_or(0);
            let (kind, body) = match asked[..n].starts_with(b"GET /oembed?") {
                true => (
                    "application/json",
                    br#"{"title": "Fold a paper boat", "author_name": "Slow Harbour Crafts"}"#
                        .to_vec(),
                ),
                false => ("image/jpeg", plain(Kind::Jpeg).to_vec()),
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nconnection: close\r\n\
                 content-length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&[head.into_bytes(), body].concat()).await;
        }
    });
    let cards = LinkCards::new(LinkCardsConfig {
        every: Duration::from_millis(50),
        youtube: YouTubeConfig {
            site_url: url.clone(),
            pictures_url: url,
            ..Default::default()
        },
        ..Default::default()
    });
    let config = Config {
        link_cards: Some(Arc::new(cards.unwrap())),
        ..server_config()
    };
    Env::with_config(pool, config).await
}

async fn online(c: &ClientHandle) {
    let up = eventually(PATIENCE, || async {
        c.connection() == ConnectionState::Online
    });
    assert!(up.await);
}

fn last(c: &ClientHandle, ch: ChannelId) -> Option<MessageView> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap().pop()).flatten()
}

/// The states of the last message's cards, once they're `states`.
async fn shows(c: &ClientHandle, ch: ChannelId, states: &[LinkCardState]) -> bool {
    eventually(PATIENCE, || async {
        last(c, ch).is_some_and(|m| m.link_cards.iter().map(|k| k.state).eq(states.to_vec()))
    })
    .await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_card_comes_live_goes_for_everyone_and_stays_gone(pool: PgPool) {
    let (env, _github) = linked(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, PULL).await.unwrap();
    for c in [&alice, &bob] {
        assert!(shows(c, ch, &[LinkCardState::Open]).await);
        assert!(c.server_has_link_cards() && c.link_cards_on(env.s.ws_a, Site::GitHub));
    }
    let m = last(&bob, ch).unwrap();
    assert_eq!(m.link_cards[0].title, "Make the login faster");
    assert!(!m.edited);
    assert!(bob.hide_link_cards(ch, m.id.unwrap()).await.is_err());
    alice.hide_link_cards(ch, m.id.unwrap()).await.unwrap();
    assert_eq!(last(&alice, ch).unwrap().link_cards, [], "at once, here");
    assert!(shows(&bob, ch, &[]).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_card_that_came_while_away_shows_once_back(pool: PgPool) {
    let (env, _github) = linked(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let bob = env.client_via(&proxy, "bob").await;
    let alice = env.client("alice").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "about the login").await.unwrap();
    assert!(eventually(PATIENCE, || async { last(&bob, ch).is_some() }).await);
    cut_off(&proxy, &bob).await;
    let held = last(&alice, ch).unwrap().id.unwrap();
    alice.edit_message(ch, held, PULL).await.unwrap();
    assert!(shows(&alice, ch, &[LinkCardState::Open]).await);
    assert_eq!(last(&bob, ch).unwrap().link_cards, []);
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(shows(&bob, ch, &[LinkCardState::Open]).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn opening_a_channel_has_its_old_cards_looked_at_again(pool: PgPool) {
    let (env, github) = linked(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);
    bob.send_message(ch, PULL).await.unwrap();
    assert!(shows(&bob, ch, &[LinkCardState::Open]).await);
    *github.state.lock().unwrap() = "closed";
    sqlx::query("UPDATE github_items SET looked_at = looked_at - interval '2 hours'")
        .execute(&env.pool)
        .await
        .unwrap();
    bob.look_again_at_links(ws, ch).await.unwrap();
    assert!(shows(&bob, ch, &[LinkCardState::Closed]).await);
    assert_eq!(github.asked(), 2);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_workspace_that_turns_cards_off_shows_none_until_they_are_on_again(pool: PgPool) {
    let (env, _github) = linked(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);
    alice.send_message(ch, PULL).await.unwrap();
    assert!(shows(&bob, ch, &[LinkCardState::Open]).await);
    assert!(bob.set_link_cards(ws, Site::GitHub, false).await.is_err());
    alice.set_link_cards(ws, Site::GitHub, false).await.unwrap();
    assert!(!alice.link_cards_on(ws, Site::GitHub));
    assert!(eventually(PATIENCE, || async { !bob.link_cards_on(ws, Site::GitHub) }).await);
    alice.set_link_cards(ws, Site::GitHub, true).await.unwrap();
    assert!(eventually(PATIENCE, || async { bob.link_cards_on(ws, Site::GitHub) }).await);
    assert!(shows(&bob, ch, &[LinkCardState::Open]).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_link_cards_offers_none(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (ws, ch) = (env.s.ws_a, env.s.a_general);
    assert!(!alice.server_has_link_cards());
    assert!(!alice.link_cards_on(ws, Site::GitHub));
    alice.look_again_at_links(ws, ch).await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_channels_repository_shows_at_once_and_its_numbers_are_asked_about_once(pool: PgPool) {
    let (env, github) = linked(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ch, private) = (env.s.a_general, env.s.a_private);
    assert!(bob.server_has_repositories());
    assert_eq!(bob.channel_repository(ch), None);
    let app = Repository::parse("acme/app").unwrap();
    assert!(bob.choose_repository(ch, Some(&app)).await.is_err());
    alice.choose_repository(ch, Some(&app)).await.unwrap();
    assert_eq!(alice.channel_repository(ch), Some(app.clone()));
    assert!(
        eventually(PATIENCE, || async {
            bob.channel_repository(ch).as_ref() == Some(&app)
        })
        .await
    );
    assert_eq!(alice.channel_repository(private), None);

    let card = bob.number_leads_to(ch, 412).await.unwrap().unwrap();
    assert_eq!(card.title, "Make the login faster");
    assert_eq!(bob.number_leads_to(ch, 412).await.unwrap(), Some(card));
    assert_eq!(github.asked(), 1);

    alice.choose_repository(ch, None).await.unwrap();
    assert!(eventually(PATIENCE, || async { bob.channel_repository(ch).is_none() }).await);
    assert_eq!(bob.number_leads_to(ch, 412).await.unwrap(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_videos_picture_comes_from_the_server_and_is_kept_here(pool: PgPool) {
    let env = with_youtube(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let link = "https://youtu.be/dQw4w9WgXcQ";
    bob.send_message(ch, link).await.unwrap();
    assert!(shows(&bob, ch, &[LinkCardState::Plain]).await);
    let m = last(&bob, ch).unwrap();
    let (card, message) = (&m.link_cards[0], m.id.unwrap());
    assert_eq!(card.kind, LinkCardKind::YouTube);
    assert_eq!(card.title, "Fold a paper boat");
    let picture = card.picture.unwrap();
    let file = bob.link_picture_file(ch, message, picture).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), plain(Kind::Jpeg));

    // The switches: the workspace's for everyone, yours for this device.
    let (alice, ws) = (env.client("alice").await, env.s.ws_a);
    online(&alice).await;
    assert!(alice.server_has_youtube_cards() && bob.link_card_shows(ws, LinkCardKind::YouTube));
    alice
        .set_link_cards(ws, Site::YouTube, false)
        .await
        .unwrap();
    let off = || async { !bob.link_card_shows(ws, LinkCardKind::YouTube) };
    assert!(eventually(PATIENCE, off).await);
    assert!(
        bob.link_card_shows(ws, LinkCardKind::Issue),
        "GitHub's has its own"
    );
    alice.set_link_cards(ws, Site::YouTube, true).await.unwrap();
    let on = || async { bob.link_card_shows(ws, LinkCardKind::YouTube) };
    assert!(eventually(PATIENCE, on).await);
    assert!(shows(&bob, ch, &[LinkCardState::Plain]).await);
    bob.set_shows_link_cards(false).unwrap();
    assert!(!bob.link_card_shows(ws, LinkCardKind::YouTube));
    assert!(!bob.link_card_shows(ws, LinkCardKind::Issue));
    assert!(bob.link_cards_on(ws, Site::YouTube) && alice.shows_link_cards());

    // Kept: it's there without the server's leave to show it again.
    bob.hide_link_cards(ch, message).await.unwrap();
    let again = bob.link_picture_file(ch, message, picture).await.unwrap();
    assert_eq!(again, file);
    std::fs::remove_file(&file).unwrap();
    assert!(bob.link_picture_file(ch, message, picture).await.is_err());
}
