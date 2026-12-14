//! The Klipy adapter of the GIF port: its requests (the app key in the path, an
//! anonymous customer id, the content filter) and how its replies become GIFs. The
//! fake Klipy here answers in the shape the real API does (checked on 2026-12-14), with
//! made-up files. The rules are tested in `gifs.rs`, against any provider.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use serde_json::{Value, json};
use yapp_server::gifs::klipy::{AppKey, Klipy, KlipyConfig};
use yapp_server::gifs::{GifProvider, Viewer};

const KEY: &str = "test-app-key-1234";

/// What the fake Klipy was asked: (path after the key, query or body).
type Asked = Arc<Mutex<Vec<(String, Value)>>>;

fn file(name: &str, px: u32) -> Value {
    json!({ "url": format!("https://static.example.test/{name}"), "width": px, "height": px, "size": 1000 })
}

/// An item as Klipy sends it, with every size and format.
fn item(slug: &str) -> Value {
    let size = |s: &str, px: u32| {
        json!({
            "gif": file(&format!("{slug}/{s}.gif"), px),
            "webp": file(&format!("{slug}/{s}.webp"), px),
            "jpg": file(&format!("{slug}/{s}.jpg"), px),
            "mp4": file(&format!("{slug}/{s}.mp4"), px),
        })
    };
    json!({
        "id": 4551195970372378u64,
        "slug": slug,
        "title": format!("Title of {slug}"),
        "file": { "hd": size("hd", 498), "md": size("md", 640), "sm": size("sm", 220), "xs": size("xs", 90) },
        "tags": [],
        "type": "gif",
        "blur_preview": "data:image/jpeg;base64,AAAA",
    })
}

fn page(items: Vec<Value>, has_next: bool) -> Value {
    json!({ "result": true, "data": { "data": items, "current_page": 1, "per_page": 24, "has_next": has_next, "meta": {} } })
}

async fn fake_klipy() -> (String, Asked) {
    let asked: Asked = Arc::default();
    let (a1, a2, a3, a4) = (asked.clone(), asked.clone(), asked.clone(), asked.clone());
    let app = axum::Router::new()
        .route(
            "/api/v1/{key}/gifs/search",
            axum::routing::get(
                move |Path(key): Path<String>, Query(q): Query<HashMap<String, String>>| {
                    let asked = a1.clone();
                    async move {
                        assert_eq!(key, KEY);
                        asked.lock().unwrap().push(("search".into(), json!(q)));
                        // One complete item, and one without the files we need.
                        let mut broken = item("broken");
                        broken["file"] = json!({ "hd": { "mp4": file("x.mp4", 1) } });
                        Json(page(vec![item("happy-cat"), broken], true))
                    }
                },
            ),
        )
        .route(
            "/api/v1/{key}/gifs/trending",
            axum::routing::get(
                move |Path(key): Path<String>, Query(q): Query<HashMap<String, String>>| {
                    let asked = a2.clone();
                    async move {
                        assert_eq!(key, KEY);
                        asked.lock().unwrap().push(("trending".into(), json!(q)));
                        Json(page(vec![item("wave")], false))
                    }
                },
            ),
        )
        .route(
            "/api/v1/{key}/gifs/items",
            axum::routing::get(
                move |Path(key): Path<String>, Query(q): Query<HashMap<String, String>>| {
                    let asked = a3.clone();
                    async move {
                        assert_eq!(key, KEY);
                        asked.lock().unwrap().push(("items".into(), json!(q)));
                        let found = match q.get("slugs").map(String::as_str) {
                            Some("happy-cat") => vec![item("happy-cat")],
                            // As the real one does: search hands out slugs with a
                            // per-search suffix, a lookup answers with the plain slug.
                            Some("happy-cat--s3arch") => vec![item("happy-cat")],
                            Some("other-cat--s3arch") => vec![item("happy-cat")],
                            _ => vec![],
                        };
                        Json(page(found, false))
                    }
                },
            ),
        )
        .route(
            "/api/v1/{key}/gifs/share/{slug}",
            axum::routing::post(
                move |Path((key, slug)): Path<(String, String)>, Json(body): Json<Value>| {
                    let asked = a4.clone();
                    async move {
                        assert_eq!(key, KEY);
                        asked.lock().unwrap().push((format!("share/{slug}"), body));
                        Json(json!({ "result": true }))
                    }
                },
            ),
        )
        .route(
            "/broken/api/v1/{key}/gifs/trending",
            axum::routing::get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{addr}"), asked)
}

fn klipy(api_url: &str) -> Klipy {
    Klipy::new(KlipyConfig {
        api_url: api_url.into(),
        app_key: AppKey::new(KEY.into()),
        content_filter: "medium".into(),
    })
    .unwrap()
}

fn viewer() -> Viewer {
    let someone = yapp_domain::UserId::from_uuid(uuid::Uuid::from_u128(7));
    Viewer::of(someone, &[7; 32])
}

#[tokio::test]
async fn a_search_asks_with_the_anonymous_id_and_the_content_filter() {
    let (api, asked) = fake_klipy().await;
    let found = klipy(&api).search("happy cat", 2, &viewer()).await.unwrap();

    let (path, q) = asked.lock().unwrap()[0].clone();
    assert_eq!(path, "search");
    assert_eq!(q["q"], "happy cat");
    assert_eq!(q["page"], "2");
    assert_eq!(q["customer_id"], viewer().as_str());
    assert_eq!(q["content_filter"], "medium");

    assert!(found.has_more);
    assert_eq!(
        found.gifs.len(),
        1,
        "items without the files we need are left out"
    );
    let gif = &found.gifs[0];
    assert_eq!(gif.id, "happy-cat");
    assert_eq!(gif.title, "Title of happy-cat");
    assert_eq!(
        gif.preview.url,
        "https://static.example.test/happy-cat/sm.webp"
    );
    assert_eq!((gif.preview.width, gif.preview.height), (220, 220));
    assert_eq!(
        gif.full.url,
        "https://static.example.test/happy-cat/hd.webp"
    );
    assert_eq!(
        gif.still.url,
        "https://static.example.test/happy-cat/sm.jpg"
    );
}

#[tokio::test]
async fn trending_has_no_query() {
    let (api, asked) = fake_klipy().await;
    let found = klipy(&api).trending(1, &viewer()).await.unwrap();
    let (path, q) = asked.lock().unwrap()[0].clone();
    assert_eq!(path, "trending");
    assert!(q.get("q").is_none());
    assert_eq!(found.gifs[0].id, "wave");
    assert!(!found.has_more);
}

#[tokio::test]
async fn a_gif_is_looked_up_by_its_slug() {
    let (api, _) = fake_klipy().await;
    let k = klipy(&api);
    assert_eq!(
        k.lookup("happy-cat").await.unwrap().unwrap().id,
        "happy-cat"
    );
    assert!(k.lookup("no-such-gif").await.unwrap().is_none());
}

#[tokio::test]
async fn a_slug_from_a_search_finds_its_gif() {
    let (api, _) = fake_klipy().await;
    let k = klipy(&api);
    let found = k.lookup("happy-cat--s3arch").await.unwrap().expect("found");
    assert_eq!(found.id, "happy-cat");
    assert!(
        k.lookup("other-cat--s3arch").await.unwrap().is_none(),
        "only the GIF asked for"
    );
}

#[tokio::test]
async fn sending_one_is_reported_with_the_search_that_found_it() {
    let (api, asked) = fake_klipy().await;
    klipy(&api)
        .shared("happy-cat", Some("happy cat"), &viewer())
        .await
        .unwrap();
    let (path, body) = asked.lock().unwrap()[0].clone();
    assert_eq!(path, "share/happy-cat");
    assert_eq!(body["customer_id"], viewer().as_str());
    assert_eq!(body["q"], "happy cat");
}

#[tokio::test]
async fn errors_never_carry_the_app_key() {
    let (api, _) = fake_klipy().await;
    let failed = klipy(&format!("{api}/broken"))
        .trending(1, &viewer())
        .await
        .unwrap_err();
    assert!(!format!("{failed:#}").contains(KEY), "{failed:#}");
    // Nothing listens on port 9: a connection error, which names the URL by default.
    let unreachable = klipy("http://127.0.0.1:9")
        .search("cat", 1, &viewer())
        .await
        .unwrap_err();
    assert!(!format!("{unreachable:#}").contains(KEY), "{unreachable:#}");
    assert!(!format!("{unreachable:?}").contains(KEY));
}
