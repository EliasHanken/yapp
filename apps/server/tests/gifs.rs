//! GIF search (M1.5 slice 6), through the GIF port: whichever provider is configured,
//! the app searches through our server, never the provider directly, and the provider
//! sees only an anonymous id per person, never who they are. A provider that records
//! what it's asked stands in here; `gifs_klipy.rs` tests the Klipy adapter's formats.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::ClientMessageId;
use yapp_protocol::http::{GifDto, GifFileDto, GifPageDto, HistoryResponse, MessageDto};
use yapp_server::app::Config;
use yapp_server::gifs::{GifPage, GifProvider, Viewer};
use yapp_server::ports::BoxFuture;

/// What the stand-in provider was asked: ("search" or "trending", query, page, viewer).
type Asked = Vec<(&'static str, String, u32, String)>;

#[derive(Debug, Default)]
struct Recording {
    asked: Mutex<Asked>,
    failing: Mutex<bool>,
    /// What it was told was sent: (id, the search that found it).
    shared: Mutex<Vec<(String, Option<String>)>>,
    /// The GIFs it was asked to look up, by id.
    looked_up: Mutex<Vec<String>>,
}

/// A GIF whose animated file is at a plain `http` address.
fn insecure(id: &str) -> GifDto {
    let mut g = gif(id);
    g.full.url = format!("http://media.example.test/{id}/full");
    g
}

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

impl Recording {
    fn answer(
        &self,
        what: &'static str,
        query: &str,
        page: u32,
        viewer: &Viewer,
    ) -> anyhow::Result<GifPage> {
        if *self.failing.lock().unwrap() {
            anyhow::bail!("the provider is down");
        }
        self.asked
            .lock()
            .unwrap()
            .push((what, query.to_owned(), page, viewer.as_str().to_owned()));
        let gifs = match query {
            // A provider handing out a file from somewhere other than an https address.
            "mixed" => vec![gif("fine"), insecure("plain")],
            _ => vec![gif(&format!("{what}-{page}"))],
        };
        Ok(GifPage {
            gifs,
            has_more: page < 2,
        })
    }

    fn viewers(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|a| a.3.clone()).collect()
    }
}

impl GifProvider for Recording {
    fn name(&self) -> &str {
        "TESTGIFS"
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(async move { self.answer("search", query, page, viewer) })
    }

    fn trending<'a>(
        &'a self,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(async move { self.answer("trending", "", page, viewer) })
    }

    fn lookup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, anyhow::Result<Option<GifDto>>> {
        Box::pin(async move {
            self.looked_up.lock().unwrap().push(id.to_owned());
            Ok(match id {
                "missing" => None,
                "plain" => Some(insecure(id)),
                _ => Some(gif(id)),
            })
        })
    }

    fn shared<'a>(
        &'a self,
        id: &'a str,
        query: Option<&'a str>,
        _viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let told = (id.to_owned(), query.map(str::to_owned));
            self.shared.lock().unwrap().push(told);
            Ok(())
        })
    }
}

fn with_provider(provider: &Arc<Recording>) -> Config {
    Config {
        gifs: Some(provider.clone()),
        ..Config::default()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn searching_goes_through_the_provider(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;

    let r = c.get(&alice, "/v1/gifs/search?q=%20happy%20cat%20").await;
    assert_eq!(r.status(), StatusCode::OK);
    let page: GifPageDto = r.json().await.unwrap();
    assert_eq!(
        page.provider, "TESTGIFS",
        "for the attribution the provider asks for"
    );
    assert_eq!(page.gifs, vec![gif("search-1")]);
    assert_eq!(page.next_page, Some(2));

    let r = c.get(&alice, "/v1/gifs/search?q=happy%20cat&page=2").await;
    let page: GifPageDto = r.json().await.unwrap();
    assert_eq!(page.gifs, vec![gif("search-2")]);
    assert_eq!(page.next_page, None, "the last page");

    let asked = provider.asked.lock().unwrap().clone();
    assert_eq!(
        (asked[0].0, asked[0].1.as_str(), asked[0].2),
        ("search", "happy cat", 1),
        "trimmed"
    );
    assert_eq!(asked[1].2, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn trending_goes_through_the_provider(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;

    let r = c.get(&alice, "/v1/gifs/trending").await;
    assert_eq!(r.status(), StatusCode::OK);
    let page: GifPageDto = r.json().await.unwrap();
    assert_eq!(page.gifs, vec![gif("trending-1")]);
    assert_eq!(page.next_page, Some(2));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_provider_sees_an_anonymous_id_not_the_person(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let (alice, alice_again, bob) = (
        c.login("alice").await,
        c.login("alice").await,
        c.login("bob").await,
    );
    c.get(&alice, "/v1/gifs/trending").await;
    c.get(&alice_again, "/v1/gifs/search?q=hi").await;
    c.get(&bob, "/v1/gifs/trending").await;

    let v = provider.viewers();
    assert_eq!(v[0], v[1], "the same for each of your devices");
    assert_ne!(v[0], v[2], "different for different people");
    for (viewer, user) in [(&v[0], c.s.alice), (&v[2], c.s.bob)] {
        assert!(!viewer.contains(&user.to_string()));
        assert!(!viewer.contains(&user.to_string().replace('-', "")));
        assert!(!viewer.to_lowercase().contains("alice") && !viewer.to_lowercase().contains("bob"));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_provider_there_are_no_gifs(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    for path in ["/v1/gifs/search?q=cat", "/v1/gifs/trending"] {
        assert_eq!(c.get(&alice, path).await.status(), StatusCode::NOT_FOUND);
    }
    let body = json!({ "client_message_id": ClientMessageId::new(), "gif_id": "wave" });
    let r = c.send_gif(&alice, c.s.a_general, body).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "nothing to send");
}

#[sqlx::test(migrations = "./migrations")]
async fn odd_searches_are_refused_before_the_provider_is_asked(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let long = "a".repeat(101);
    for q in [
        "/v1/gifs/search?q=",
        "/v1/gifs/search?q=%20%20",
        "/v1/gifs/search",
        &format!("/v1/gifs/search?q={long}"),
        "/v1/gifs/search?q=cat&page=0",
        "/v1/gifs/search?q=cat&page=51",
        "/v1/gifs/trending?page=0",
    ] {
        assert_eq!(
            c.get(&alice, q).await.status(),
            StatusCode::BAD_REQUEST,
            "{q}"
        );
    }
    assert!(provider.asked.lock().unwrap().is_empty());
    let anyone = c.http.get(c.url("/v1/gifs/trending")).send().await.unwrap();
    assert_eq!(anyone.status(), StatusCode::UNAUTHORIZED, "signed in only");
}

#[sqlx::test(migrations = "./migrations")]
async fn gif_searches_are_rate_limited_per_person(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let config = Config {
        gif_searches_per_user: (3, Duration::from_secs(60)),
        ..with_provider(&provider)
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for _ in 0..3 {
        assert_eq!(
            c.get(&alice, "/v1/gifs/trending").await.status(),
            StatusCode::OK
        );
    }
    let r = c.get(&alice, "/v1/gifs/search?q=cat").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        c.get(&bob, "/v1/gifs/trending").await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_provider_that_fails_says_so(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    *provider.failing.lock().unwrap() = true;
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let r = c.get(&alice, "/v1/gifs/trending").await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(r).await, "unavailable");
}

#[sqlx::test(migrations = "./migrations")]
async fn files_not_at_https_addresses_are_left_out(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let page: GifPageDto = c
        .get(&alice, "/v1/gifs/search?q=mixed")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(page.gifs, vec![gif("fine")], "apps load only https files");
}

impl Ctx {
    async fn send_gif(
        &self,
        token: &str,
        ch: yapp_domain::ChannelId,
        body: serde_json::Value,
    ) -> reqwest::Response {
        self.post_json(token, &format!("/v1/channels/{ch}/gifs"), &body)
            .await
    }
}

async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[sqlx::test(migrations = "./migrations")]
async fn a_gif_is_sent_as_the_provider_has_it(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let cmid = ClientMessageId::new();
    let body = json!({ "client_message_id": cmid, "gif_id": "happy-cat", "query": "happy" });

    let r = c.send_gif(&alice, c.s.a_general, body.clone()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(
        sent.gif,
        Some(gif("happy-cat")),
        "looked up by the server, not taken from the app"
    );
    assert_eq!(sent.body, "");
    assert!(
        eventually(|| *provider.shared.lock().unwrap()
            == vec![("happy-cat".to_owned(), Some("happy".to_owned()))])
        .await,
        "the provider is told what was sent, and from which search"
    );

    // Sending again with the same client id (a retry) posts nothing new.
    let again = c.send_gif(&alice, c.s.a_general, body).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(again.json::<MessageDto>().await.unwrap().id, sent.id);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        provider.shared.lock().unwrap().len(),
        1,
        "a retry isn't a second send"
    );

    let history: HistoryResponse = c
        .get(&alice, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    let stored = history.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert_eq!(stored.gif, Some(gif("happy-cat")), "kept with the message");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_gifs_the_provider_has_at_https_addresses_are_sent(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    for (id, why) in [
        ("missing", "unknown to the provider"),
        ("plain", "not https"),
        ("../x", "not an id"),
        ("", "empty"),
    ] {
        let body = json!({ "client_message_id": ClientMessageId::new(), "gif_id": id });
        let r = c.send_gif(&alice, c.s.a_general, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{why}");
    }
    assert!(provider.shared.lock().unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn sending_a_gif_follows_the_posting_rules(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let carol = c.login("carol").await;
    let body = json!({ "client_message_id": ClientMessageId::new(), "gif_id": "wave" });
    let r = c.send_gif(&carol, c.s.a_general, body).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not in that workspace");
    assert!(provider.shared.lock().unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_gif_message_removes_the_gif(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let body = json!({ "client_message_id": ClientMessageId::new(), "gif_id": "wave" });
    let sent: MessageDto = c
        .send_gif(&alice, c.s.a_general, body)
        .await
        .json()
        .await
        .unwrap();
    let r = c
        .http
        .delete(c.url(&format!(
            "/v1/channels/{}/messages/{}",
            c.s.a_general, sent.id
        )))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let history: HistoryResponse = c
        .get(&alice, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    let gone = history.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert!(gone.deleted && gone.gif.is_none());
}

impl Ctx {
    /// Send GIF `id` in a_general as `token`; the message.
    async fn sent_gif(&self, token: &str, id: &str) -> MessageDto {
        let body = json!({ "client_message_id": ClientMessageId::new(), "gif_id": id });
        let r = self.send_gif(token, self.s.a_general, body).await;
        assert_eq!(r.status(), 201);
        r.json().await.unwrap()
    }

    async fn edit(
        &self,
        token: &str,
        m: &MessageDto,
        body: serde_json::Value,
    ) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/channels/{}/messages/{}", m.channel_id, m.id)))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_gif_message_can_be_given_text_and_keeps_its_gif(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let sent = c.sent_gif(&alice, "wave").await;

    let r = c.edit(&alice, &sent, json!({ "body": "hello!" })).await;
    assert_eq!(r.status(), 200);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(
        (edited.body.as_str(), edited.gif.clone()),
        ("hello!", Some(gif("wave")))
    );

    let r = c.edit(&alice, &edited, json!({ "body": "" })).await;
    assert_eq!(r.status(), 200, "the GIF is enough without text");
    let cleared: MessageDto = r.json().await.unwrap();
    assert_eq!(
        (cleared.body.as_str(), cleared.gif.clone()),
        ("", Some(gif("wave")))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_can_swap_the_gif_for_another_from_the_provider(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let sent = c.sent_gif(&alice, "wave").await;
    let shares = || provider.shared.lock().unwrap().clone();
    assert!(
        eventually(|| shares().len() == 1).await,
        "the send's own report"
    );

    let swap = json!({ "body": "", "gif": { "action": "replace", "gif_id": "happy-dog", "query": "dog" } });
    let r = c.edit(&alice, &sent, swap).await;
    assert_eq!(r.status(), 200);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(edited.gif, Some(gif("happy-dog")));
    assert!(edited.edited_at.is_some());
    let told = || shares().last() == Some(&("happy-dog".to_owned(), Some("dog".to_owned())));
    assert!(
        eventually(told).await,
        "the provider is told of the new GIF"
    );

    for refused in ["missing", "plain", "../x"] {
        let swap = json!({ "body": "", "gif": { "action": "replace", "gif_id": refused } });
        assert_eq!(
            c.edit(&alice, &edited, swap).await.status(),
            400,
            "{refused}"
        );
    }
    let history: HistoryResponse = c
        .get(&alice, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    let held = history.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert_eq!(
        held.gif,
        Some(gif("happy-dog")),
        "a refused swap changes nothing"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_can_remove_the_gif_if_text_is_left(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let sent = c.sent_gif(&alice, "wave").await;

    let remove = |body: &str| json!({ "body": body, "gif": { "action": "remove" } });
    assert_eq!(
        c.edit(&alice, &sent, remove("")).await.status(),
        400,
        "nothing would be left: delete it instead"
    );
    let r = c.edit(&alice, &sent, remove("just words now")).await;
    assert_eq!(r.status(), 200);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(
        (edited.body.as_str(), edited.gif.clone()),
        ("just words now", None)
    );
}

// A GIF in a composed message: picked into the draft, sent with the text (and files)
// written under it, as one message through the normal send path.

impl Ctx {
    async fn post_message(
        &self,
        token: &str,
        ch: yapp_domain::ChannelId,
        body: serde_json::Value,
    ) -> reqwest::Response {
        self.post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await
    }

    async fn uploaded(&self, token: &str, name: &str) -> yapp_protocol::http::AttachmentDto {
        let r = self
            .http
            .post(self.url(&format!("/v1/channels/{}/attachments", self.s.a_general)))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(b"some bytes".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_carries_a_gif_with_its_text_files_and_reply(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let question: MessageDto = c
        .post_message(
            &bob,
            c.s.a_general,
            json!({ "client_message_id": ClientMessageId::new(), "body": "how was it?" }),
        )
        .await
        .json()
        .await
        .unwrap();
    let file = c.uploaded(&alice, "notes.txt").await;

    let cmid = ClientMessageId::new();
    let post = json!({
        "client_message_id": cmid,
        "body": "this, all week",
        "attachment_ids": [file.id],
        "reply_to": question.id,
        "gif": { "gif_id": "happy-cat", "query": "happy" },
    });
    let r = c.post_message(&alice, c.s.a_general, post.clone()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.gif, Some(gif("happy-cat")), "looked up by the server");
    assert_eq!(sent.body, "this, all week");
    assert_eq!(
        sent.attachments.iter().map(|a| a.id).collect::<Vec<_>>(),
        [file.id]
    );
    assert_eq!(sent.reply_to.map(|r| r.id), Some(question.id));
    assert!(
        eventually(|| *provider.shared.lock().unwrap()
            == vec![("happy-cat".to_owned(), Some("happy".to_owned()))])
        .await,
        "the provider is told what was sent, and from which search"
    );

    let again = c.post_message(&alice, c.s.a_general, post).await;
    assert_eq!(again.status(), StatusCode::OK, "a retry posts nothing new");
    assert_eq!(again.json::<MessageDto>().await.unwrap().id, sent.id);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        provider.shared.lock().unwrap().len(),
        1,
        "nor tells the provider twice"
    );

    let history: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    let stored = history.messages.iter().find(|m| m.id == sent.id).unwrap();
    assert_eq!(
        (stored.body.as_str(), stored.gif.clone()),
        ("this, all week", Some(gif("happy-cat")))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_gif_needs_no_text_but_its_text_follows_the_message_rules(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let alice = c.login("alice").await;
    let post = |body: &str| {
        json!({
            "client_message_id": ClientMessageId::new(),
            "body": body,
            "gif": { "gif_id": "wave" },
        })
    };

    let r = c.post_message(&alice, c.s.a_general, post("   ")).await;
    assert_eq!(
        r.status(),
        StatusCode::CREATED,
        "the GIF is enough on its own"
    );
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!((sent.body.as_str(), sent.gif), ("", Some(gif("wave"))));
    assert!(eventually(|| provider.shared.lock().unwrap().len() == 1).await);

    provider.looked_up.lock().unwrap().clear();
    let long = "a".repeat(yapp_domain::MAX_BODY_CHARS + 1);
    let r = c.post_message(&alice, c.s.a_general, post(&long)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "too long");
    let r = c.post_message(&alice, c.s.a_general, post("a\u{0}b")).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "a NUL");
    assert!(
        provider.looked_up.lock().unwrap().is_empty(),
        "a message refused for its text costs the provider nothing"
    );

    for id in ["missing", "plain", "../x", ""] {
        let body = json!({
            "client_message_id": ClientMessageId::new(),
            "body": "words",
            "gif": { "gif_id": id },
        });
        let r = c.post_message(&alice, c.s.a_general, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "GIF {id:?}");
    }
    assert_eq!(
        provider.shared.lock().unwrap().len(),
        1,
        "only the first was sent"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_gif_with_text_follows_the_posting_rules(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let carol = c.login("carol").await;
    let body = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "hi",
        "gif": { "gif_id": "wave" },
    });
    let r = c.post_message(&carol, c.s.a_general, body).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not in that workspace");
    assert!(
        provider.looked_up.lock().unwrap().is_empty(),
        "someone who can't post here costs the provider nothing"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_provider_a_message_with_a_gif_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let body = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "hi",
        "gif": { "gif_id": "wave" },
    });
    let r = c.post_message(&alice, c.s.a_general, body).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_text_with_a_gif_is_found_and_mentions_arrive_live(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut ws = c.gateway(&bob).await;
    let body = json!({
        "client_message_id": ClientMessageId::new(),
        "body": "@bob the fireworks tonight",
        "gif": { "gif_id": "wave" },
    });
    let sent: MessageDto = c
        .post_message(&alice, c.s.a_general, body)
        .await
        .json()
        .await
        .unwrap();

    // Bob's app finds a mention of him in the text, as in any message.
    let live = support::next_matching(&mut ws, "the message", |f| match f {
        yapp_protocol::gateway::ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(live.id, sent.id);
    assert_eq!(
        (live.body.as_str(), live.gif),
        ("@bob the fireworks tonight", Some(gif("wave")))
    );

    let found: yapp_protocol::http::SearchResponse = c
        .http
        .get(c.url("/v1/search"))
        .query(&[("q", "fireworks")])
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        found.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
        [sent.id]
    );
}

/// A GIF picked into a thread's draft goes with the text, files and quote written under
/// it, as one reply in the thread (threads slice 4), and stays out of the channel.
#[sqlx::test(migrations = "./migrations")]
async fn a_gif_draft_posts_into_the_thread(pool: PgPool) {
    let provider = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_provider(&provider)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let root: MessageDto = c
        .post_message(
            &bob,
            ch,
            json!({ "client_message_id": ClientMessageId::new(), "body": "weekend plans?" }),
        )
        .await
        .json()
        .await
        .unwrap();
    let file = c.uploaded(&alice, "map.txt").await;

    let r = c
        .post_message(
            &alice,
            ch,
            json!({
                "client_message_id": ClientMessageId::new(),
                "body": "this",
                "attachment_ids": [file.id],
                "reply_to": root.id,
                "thread_root": root.id,
                "gif": { "gif_id": "hike", "query": "hike" },
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.thread_root, Some(root.id));
    assert_eq!(sent.seq, None, "only in the thread");

    let page: yapp_protocol::http::ThreadPageResponse = c
        .get(
            &bob,
            &format!("/v1/channels/{ch}/threads/{}/messages", root.id),
        )
        .await
        .json()
        .await
        .unwrap();
    let [reply] = page.messages.as_slice() else {
        panic!("one reply: {:?}", page.messages);
    };
    assert_eq!(reply.id, sent.id);
    assert_eq!(
        (reply.body.as_str(), reply.gif.clone()),
        ("this", Some(gif("hike")))
    );
    assert_eq!(
        reply.attachments.iter().map(|a| a.id).collect::<Vec<_>>(),
        [file.id]
    );
    assert_eq!(reply.reply_to.as_ref().map(|q| q.id), Some(root.id));

    let history: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    assert!(
        history.messages.iter().all(|m| m.id != sent.id),
        "not in the channel"
    );
}
