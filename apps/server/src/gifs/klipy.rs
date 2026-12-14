//! The Klipy adapter of the GIF port (https://docs.klipy.com). Klipy puts the app key in
//! the URL path, so errors here never carry a URL: the key must not reach the logs.

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use yapp_protocol::http::{GifDto, GifFileDto};

use super::{GifPage, GifProvider, Viewer};
use crate::ports::BoxFuture;

/// Where Klipy's API is.
pub const API_URL: &str = "https://api.klipy.com";
const CALL_TIMEOUT: Duration = Duration::from_secs(8);
/// GIFs per page (Klipy allows 8 to 50).
const PER_PAGE: u32 = 24;

/// The app key Klipy issued: never printed.
#[derive(Clone)]
pub struct AppKey(String);

impl AppKey {
    pub fn new(key: String) -> Self {
        AppKey(key)
    }
}

impl fmt::Debug for AppKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppKey(<redacted>)")
    }
}

/// How to reach Klipy.
#[derive(Debug, Clone)]
pub struct KlipyConfig {
    /// [`API_URL`], or a stand-in in tests.
    pub api_url: String,
    pub app_key: AppKey,
    /// Klipy's safety filter: `off`, `low`, `medium` or `high`.
    pub content_filter: String,
}

/// Klipy, as a [`GifProvider`].
pub struct Klipy {
    config: KlipyConfig,
    http: reqwest::Client,
}

impl fmt::Debug for Klipy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Klipy")
            .field("config", &self.config)
            .finish()
    }
}

impl Klipy {
    pub fn new(config: KlipyConfig) -> anyhow::Result<Self> {
        if !["off", "low", "medium", "high"].contains(&config.content_filter.as_str()) {
            anyhow::bail!("the GIF content filter is one of off, low, medium or high");
        }
        // The key is in the path: it goes to the configured server only.
        let http = crate::tls::service_client(CALL_TIMEOUT)?;
        Ok(Klipy { config, http })
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/api/v1/{}/gifs/{path}",
            self.config.api_url.trim_end_matches('/'),
            self.config.app_key.0
        )
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> anyhow::Result<Reply> {
        let mut url = reqwest::Url::parse(&self.url(path))
            .map_err(|_| anyhow::anyhow!("the Klipy API address isn't a URL"))?;
        url.query_pairs_mut().extend_pairs(query);
        let resp = self.http.get(url).send().await.map_err(without_url)?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("Klipy answered {status} to {path}");
        }
        resp.json().await.map_err(without_url)
    }

    async fn page(
        &self,
        path: &str,
        mut query: Vec<(&str, String)>,
        page: u32,
        viewer: &Viewer,
    ) -> anyhow::Result<GifPage> {
        query.extend([
            ("page", page.to_string()),
            ("per_page", PER_PAGE.to_string()),
            ("customer_id", viewer.as_str().to_owned()),
            ("content_filter", self.config.content_filter.clone()),
            ("format_filter", "webp,gif,jpg".to_owned()),
        ]);
        let reply = self.get(path, &query).await?;
        Ok(GifPage {
            gifs: reply.data.data.iter().filter_map(Item::gif).collect(),
            has_more: reply.data.has_next,
        })
    }
}

/// `e` without the URL it was about, which holds the app key.
fn without_url(e: reqwest::Error) -> anyhow::Error {
    anyhow::Error::new(e.without_url())
}

impl GifProvider for Klipy {
    fn name(&self) -> &str {
        "KLIPY"
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(self.page("search", vec![("q", query.to_owned())], page, viewer))
    }

    fn trending<'a>(
        &'a self,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>> {
        Box::pin(self.page("trending", Vec::new(), page, viewer))
    }

    fn lookup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, anyhow::Result<Option<GifDto>>> {
        Box::pin(async move {
            let reply = self.get("items", &[("slugs", id.to_owned())]).await?;
            Ok(reply
                .data
                .data
                .iter()
                .find(|item| plain_slug(&item.slug) == plain_slug(id))
                .and_then(Item::gif))
        })
    }

    fn shared<'a>(
        &'a self,
        id: &'a str,
        query: Option<&'a str>,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let path = format!("share/{}", urlencoding_segment(id));
            let body = json!({
                "customer_id": viewer.as_str(),
                "q": query.unwrap_or_default(),
            });
            let resp = self
                .http
                .post(self.url(&path))
                .json(&body)
                .send()
                .await
                .map_err(without_url)?;
            let status = resp.status();
            if !status.is_success() {
                anyhow::bail!("Klipy answered {status} to share");
            }
            Ok(())
        })
    }
}

/// `id` safe as one path segment: Klipy's slugs are letters, digits, `-` and `_`, and
/// anything else is dropped rather than sent.
/// A slug without the suffix a search adds to it (`happy-cat--s3arch` is `happy-cat`):
/// a lookup answers with the plain slug.
fn plain_slug(slug: &str) -> &str {
    slug.split_once("--").map_or(slug, |(plain, _)| plain)
}

fn urlencoding_segment(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

#[derive(Deserialize)]
struct Reply {
    data: ReplyPage,
}

#[derive(Deserialize)]
struct ReplyPage {
    #[serde(default)]
    data: Vec<Item>,
    #[serde(default)]
    has_next: bool,
}

#[derive(Deserialize)]
struct Item {
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    file: Sizes,
}

/// A GIF's files by size (`hd`, `md`, `sm`, `xs`), then format.
#[derive(Deserialize, Default)]
struct Sizes {
    hd: Option<Formats>,
    md: Option<Formats>,
    sm: Option<Formats>,
    xs: Option<Formats>,
}

#[derive(Deserialize, Default)]
struct Formats {
    webp: Option<File>,
    gif: Option<File>,
    jpg: Option<File>,
}

#[derive(Deserialize, Clone)]
struct File {
    url: String,
    width: u32,
    height: u32,
    #[serde(default)]
    size: u64,
}

impl File {
    fn dto(&self) -> GifFileDto {
        GifFileDto {
            url: self.url.clone(),
            width: self.width,
            height: self.height,
            size: self.size,
        }
    }
}

impl Item {
    /// As a [`GifDto`]: WebP where there is one (the smallest animated format the app
    /// plays), else GIF. Items without the files we need are left out.
    fn gif(&self) -> Option<GifDto> {
        let f = &self.file;
        let animated = |s: &Option<Formats>| {
            s.as_ref()
                .and_then(|s| s.webp.clone().or_else(|| s.gif.clone()))
        };
        let still = |s: &Option<Formats>| s.as_ref().and_then(|s| s.jpg.clone());
        let preview = animated(&f.sm).or_else(|| animated(&f.xs))?;
        let full = animated(&f.hd)
            .or_else(|| animated(&f.md))
            .unwrap_or_else(|| preview.clone());
        let still = still(&f.sm)
            .or_else(|| still(&f.xs))
            .or_else(|| still(&f.md))?;
        Some(GifDto {
            id: self.slug.clone(),
            title: self.title.clone(),
            preview: preview.dto(),
            full: full.dto(),
            still: still.dto(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_never_prints() {
        let config = KlipyConfig {
            api_url: API_URL.into(),
            app_key: AppKey::new("hunter2-key".into()),
            content_filter: "medium".into(),
        };
        assert!(!format!("{config:?}").contains("hunter2"));
        let klipy = Klipy::new(config).unwrap();
        assert!(!format!("{klipy:?}").contains("hunter2"));
    }

    #[test]
    fn only_known_content_filters() {
        let config = |f: &str| KlipyConfig {
            api_url: API_URL.into(),
            app_key: AppKey::new("k".into()),
            content_filter: f.into(),
        };
        assert!(Klipy::new(config("high")).is_ok());
        assert!(Klipy::new(config("none")).is_err());
    }

    #[test]
    fn a_slug_stays_one_path_segment() {
        assert_eq!(urlencoding_segment("cat-AbC_1"), "cat-AbC_1");
        assert_eq!(urlencoding_segment("../../x?y=1"), "xy1");
    }
}
