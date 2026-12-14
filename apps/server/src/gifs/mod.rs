//! GIF search (M1.5 slice 6), as a port: YAPP's rules live here, and a [`GifProvider`]
//! adapter speaks to one GIF service.
//!
//! The app never talks to the provider: it asks us, and we ask the provider on its
//! behalf. The provider sees an anonymous id per person ([`Viewer`]) and the words
//! searched, never who is searching. Searches are checked and rate limited before the
//! provider is asked.
//!
//! Adapters: [`klipy`]. A provider's results are shown on their own, never mixed with
//! other sources (Klipy's terms ask this, and it keeps attribution honest).

pub mod klipy;

use std::fmt;
use std::sync::Arc;

use hmac::{KeyInit, Mac};
use tokio::sync::OnceCell;
use yapp_domain::UserId;
use yapp_protocol::http::{GifDto, GifPageDto};

use crate::error::AppError;
use crate::ports::BoxFuture;

/// The longest search, in characters.
pub const MAX_QUERY_CHARS: usize = 100;
/// The furthest page anyone may ask for: deep paging only spends the provider's quota.
pub const MAX_PAGE: u32 = 50;

/// What a GIF service must do for YAPP. Adapters translate; the rules are in this module.
pub trait GifProvider: Send + Sync + fmt::Debug {
    /// The provider's name, for the attribution its terms ask for.
    fn name(&self) -> &str;

    /// Page `page` (from 1) of GIFs matching `query`.
    fn search<'a>(
        &'a self,
        query: &'a str,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>>;

    /// Page `page` (from 1) of GIFs trending now.
    fn trending<'a>(
        &'a self,
        page: u32,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<GifPage>>;

    /// The GIF with this id, if the provider has it.
    fn lookup<'a>(&'a self, id: &'a str) -> BoxFuture<'a, anyhow::Result<Option<GifDto>>>;

    /// Tell the provider a GIF was sent (found by `query`, or trending without one), if
    /// it wants to know.
    fn shared<'a>(
        &'a self,
        id: &'a str,
        query: Option<&'a str>,
        viewer: &'a Viewer,
    ) -> BoxFuture<'a, anyhow::Result<()>>;
}

/// One page from a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifPage {
    pub gifs: Vec<GifDto>,
    pub has_more: bool,
}

/// The anonymous id a GIF provider sees for one person: the same on all their devices,
/// different for different people, and not linkable to who they are without a key
/// that never leaves this server.
#[derive(Clone, PartialEq, Eq)]
pub struct Viewer(String);

impl Viewer {
    /// `user`'s id under `key` (the server's, from [`crate::server_keys`]).
    pub fn of(user: UserId, key: &[u8; 32]) -> Viewer {
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key)
            .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
        mac.update(user.to_string().as_bytes());
        let digest = mac.finalize().into_bytes();
        // 128 bits: plenty to keep people apart, and nothing more than an id.
        Viewer(digest[..16].iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Viewer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Viewer(..)")
    }
}

/// What `GET /v1/gifs/...` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Browse {
    Search(String),
    Trending,
}

/// GIF search as this server offers it: a provider, and the key behind [`Viewer`]s.
#[derive(Debug)]
pub struct Gifs {
    provider: Arc<dyn GifProvider>,
    viewer_key: OnceCell<[u8; 32]>,
}

impl Gifs {
    pub fn new(provider: Arc<dyn GifProvider>) -> Self {
        Gifs {
            provider,
            viewer_key: OnceCell::new(),
        }
    }

    /// One page of `what` for `user`. Odd requests are refused before the provider is
    /// asked; a provider that fails is reported as unavailable.
    pub async fn page(
        &self,
        pool: &sqlx::PgPool,
        user: UserId,
        what: &Browse,
        page: u32,
    ) -> Result<GifPageDto, AppError> {
        if !(1..=MAX_PAGE).contains(&page) {
            return Err(AppError::InvalidRequest(format!(
                "page must be from 1 to {MAX_PAGE}"
            )));
        }
        let query = match what {
            Browse::Search(q) => Some(checked_query(q)?),
            Browse::Trending => None,
        };
        let viewer = self.viewer(pool, user).await?;
        let found = match query {
            Some(query) => self.provider.search(query, page, &viewer).await,
            None => self.provider.trending(page, &viewer).await,
        }
        .map_err(|e| {
            tracing::warn!(error = %e, provider = self.provider.name(), "GIF provider failed");
            AppError::Unavailable("GIF search isn't answering right now")
        })?;
        Ok(GifPageDto {
            provider: self.provider.name().to_owned(),
            gifs: found.gifs,
            next_page: found.has_more.then_some(page + 1),
        })
    }

    async fn viewer(&self, pool: &sqlx::PgPool, user: UserId) -> Result<Viewer, AppError> {
        let key = self
            .viewer_key
            .get_or_try_init(|| crate::server_keys::key(pool, "gif-viewer"))
            .await?;
        Ok(Viewer::of(user, key))
    }
}

/// `query` trimmed, if it's something to search for.
fn checked_query(query: &str) -> Result<&str, AppError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(AppError::InvalidRequest("search for something".into()));
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "searches are at most {MAX_QUERY_CHARS} characters"
        )));
    }
    Ok(query)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_depends_on_the_person_and_the_key() {
        let (a, b) = (UserId::new(), UserId::new());
        let (k1, k2) = ([1u8; 32], [2u8; 32]);
        assert_eq!(Viewer::of(a, &k1), Viewer::of(a, &k1));
        assert_ne!(Viewer::of(a, &k1), Viewer::of(b, &k1));
        assert_ne!(Viewer::of(a, &k1), Viewer::of(a, &k2));
        let shown = format!("{:?}", Viewer::of(a, &k1));
        assert!(!shown.contains(Viewer::of(a, &k1).as_str()));
    }

    #[test]
    fn queries_are_trimmed_and_bounded() {
        assert_eq!(checked_query("  cat  ").unwrap(), "cat");
        assert!(checked_query("   ").is_err());
        assert!(checked_query(&"é".repeat(MAX_QUERY_CHARS)).is_ok());
        assert!(checked_query(&"é".repeat(MAX_QUERY_CHARS + 1)).is_err());
    }
}
