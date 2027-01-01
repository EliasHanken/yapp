//! Asking YouTube what a video is called and whose it is, over the `oembed` answers it gives
//! without a key.
//!
//! This server calls out because of what people write, so (T89): the address is a constant
//! with a checked id behind it ([`Video`]), names resolve through the guard that refuses
//! private addresses, no redirect is followed, and an answer is cut off at a size and a time.
//! Of the answer only the title and the channel's name are read, never the addresses or the
//! page in it, and each is one bounded line of plain text with nothing hidden.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use yapp_domain::only_whats_drawn;

use super::links::Video;
use crate::apps::guard::GuardedResolver;
use crate::link_cards::github::read_bounded;
use crate::webhooks::github::line;

/// Where YouTube answers.
pub const SITE_URL: &str = "https://www.youtube.com";
/// The whole of one request and its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of an answer that's read.
const MAX_ANSWER: usize = 64 * 1024;
/// The most characters of a title. YouTube allows 100.
const MAX_TITLE: usize = 200;
const MAX_CHANNEL: usize = 100;

/// What YouTube said about a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    Shows(About),
    /// It doesn't have it, or not for everyone: a private, deleted or mistyped one, or one its
    /// owner lets nobody show elsewhere.
    Nothing,
    /// It didn't say: unreachable, broken, or an answer that isn't one.
    NoAnswer,
    /// This server asked too much.
    TooMuch,
}

/// A video as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct About {
    pub(super) title: String,
    /// Whose it is; empty if YouTube doesn't say.
    pub(super) channel: String,
}

/// Asks YouTube, without a key: it sees this server and which video, never who linked it,
/// who reads it or where.
#[derive(Debug, Clone)]
pub(super) struct Asking {
    site: String,
    http: reqwest::Client,
}

impl Asking {
    /// For YouTube at `site`: [`SITE_URL`], or a stand-in on this machine.
    pub(super) fn new(site: &str) -> anyhow::Result<Self> {
        let http = crate::tls::service_client_builder(CALL_TIMEOUT)?
            .dns_resolver(Arc::new(GuardedResolver { development: false }))
            .https_only(site.starts_with("https://"))
            .build()?;
        Ok(Asking {
            site: site.trim_end_matches('/').to_owned(),
            http,
        })
    }

    pub(super) async fn about(&self, video: &Video) -> Said {
        let page = format!("https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{}", video.id);
        let asked = (self.http)
            .get(format!("{}/oembed?url={page}&format=json", self.site))
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, "yapp-server")
            .send();
        match asked.await {
            Ok(response) => said(response).await,
            Err(e) => {
                tracing::debug!(error = %e.without_url(), "asking YouTube failed");
                Said::NoAnswer
            }
        }
    }
}

async fn said(response: Response) -> Said {
    match response.status() {
        StatusCode::OK => {}
        StatusCode::TOO_MANY_REQUESTS => return Said::TooMuch,
        StatusCode::BAD_REQUEST
        | StatusCode::UNAUTHORIZED
        | StatusCode::FORBIDDEN
        | StatusCode::NOT_FOUND
        | StatusCode::GONE
        | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => return Said::Nothing,
        // A redirect, too: it says nothing about the video.
        status => {
            tracing::debug!(%status, "YouTube didn't answer about a video");
            return Said::NoAnswer;
        }
    }
    let Some(body) = read_bounded(response, MAX_ANSWER).await else {
        return Said::NoAnswer;
    };
    match serde_json::from_slice::<Answer>(&body) {
        Ok(answer) => match seen(&answer.title, MAX_TITLE) {
            title if title.is_empty() => Said::Nothing,
            title => Said::Shows(About {
                title,
                channel: seen(&answer.author_name, MAX_CHANNEL),
            }),
        },
        Err(e) => {
            tracing::debug!(error = %e, "YouTube's answer isn't one we know");
            Said::NoAnswer
        }
    }
}

/// `text` as one line of at most `max` characters; empty if it has nothing anyone could see,
/// like a row of blank letters (U+3164).
fn seen(text: &str, max: usize) -> String {
    let line = line(text, max);
    let blank = |c: char| c.is_whitespace() || c == '\u{2800}';
    match only_whats_drawn(&line).chars().all(blank) {
        true => String::new(),
        false => line,
    }
}

/// The parts of an answer that are read.
#[derive(Deserialize)]
struct Answer {
    title: String,
    #[serde(default)]
    author_name: String,
}
