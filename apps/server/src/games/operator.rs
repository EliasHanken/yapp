//! `yapp-server admin games`: approving a game, for whoever runs the server. They look at its
//! files, its licence, and where its pictures, sounds and fonts come from first; nothing here
//! can tell.
//!
//! A game is a folder with an `index.html` and a note, [`NOTE`]:
//!
//! ```toml
//! name = "2048"
//! maker = "Gabriele Cirulli"
//! version = "478b6ec"
//! licence = "MIT"
//! # You played it with the keyboard alone.
//! by_keyboard = true
//! # The id of the app whose program serves it, if it has one. Its developer registered it here.
//! app = "com.example.blocks"
//! ```

use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, ensure};
use axum::body::Bytes;
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{GameId, GameLabel, MAX_GAMES};
use yapp_protocol::games::GameDto;
use yapp_web_game::package;
use yapp_web_game::page::RULES;

use crate::storage::{ObjectStore, PutLimits};

/// The note beside a game's files.
pub const NOTE: &str = "yapp-game.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    name: GameLabel,
    maker: GameLabel,
    version: GameLabel,
    licence: GameLabel,
    #[serde(default)]
    by_keyboard: bool,
    app: Option<String>,
}

/// A game that people can play now.
#[derive(Debug, PartialEq, Eq)]
pub struct Added {
    pub name: GameLabel,
    pub version: GameLabel,
    /// The version it takes the place of.
    pub instead_of: Option<String>,
    pub files: usize,
    pub size: usize,
    pub digest: String,
    /// The app whose program serves it, and who registered that here. Nobody did if it's one of
    /// YAPP's own, which come with the server.
    pub program: Option<(String, Option<String>)>,
    /// Files that stayed out of the package.
    pub left_out: Vec<String>,
}

/// Approve the game in `folder`. One with the same name and maker gets this version, and what
/// it kept for people stays; another maker's is refused.
pub async fn add(pool: &PgPool, store: &ObjectStore, folder: &Path) -> anyhow::Result<Added> {
    let note = std::fs::read_to_string(folder.join(NOTE))
        .with_context(|| format!("reading {NOTE} in {}", folder.display()))?;
    let note: Note = toml::from_str(&note).with_context(|| format!("in {NOTE}"))?;
    let program = match &note.app {
        Some(id) => Some(app_of(pool, id).await?),
        None => None,
    };
    let app = program.as_ref().map(|(app, _)| *app);
    let mut packed = package::pack(folder, &RULES)?;
    packed.left_out.retain(|file| file != NOTE);
    let digest = package::digest(&packed.bytes);
    let size = packed.bytes.len();
    let stored = Uuid::now_v7();
    let body = futures_util::stream::iter([Ok::<_, Infallible>(Bytes::from(packed.bytes))]);
    let limits = PutLimits {
        max_bytes: RULES.max_bytes,
        idle: Duration::from_secs(30),
    };
    let received = store
        .receive(&stored.to_string(), body, limits, async |_, _| {
            anyhow::Ok(())
        })
        .await?;
    let (name, version) = (note.name.clone(), note.version.clone());
    let row = (pool.clone(), digest.clone(), i64::try_from(size)?);
    let before = received
        .keep(move |()| async move {
            let (pool, digest, size) = row;
            record(&pool, &note, app, stored, size, &digest).await
        })
        .await?;
    let mut instead_of = None;
    if let Some((package, version)) = before {
        instead_of = Some(version);
        delete(store, package).await;
    }
    Ok(Added {
        name,
        version,
        instead_of,
        files: packed.files,
        size,
        digest,
        program: program.map(|(_, program)| program),
        left_out: packed.left_out,
    })
}

/// The app registered here as `id`, to name with who registered it: whoever approves the game
/// approves that this app's program hears what people do in it.
async fn app_of(pool: &PgPool, id: &str) -> anyhow::Result<(Uuid, (String, Option<String>))> {
    let app: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT a.id, u.username FROM apps a LEFT JOIN users u ON u.id = a.developer_id \
         WHERE a.manifest_id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let (app, developer) = app.with_context(|| {
        if id.starts_with(yapp_protocol::official::ID_PREFIX) {
            return format!(
                "no app {id:?} here: this server doesn't run the bots that come with it"
            );
        }
        format!("no app {id:?} here: its developer has to register it on this server first")
    })?;
    Ok((app, (id.to_owned(), developer)))
}

/// Write the game down. Returns the package and version it had until now.
async fn record(
    pool: &PgPool,
    note: &Note,
    app: Option<Uuid>,
    package: Uuid,
    size: i64,
    digest: &str,
) -> anyhow::Result<Option<(Uuid, String)>> {
    let mut tx = pool.begin().await?;
    // One at a time, so that two can't both be the last one there is room for.
    sqlx::query("LOCK TABLE games IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let before: Option<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT id, package, version, maker FROM games WHERE lower(name) = lower($1)",
    )
    .bind(note.name.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    // Another game would read what people had saved in this one.
    if let Some((.., maker)) = &before {
        ensure!(
            maker == note.maker.as_str(),
            "{} here is by {maker}: if this is another game, remove that one first, or give \
             this one another name",
            note.name
        );
    }
    if before.is_none() {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM games")
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            count < MAX_GAMES as i64,
            "a server offers at most {MAX_GAMES} games: remove one first"
        );
    }
    let id = before.as_ref().map_or_else(Uuid::now_v7, |(id, ..)| *id);
    // Its people would trust the other page as they do ours.
    if let Some(official) =
        (note.app.as_deref()).filter(|app| app.starts_with(yapp_protocol::official::ID_PREFIX))
    {
        let other: Option<String> =
            sqlx::query_scalar("SELECT name FROM games WHERE app_id = $1 AND id <> $2")
                .bind(app)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(other) = other {
            anyhow::bail!(
                "{official} comes with this server and already runs {other}, and it runs only one \
                 game: remove {other} first, or take `app` out of this one's {NOTE}"
            );
        }
    }
    sqlx::query(
        "INSERT INTO games \
             (id, name, maker, version, licence, kind, by_keyboard, package, size, digest, \
              app_id) \
         VALUES ($1, $2, $3, $4, $5, 'web', $6, $7, $8, $9, $10) \
         ON CONFLICT (id) DO UPDATE SET \
             name = excluded.name, maker = excluded.maker, version = excluded.version, \
             licence = excluded.licence, by_keyboard = excluded.by_keyboard, \
             package = excluded.package, size = excluded.size, digest = excluded.digest, \
             app_id = excluded.app_id, \
             approved_at = now()",
    )
    .bind(id)
    .bind(note.name.as_str())
    .bind(note.maker.as_str())
    .bind(note.version.as_str())
    .bind(note.licence.as_str())
    .bind(note.by_keyboard)
    .bind(package)
    .bind(size)
    .bind(digest)
    .bind(app)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(before.map(|(_, package, version, _)| (package, version)))
}

/// Take the game called `name` away. Apps delete what it kept when they next read the list.
/// `None` if there is none.
pub async fn remove(
    pool: &PgPool,
    store: &ObjectStore,
    name: &str,
) -> anyhow::Result<Option<GameId>> {
    let row: Option<(Uuid, Uuid)> =
        sqlx::query_as("DELETE FROM games WHERE lower(name) = lower($1) RETURNING id, package")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    let Some((id, package)) = row else {
        return Ok(None);
    };
    delete(store, package).await;
    Ok(Some(GameId::from_uuid(id)))
}

/// What [`add`] did, to print.
pub fn describe_added(added: &Added) -> String {
    let mut text = format!(
        "{} {}: {} files, {} KB, {}\n",
        added.name,
        added.version,
        added.files,
        added.size.div_ceil(1024),
        added.digest
    );
    if let Some(version) = &added.instead_of {
        let _ = writeln!(text, "instead of {version}; what people had saved stays");
    }
    if let Some((app, developer)) = &added.program {
        let _ = match developer {
            None => writeln!(
                text,
                "its program is the app {app}, which comes with this server. It runs beside it, \
                 and hears what people do in this game in a community that added it"
            ),
            Some(developer) => writeln!(
                text,
                "its program is the app {app}, registered by {developer}. It runs on the computer of \
             whoever adds that app to a community, and hears what people there do in this game"
            ),
        };
    }
    for file in &added.left_out {
        let _ = writeln!(text, "left out: {}", file.escape_debug());
    }
    text
}

/// The approved games, to print.
pub fn describe(games: &[GameDto]) -> String {
    if games.is_empty() {
        return "no games\n".into();
    }
    games.iter().fold(String::new(), |mut text, game| {
        let _ = writeln!(
            text,
            "{} {} by {}, {}, {} KB, {}",
            game.name,
            game.version,
            game.maker,
            game.licence,
            game.size.div_ceil(1024),
            game.digest
        );
        text
    })
}

/// Delete a package that no game has any more. One left behind can't be reached.
async fn delete(store: &ObjectStore, package: Uuid) {
    let key = package.to_string();
    if let Err(e) = store.delete(&key).await {
        tracing::warn!(error = %e, file = %store.path(&key).display(), "deleting a game's package failed");
    }
}
