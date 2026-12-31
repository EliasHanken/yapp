//! Games that come with the server (ADR-0021, point 2). An official bot that serves a game's
//! tables brings the game's page, both from the build that runs. So nobody approves the page by
//! hand, and an update of the server, or a step back to an older one, brings the page that fits
//! its bot.
//!
//! [`ship_all`] puts them in at each start, while the official bots are on. It leaves a game
//! alone that isn't ours, though it has the name or the bot, and one that whoever runs the
//! server took away ([`super::operator::remove`]) until they put it back ([`switch_on`]). What
//! goes wrong is logged: the server starts, with the page from before.
//!
//! Such a game is offered and played only in communities that added its bot and where that runs
//! ([`super::list_for`], [`super::seats`]).

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, ensure};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::ChannelId;
pub use yapp_official_bots::Page;
use yapp_web_game::package;
use yapp_web_game::page::RULES;

use super::operator::{Added, Note, Whence, put};
use crate::app::AppState;
use crate::apps::live::{app_live, installation_live};
use crate::storage::ObjectStore;

/// How long the server's start waits for one page.
pub const AT_MOST: Duration = Duration::from_secs(30);

/// The digest of each page this program carries, by the id of its bot.
#[derive(Debug, Default)]
pub struct Digests(HashMap<&'static str, String>);

impl Digests {
    /// Those of `pages`. One that can't be packed has none, so nothing passes for it.
    pub fn of(pages: &[Page]) -> Digests {
        let digest = |page: &Page| {
            let packed = package::pack_held(page.files, &RULES).ok()?;
            Some((page.app, package::digest(&packed.bytes)))
        };
        Digests(pages.iter().filter_map(digest).collect())
    }

    /// Whether a game with the package `digest` is the page built into this program for the bot
    /// it has. `official` is the id of its program's app, from the database and only if the
    /// server registered that app itself and it runs. Apps trust such a page with more (`comes_with_server`),
    /// so neither a name nor anything else a note claims may count here.
    pub(super) fn is_ours(&self, official: Option<&str>, digest: &str) -> bool {
        official.and_then(|app| self.0.get(app)) == Some(&digest.to_owned())
    }
}

/// Whether the official `app` was added to the community of `channel` and runs there: its game is
/// played only there, as nothing would answer elsewhere.
pub(super) async fn is_added(
    conn: &mut PgConnection,
    app: Uuid,
    channel: ChannelId,
) -> sqlx::Result<bool> {
    let added = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN channels c ON c.workspace_id = i.workspace_id \
         WHERE i.app_id = $1 AND c.id = $2 AND ",
        installation_live!(),
        ")",
    ));
    let added = added.bind(app).bind(channel.as_uuid());
    added.fetch_one(conn).await
}

/// Put in the page of each official bot this program carries. Called at the start, once the bots
/// are registered and if they run, with [`AT_MOST`] for each.
pub async fn ship_all(state: &AppState, at_most: Duration) {
    let bots = &state.config.official_bots;
    let carried = |page: &&Page| bots.carried.iter().any(|m| m.id().as_str() == page.app);
    for page in bots.pages.iter().filter(carried) {
        let app = page.app;
        let shipping = ship(&state.pool, &state.objects, page);
        match tokio::time::timeout(at_most, shipping).await {
            Ok(Ok(Some(added))) => {
                tracing::info!(%app, game = %added.name, version = %added.version, digest = %added.digest, "the game that comes with this server is put in");
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => {
                tracing::error!(%app, error = %format!("{e:#}"), "the game that comes with this server isn't put in");
            }
            Err(_) => {
                tracing::error!(%app, "putting in the game that comes with this server takes too long: the start goes on, and it's offered once it's in");
            }
        }
    }
}

/// Offer the game of `page` as it is there. `None`: it is already, or it's switched off.
pub async fn ship(
    pool: &PgPool,
    store: &ObjectStore,
    page: &Page,
) -> anyhow::Result<Option<Added>> {
    let note = Note::parse(page.note)?;
    ensure!(
        note.app.as_deref() == Some(page.app),
        "its note doesn't name its bot, {}",
        page.app
    );
    if switched_off(pool).await?.iter().any(|app| app == page.app) {
        tracing::info!(
            app = page.app,
            "the game that comes with this server is switched off"
        );
        return Ok(None);
    }
    // Not somebody's own app that had the id first, nor one that was taken from everybody.
    let app: Option<Uuid> = sqlx::query_scalar(concat!(
        "SELECT a.id FROM apps a WHERE a.manifest_id = $1 AND a.official AND ",
        app_live!(),
    ))
    .bind(page.app)
    .fetch_optional(pool)
    .await?;
    let app = app.with_context(|| format!("this server doesn't run its bot, {}", page.app))?;
    let packed = package::pack_held(page.files, &RULES)?;
    if is_there(pool, store, &note, app, &package::digest(&packed.bytes)).await? {
        return Ok(None);
    }
    let program = Some((app, (page.app.to_owned(), None)));
    let added = put(pool, store, note, program, packed, Whence::Shipped).await?;
    Ok(Some(added))
}

/// Whether the game of `app` is what `note` and `digest` say, and its package is there.
async fn is_there(
    pool: &PgPool,
    store: &ObjectStore,
    note: &Note,
    app: Uuid,
    digest: &str,
) -> anyhow::Result<bool> {
    let package: Option<Uuid> = sqlx::query_scalar(
        "SELECT package FROM games WHERE app_id = $1 AND digest = $2 AND name = $3 \
         AND maker = $4 AND version = $5 AND licence = $6 AND by_keyboard = $7 \
         AND places IS NOT DISTINCT FROM $8",
    )
    .bind(app)
    .bind(digest)
    .bind(note.name.as_str())
    .bind(note.maker.as_str())
    .bind(note.version.as_str())
    .bind(note.licence.as_str())
    .bind(note.by_keyboard)
    .bind(note.places.map(i16::from))
    .fetch_optional(pool)
    .await?;
    Ok(match package {
        Some(package) => store.open(&package.to_string()).await?.is_some(),
        None => false,
    })
}

/// Bring back the game called `name` of those that come with this program, now and from now on.
/// `None` if it's there already.
pub async fn switch_on(
    pool: &PgPool,
    store: &ObjectStore,
    pages: &[Page],
    name: &str,
) -> anyhow::Result<Option<Added>> {
    let page = pages
        .iter()
        .find(|page| short(page.app).eq_ignore_ascii_case(name));
    let page = page.with_context(|| {
        let all: Vec<_> = pages.iter().map(|page| short(page.app)).collect();
        format!(
            "no game {name:?} comes with this server, only: {}",
            all.join(", ")
        )
    })?;
    sqlx::query("DELETE FROM shipped_games_off WHERE app = $1")
        .bind(page.app)
        .execute(pool)
        .await?;
    ship(pool, store, page).await
}

/// The bots of the games that whoever runs the server took away.
pub async fn switched_off(pool: &PgPool) -> anyhow::Result<Vec<String>> {
    let off = sqlx::query_scalar("SELECT app FROM shipped_games_off ORDER BY app");
    Ok(off.fetch_all(pool).await?)
}

/// What a game is called to [`switch_on`]: its bot's id without what they all begin with.
pub fn short(app: &str) -> &str {
    app.strip_prefix(yapp_protocol::official::ID_PREFIX)
        .unwrap_or(app)
}
