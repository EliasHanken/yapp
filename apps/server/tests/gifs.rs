//! GIF search (M1.5 slice 6), through the GIF port: whichever provider is configured,
//! the app searches through our server, never the provider directly, and the provider
//! sees only an anonymous id per person, never who they are. A provider that records
//! what it's asked stands in here; `gifs_klipy.rs` tests the Klipy adapter's formats.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::StatusCode;
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_protocol::http::{GifDto, GifFileDto, GifPageDto};
use yapp_server::app::Config;
use yapp_server::gifs::{GifPage, GifProvider, Viewer};
use yapp_server::ports::BoxFuture;

/// What the stand-in provider was asked: ("search" or "trending", query, page, viewer).
type Asked = Vec<(&'static str, String, u32, String)>;

#[derive(Debug, Default)]
struct Recording {
    asked: Mutex<Asked>,
    failing: Mutex<bool>,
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
        Ok(GifPage {
            gifs: vec![gif(&format!("{what}-{page}"))],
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
