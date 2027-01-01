//! Cards for links to YouTube (#597; T89): a link to a video gets a card with its picture,
//! title and channel, for the readers of its message and nobody else. The server asks only YouTube
//! (here a stand-in on this machine), only about an id it checked, as seldom as it can, and
//! keeps nothing longer than 30 days.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/github.rs"]
mod github;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use github::{FakeGitHub, Reply};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, LinkPictureId, MessageId};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::{plain, with_notes};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{HistoryResponse, MessageDto, OpenDirectResponse};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState, LinkCardsChange};
use yapp_server::app::Config;
use yapp_server::link_cards::{LinkCards, LinkCardsConfig, YouTubeConfig};

const QUIET: Duration = Duration::from_millis(400);
const HOUR: Duration = Duration::from_secs(60 * 60);
const ID: &str = "dQw4w9WgXcQ";
const VIDEO: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

/// What the server asks about the video `id`.
fn asks(id: &str) -> String {
    format!("/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{id}&format=json")
}

/// YouTube's answer about a video, in the shape it had on 2026-12-31, with the addresses and
/// the page that are never used.
fn about(title: &str) -> Reply {
    Reply::ok(&json!({
        "title": title, "author_name": "Slow Harbour Crafts",
        "author_url": "https://evil.example/@channel", "type": "video",
        "height": 150, "width": 200, "version": "1.0", "provider_name": "YouTube",
        "provider_url": "https://www.youtube.com/", "thumbnail_height": 360,
        "thumbnail_width": 480, "thumbnail_url": "http://169.254.169.254/latest",
        "html": "<iframe src=\"https://evil.example\"></iframe>",
    }))
}

/// Where the server asks for the picture of the video `id`.
fn picture_of(id: &str) -> String {
    format!("/vi/{id}/mqdefault.jpg")
}

fn a_picture(bytes: impl Into<Vec<u8>>) -> Reply {
    Reply(
        StatusCode::OK,
        vec![("content-type", "image/jpeg".into())],
        bytes.into(),
    )
}

struct Linked {
    c: Ctx,
    youtube: FakeGitHub,
    /// Where YouTube has its pictures.
    pictures: FakeGitHub,
}

impl std::ops::Deref for Linked {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.c
    }
}

/// A server with link cards, asking a stand-in that has one video.
async fn linked(pool: PgPool) -> Linked {
    linked_with(pool, |_| {}).await
}

async fn linked_with(pool: PgPool, change: impl FnOnce(&mut YouTubeConfig)) -> Linked {
    let youtube = FakeGitHub::start().await;
    youtube.reply(&asks(ID), about("Fold a paper boat"));
    let pictures = FakeGitHub::start().await;
    pictures.reply(&picture_of(ID), a_picture(with_notes(Kind::Jpeg)));
    let mut config = YouTubeConfig {
        site_url: youtube.url.clone(),
        pictures_url: pictures.url.clone(),
        ..Default::default()
    };
    change(&mut config);
    let config = LinkCardsConfig {
        // Nobody answers there: these links are none of GitHub's.
        api_url: "http://127.0.0.1:1".into(),
        every: Duration::from_millis(50),
        youtube: config,
        ..Default::default()
    };
    let config = Config {
        link_cards: Some(Arc::new(LinkCards::new(config).unwrap())),
        ..Default::default()
    };
    let c = Ctx::with_config(pool, config).await;
    Linked {
        c,
        youtube,
        pictures,
    }
}

impl Linked {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({ "client_message_id": uuid::Uuid::now_v7(), "body": text });
        let r = self.post(token, ch, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn edit(&self, token: &str, ch: ChannelId, m: MessageId, text: &str) {
        let url = self.url(&format!("/v1/channels/{ch}/messages/{m}"));
        let r = self.http.patch(url).bearer_auth(token);
        let r = r.json(&json!({ "body": text })).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn put(&self, token: &str, path: &str, body: Value) -> reqwest::Response {
        let req = self.http.put(self.url(path)).bearer_auth(token);
        req.json(&body).send().await.unwrap()
    }

    async fn refresh(&self, token: &str, ch: ChannelId) {
        let path = format!("/v1/channels/{ch}/link-cards/refresh");
        let r = self.post_json(token, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// The newest message in `ch`, as its history has it.
    async fn newest(&self, token: &str, ch: ChannelId) -> MessageDto {
        let path = format!("/v1/channels/{ch}/messages");
        let h: HistoryResponse = self.get(token, &path).await.json().await.unwrap();
        h.messages.into_iter().next_back().unwrap()
    }

    /// What `token`'s owner gets for `picture` on `m`.
    async fn picture(
        &self,
        token: &str,
        (ch, m): (ChannelId, MessageId),
        picture: LinkPictureId,
    ) -> reqwest::Response {
        let path = format!("/v1/channels/{ch}/messages/{m}/link-cards/pictures/{picture}");
        self.get(token, &path).await
    }

    /// Every answer was this many days ago, and a second, as the database's clock may be a
    /// little ahead of the server's.
    async fn days_pass(&self, days: i32) {
        sqlx::query(
            "UPDATE site_items SET \
             looked_at = looked_at - make_interval(days => $1, secs => 1), \
             card = jsonb_set(card, '{as_of}', to_jsonb(to_char( \
                 (card->>'as_of')::timestamptz - make_interval(days => $1), \
                 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')))",
        )
        .bind(days)
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

async fn changed(ws: &mut Ws) -> LinkCardsChange {
    next_matching(ws, "link_card.changed", |f| match f {
        ServerFrame::LinkCardChanged(change) => Some(change),
        _ => None,
    })
    .await
}

/// No news of cards comes for a while.
async fn quiet(ws: &mut Ws) {
    let until = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(until, ws.next()).await {
        assert!(!t.contains("link_card.changed"), "unexpected {t}");
    }
}

fn only(cards: &[LinkCardDto]) -> &LinkCardDto {
    let [card] = cards else {
        panic!("one card, not {cards:?}");
    };
    card
}

#[sqlx::test(migrations = "./migrations")]
async fn a_linked_video_gets_a_card_after_the_message(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut reader = c.gateway(&bob).await;
    let text = "look: https://youtu.be/dQw4w9WgXcQ?si=who_shared_it&t=42";
    let said = c.say(&alice, c.s.a_general, text).await;
    assert_eq!(said.link_cards, None, "the message doesn't wait for it");
    let change = changed(&mut reader).await;
    assert_eq!(change.message_id, said.id);
    assert!(change.rev > said.rev);
    let card = only(&change.cards);
    assert_eq!(card.kind, LinkCardKind::YouTube);
    assert_eq!(card.title, "Fold a paper boat");
    assert_eq!(card.author.as_deref(), Some("Slow Harbour Crafts"));
    // Nothing of the answer's own addresses, and nothing of the link but id and start.
    assert_eq!(card.url, format!("{VIDEO}&t=42s"));
    let written = serde_json::to_string(card).unwrap();
    assert!(!written.contains("evil") && !written.contains("169.254") && !written.contains("si="));
    // What an app that knows no videos needs to read it, and says nothing.
    assert_eq!((card.repo.as_str(), card.number), ("", 0));
    assert_eq!(card.state, LinkCardState::Plain);

    let held = c.newest(&bob, c.s.a_general).await;
    assert_eq!(
        (held.rev, held.link_cards),
        (change.rev, Some(change.cards))
    );

    // Asked once, with nothing of anyone.
    assert_eq!(c.youtube.asked(), [asks(ID)]);
    let headers = &c.youtube.headers()[0];
    assert_eq!(headers["user-agent"], "yapp-server");
    for private in ["authorization", "cookie", "referer", "x-forwarded-for"] {
        assert!(!headers.contains_key(private), "{private}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn each_message_starts_the_one_video_where_its_link_does(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, &format!("{VIDEO}&t=10")).await;
    assert_eq!(
        only(&changed(&mut ws).await.cards).url,
        format!("{VIDEO}&t=10s")
    );
    let other = c.say(&alice, ch, "https://youtu.be/dQw4w9WgXcQ").await;
    assert_eq!(only(&changed(&mut ws).await.cards).url, VIDEO);
    c.edit(&alice, ch, other.id, "https://youtu.be/dQw4w9WgXcQ?t=5")
        .await;
    let now = c.newest(&alice, ch).await;
    assert_eq!(only(&now.link_cards.unwrap()).url, format!("{VIDEO}&t=5s"));
    assert_eq!(c.youtube.asked().len(), 1, "one video, asked about once");
}

#[sqlx::test(migrations = "./migrations")]
async fn what_a_stranger_wrote_is_one_plain_line(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let title = format!(
        "@everyone \u{202e}**hi**\u{200b}{}\nsecond",
        "x".repeat(300)
    );
    c.youtube.reply(&asks(ID), about(&title));
    c.say(&alice, c.s.a_general, VIDEO).await;
    let title = only(&changed(&mut ws).await.cards).title.clone();
    assert!(title.starts_with("＠everyone **hi**xxx"), "{title}");
    assert!(title.ends_with("x…") && title.chars().count() <= 201);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_deleted_or_mistyped_video_stays_a_link_for_a_day(pool: PgPool) {
    let c = linked_with(pool, |config| config.visits_per_person = (4, HOUR)).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let ids = ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"];
    let statuses = [400, 401, 403, 404].map(|s| StatusCode::from_u16(s).unwrap());
    for (asked, (id, status)) in (1..).zip(ids.into_iter().zip(statuses)) {
        c.youtube.reply(&asks(id), Reply::status(status));
        c.say(&alice, ch, &format!("https://youtu.be/{id}")).await;
        c.youtube.until_asked(asked).await;
    }
    quiet(&mut ws).await;
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(vec![]));
    c.refresh(&alice, ch).await;
    quiet(&mut ws).await;
    assert_eq!(c.youtube.asked().len(), 4, "not asked again yet");
    // One of them is there a day later.
    c.youtube.reply(&asks("ddddddddddd"), about("Back"));
    c.days_pass(1).await;
    c.refresh(&alice, ch).await;
    assert_eq!(only(&changed(&mut ws).await.cards).title, "Back");
}

#[sqlx::test(migrations = "./migrations")]
async fn no_redirect_is_followed_and_a_broken_or_endless_answer_is_none(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let elsewhere = FakeGitHub::start().await;
    let replies = [
        Reply::moved(format!("{}/x", elsewhere.url)),
        Reply::moved(asks(ID)),
        Reply::status(StatusCode::INTERNAL_SERVER_ERROR),
        Reply(StatusCode::OK, vec![], "<html>".into()),
        about(&"x".repeat(64 * 1024)),
    ];
    let ids = ["a", "b", "c", "d", "e"].map(|c| c.repeat(11));
    for (id, reply) in ids.iter().zip(replies) {
        c.youtube.reply(&asks(id), reply);
        c.say(&alice, c.s.a_general, &format!("https://youtu.be/{id}"))
            .await;
    }
    c.youtube.until_asked(5).await;
    quiet(&mut ws).await;
    // Each once: the next try is minutes away.
    assert_eq!(c.youtube.asked(), ids.map(|id| asks(&id)));
    assert!(elsewhere.asked().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn who_cant_read_the_message_and_bots_and_conversations_get_none(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c
        .bot_app(&alice, "com.example.poll", &apps::SCOPES, "")
        .await;
    let mut alices = c.gateway(&alice).await;
    let mut bobs = c.gateway(&bob).await;
    c.say(&alice, c.s.a_private, VIDEO).await;
    changed(&mut alices).await;
    quiet(&mut bobs).await;
    c.say(&alice, c.s.a_general, &format!("splendid {VIDEO}"))
        .await;
    changed(&mut alices).await;
    let path = format!("/v1/bot/channels/{}/messages", c.s.a_general);
    let bots = c.get(app.token.as_str(), &path).await;
    let found = c.get(&alice, "/v1/search?q=splendid").await;
    for answer in [bots, found] {
        let text = answer.text().await.unwrap();
        assert!(text.contains(VIDEO), "the message is there");
        assert!(!text.contains("paper boat"));
    }
    let users = json!({ "user_ids": [c.s.bob] });
    let r = c.post_json(&alice, "/v1/dms", &users).await;
    let dm = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    c.say(&alice, dm, "https://youtu.be/aaaaaaaaaaa").await;
    quiet(&mut alices).await;
    assert_eq!(c.youtube.asked(), [asks(ID)]);
    assert_eq!(c.newest(&alice, dm).await.link_cards, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_link_and_cards_off_leave_no_card(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let kept = c.say(&alice, ch, VIDEO).await.id;
    changed(&mut ws).await;
    let hidden = c.say(&alice, ch, VIDEO).await.id;
    changed(&mut ws).await;
    let path = format!("/v1/channels/{ch}/messages/{hidden}/link-cards/hidden");
    assert_eq!(
        c.put(&alice, &path, json!({})).await.status(),
        StatusCode::OK
    );
    assert_eq!(changed(&mut ws).await.cards, []);
    let switch = format!("/v1/workspaces/{}/link-cards/youtube", c.s.ws_a);
    let set = async |on: bool| {
        let r = c.put(&alice, &switch, json!({ "enabled": on })).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    set(false).await;
    c.say(&alice, ch, "https://youtu.be/aaaaaaaaaaa").await;
    quiet(&mut ws).await;
    assert_eq!(c.youtube.asked(), [asks(ID)], "nothing more is asked");
    set(true).await;
    let back = changed(&mut ws).await;
    assert_eq!(back.message_id, kept);
    only(&back.cards);
}

#[sqlx::test(migrations = "./migrations")]
async fn each_site_has_a_switch_of_its_own_for_those_who_run_the_place(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let mut live = c.gateway(&alice).await;
    let github = format!("/v1/workspaces/{ws}/link-cards");
    let youtube = format!("{github}/youtube");
    let off = async |token: &str| {
        let r = c.http.get(c.url("/v1/workspaces")).bearer_auth(token);
        let all: Value = r.send().await.unwrap().json().await.unwrap();
        let here = (all["workspaces"].as_array().unwrap().iter())
            .find(|w| w["id"] == ws.to_string())
            .unwrap()
            .clone();
        ["link_cards_off", "youtube_cards_off"].map(|k| here[k] == true)
    };
    assert_eq!(off(&bob).await, [false, false]);
    let r = c.put(&bob, &youtube, json!({ "enabled": false })).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c
        .put(&bob, &youtube, json!({ "enabled": false, "x": 1 }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // GitHub's off says nothing about YouTube's.
    c.put(&alice, &github, json!({ "enabled": false })).await;
    assert_eq!(off(&bob).await, [true, false]);
    c.say(&alice, ch, VIDEO).await;
    only(&changed(&mut live).await.cards);
    c.put(&alice, &youtube, json!({ "enabled": false })).await;
    assert_eq!(off(&bob).await, [true, true]);
    c.put(&alice, &github, json!({ "enabled": true })).await;
    assert_eq!(off(&bob).await, [false, true]);
    c.days_pass(8).await;
    c.refresh(&alice, ch).await;
    c.say(&alice, ch, "https://youtu.be/aaaaaaaaaaa").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        c.youtube.asked(),
        [asks(ID)],
        "nothing is asked while it's off"
    );

    let log: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE '%cards%' ORDER BY id")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    let said = [
        "link_cards_disabled",
        "youtube_cards_disabled",
        "link_cards_enabled",
    ];
    assert_eq!(log, said);
}

// ---- its picture -----------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn its_picture_comes_from_this_server_for_the_messages_readers_alone(pool: PgPool) {
    let c = linked(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let mut ws = c.gateway(&alice).await;
    let at = (c.s.a_private, c.say(&alice, c.s.a_private, VIDEO).await.id);
    let id = only(&changed(&mut ws).await.cards).picture.unwrap();
    assert_eq!(c.pictures.asked(), [picture_of(ID)]);
    for private in ["authorization", "cookie", "referer", "x-forwarded-for"] {
        assert!(!c.pictures.headers()[0].contains_key(private), "{private}");
    }

    let got = c.picture(&alice, at, id).await;
    assert_eq!(got.status(), StatusCode::OK);
    assert_eq!(got.headers()["content-type"], "image/jpeg");
    assert_eq!(got.headers()["cache-control"], "no-store");
    assert_eq!(got.headers()["x-content-type-options"], "nosniff");
    let got = got.bytes().await.unwrap();
    assert!(
        got.len() < with_notes(Kind::Jpeg).len(),
        "without its notes"
    );
    assert!(
        got.ends_with(&plain(Kind::Jpeg)[200..]),
        "its pixels as they were"
    );

    // Bob can't read that channel, and Carol isn't in the workspace. A message Bob does read
    // is no way to it either, nor is one with a card of its own.
    let elsewhere = (c.s.a_general, c.say(&bob, c.s.a_general, "hi").await.id);
    let mine = (
        c.s.a_general,
        c.say(&bob, c.s.a_general, "https://youtu.be/aaaaaaaaaaa")
            .await
            .id,
    );
    let wrong_channel = (c.s.a_general, at.1);
    for who in [&bob, &carol] {
        for place in [at, elsewhere, mine, wrong_channel] {
            let r = c.picture(who, place, id).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    }
    let r = c.picture(&alice, wrong_channel, id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.picture(&alice, at, LinkPictureId::new()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let path = format!(
        "/v1/channels/{}/messages/{}/link-cards/pictures/{id}",
        at.0, at.1
    );
    let r = c.http.get(c.url(&path)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn its_picture_goes_with_the_card(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let mut said = Vec::new();
    for _ in 0..4 {
        let at = (ch, c.say(&alice, ch, VIDEO).await.id);
        let id = only(&changed(&mut ws).await.cards).picture.unwrap();
        assert_eq!(c.picture(&alice, at, id).await.status(), StatusCode::OK);
        said.push((at, id));
    }
    let gone = async |(at, id): (_, LinkPictureId)| {
        let status = c.picture(&alice, at, id).await.status();
        assert_eq!(status, StatusCode::NOT_FOUND);
    };
    let path = format!("/v1/channels/{ch}/messages/{}", said[0].0.1);
    c.put(&alice, &format!("{path}/link-cards/hidden"), json!({}))
        .await;
    gone(said[0]).await;
    c.edit(&alice, ch, said[1].0.1, "never mind").await;
    gone(said[1]).await;
    let url = c.url(&format!("/v1/channels/{ch}/messages/{}", said[2].0.1));
    c.http.delete(url).bearer_auth(&alice).send().await.unwrap();
    gone(said[2]).await;
    let switch = format!("/v1/workspaces/{}/link-cards/youtube", c.s.ws_a);
    c.put(&alice, &switch, json!({ "enabled": false })).await;
    gone(said[3]).await;
    c.put(&alice, &switch, json!({ "enabled": true })).await;
    let (at, id) = said[3];
    assert_eq!(c.picture(&alice, at, id).await.status(), StatusCode::OK);
    c.days_pass(30).await;
    gone(said[3]).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_picture_that_can_be_shown_the_card_has_none(pool: PgPool) {
    let c = linked_with(pool, |config| {
        config.looks_per_person = (20, HOUR);
        config.looks_per_workspace = (20, HOUR);
    })
    .await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    let elsewhere = FakeGitHub::start().await;
    let jpeg = plain(Kind::Jpeg);
    let replies = [
        // YouTube's own answer for a video without one: a grey picture, and "not found".
        Reply(StatusCode::NOT_FOUND, vec![], jpeg.into()),
        Reply::moved(format!("{}/x", elsewhere.url)),
        Reply::status(StatusCode::INTERNAL_SERVER_ERROR),
        a_picture([jpeg, &[0; 256 * 1024]].concat()),
        a_picture(plain(Kind::Png)),
        a_picture("<svg xmlns='http://www.w3.org/2000/svg'/>"),
    ];
    for (n, reply) in replies.into_iter().enumerate() {
        let id = n.to_string().repeat(11);
        c.youtube.reply(&asks(&id), about(&id));
        c.pictures.reply(&picture_of(&id), reply);
        c.say(&alice, ch, &format!("https://youtu.be/{id}")).await;
        let change = changed(&mut ws).await;
        let card = only(&change.cards);
        assert_eq!((&card.title, card.picture), (&id, None));
    }
    assert!(elsewhere.asked().is_empty());
    // It's looked for again a day later, not in a week.
    let last = "5".repeat(11);
    c.pictures.reply(&picture_of(&last), a_picture(jpeg));
    c.days_pass(1).await;
    c.refresh(&alice, ch).await;
    let news = [changed(&mut ws).await, changed(&mut ws).await];
    assert!(
        news.iter()
            .all(|n| only(&n.cards).title != "Fold a paper boat")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn too_many_pictures_stop_every_request_too(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let too_much = Reply::status(StatusCode::TOO_MANY_REQUESTS);
    c.pictures.reply(&picture_of(ID), too_much);
    c.say(&alice, c.s.a_general, VIDEO).await;
    c.pictures.until_asked(1).await;
    c.say(&alice, c.s.a_general, "https://youtu.be/aaaaaaaaaaa")
        .await;
    quiet(&mut ws).await;
    assert_eq!(c.youtube.asked(), [asks(ID)]);
}

// ---- how long it's kept ----------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_card_is_looked_at_again_after_a_week_when_someone_comes_by(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, VIDEO).await;
    changed(&mut ws).await;
    c.days_pass(6).await;
    let before = c.newest(&alice, ch).await;
    c.refresh(&alice, ch).await;
    quiet(&mut ws).await;
    assert_eq!(c.youtube.asked().len(), 1);
    c.days_pass(1).await;
    c.refresh(&alice, ch).await;
    // It says the same, but may be kept longer: an app that's away hears of that by the rev.
    let again = changed(&mut ws).await;
    assert!(again.rev > before.rev);
    let as_of = |cards: &[LinkCardDto]| only(cards).as_of;
    assert!(as_of(&again.cards) > as_of(&before.link_cards.unwrap()));
    // Its owner deleted it since: the card goes at the next look.
    c.youtube
        .reply(&asks(ID), Reply::status(StatusCode::NOT_FOUND));
    c.days_pass(7).await;
    c.refresh(&alice, ch).await;
    assert_eq!(changed(&mut ws).await.cards, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_is_shown_thirty_days_after_youtube_said_so(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let ch = c.s.a_general;
    c.say(&alice, ch, VIDEO).await;
    changed(&mut ws).await;
    c.days_pass(29).await;
    only(&c.newest(&alice, ch).await.link_cards.unwrap());
    c.days_pass(1).await;
    assert_eq!(c.newest(&alice, ch).await.link_cards, Some(vec![]));
    c.refresh(&alice, ch).await;
    only(&changed(&mut ws).await.cards);
}

// ---- how much is asked -----------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn too_much_stops_every_request_and_leaves_github_alone(pool: PgPool) {
    let c = linked(pool).await;
    let alice = c.login("alice").await;
    let mut ws = c.gateway(&alice).await;
    let too_much = Reply::status(StatusCode::TOO_MANY_REQUESTS).with("retry-after", 1);
    c.youtube.reply(&asks("aaaaaaaaaaa"), too_much);
    c.say(&alice, c.s.a_general, "https://youtu.be/aaaaaaaaaaa")
        .await;
    c.youtube.until_asked(1).await;
    c.say(&alice, c.s.a_general, VIDEO).await;
    quiet(&mut ws).await;
    assert_eq!(c.youtube.asked().len(), 1, "for an hour, whatever it says");
}

#[sqlx::test(migrations = "./migrations")]
async fn one_person_cant_use_up_everyones_looks_nor_visits_those_of_links(pool: PgPool) {
    let c = linked_with(pool, |config| {
        config.looks_per_person = (2, HOUR);
        config.looks_per_workspace = (3, HOUR);
        config.visits_per_person = (1, HOUR);
    })
    .await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut asked = Vec::new();
    // Hers are used up by two, theirs together by his first.
    for (who, id, may) in [
        (&alice, "aaaaaaaaaaa", true),
        (&alice, "bbbbbbbbbbb", true),
        (&alice, "ccccccccccc", false),
        (&bob, "ddddddddddd", true),
        (&bob, "eeeeeeeeeee", false),
    ] {
        c.youtube.reply(&asks(id), about(id));
        c.say(who, ch, &format!("https://youtu.be/{id}")).await;
        match may {
            true => {
                asked.push(asks(id));
                c.youtube.until_asked(asked.len()).await;
            }
            false => tokio::time::sleep(QUIET).await,
        }
        assert_eq!(c.youtube.asked(), asked);
    }
    // A visit has its own share: one of the two passed over is looked at, not both.
    c.refresh(&alice, ch).await;
    c.youtube.until_asked(4).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(c.youtube.asked().len(), 4);
}
