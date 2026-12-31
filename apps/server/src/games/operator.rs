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
//! # How many can play at one table, 1 to 16, if there's a number.
//! places = 2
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
use yapp_official_bots::Page;
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_protocol::games::GameDto;
use yapp_web_game::package::{self, Packed};
use yapp_web_game::page::RULES;

use super::shipped::short;
use super::{copies, exports};
use crate::storage::{ObjectStore, PutLimits, Received};

/// The note beside a game's files.
pub const NOTE: &str = "yapp-game.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Note {
    pub name: GameLabel,
    pub maker: GameLabel,
    pub version: GameLabel,
    pub licence: GameLabel,
    #[serde(default)]
    pub by_keyboard: bool,
    pub places: Option<u8>,
    pub app: Option<String>,
}

impl Note {
    pub fn parse(text: &str) -> anyhow::Result<Note> {
        let note: Note = toml::from_str(text).with_context(|| format!("in {NOTE}"))?;
        let most = MOST_AT_A_TABLE;
        ensure!(
            (note.places).is_none_or(|n| (1..=most).contains(&usize::from(n))),
            "in {NOTE}: `places` is how many can play at one table, 1 to {most}"
        );
        Ok(note)
    }
}

/// Who says that a game is offered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Whence {
    /// Whoever runs the server, who looked at the folder.
    Folder,
    /// It comes with the server ([`super::shipped`]).
    Shipped,
}

/// What to do about files that a web game has no use for, [`NOTE`] aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoUse {
    /// Refuse the game and name them: it may need them.
    Refuse,
    /// Go on without them, as whoever runs the server said.
    LeaveOut,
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
/// it kept for people stays; another maker's is refused. `no_use`: what to do about files that a
/// web game has no use for.
pub async fn add(
    pool: &PgPool,
    store: &ObjectStore,
    folder: &Path,
    no_use: NoUse,
) -> anyhow::Result<Added> {
    let note = std::fs::read_to_string(folder.join(NOTE))
        .with_context(|| format!("reading {NOTE} in {}", folder.display()))?;
    let note = Note::parse(&note)?;
    let program = match &note.app {
        Some(id) => Some(app_of(pool, id).await?),
        None => None,
    };
    let packed = exports::pack(folder, &RULES, no_use)?;
    put(pool, store, note, program, packed, Whence::Folder).await
}

/// An app, and what to say of it: its id, and who registered it.
type ItsProgram = (Uuid, (String, Option<String>));

/// Keep what is `packed` and offer it as `note` says, in the place of the version before.
pub(super) async fn put(
    pool: &PgPool,
    store: &ObjectStore,
    note: Note,
    program: Option<ItsProgram>,
    packed: Packed,
    whence: Whence,
) -> anyhow::Result<Added> {
    let app = program.as_ref().map(|(app, _)| *app);
    let digest = package::digest(&packed.bytes);
    let size = packed.bytes.len();
    let stored = Uuid::now_v7();
    let bytes = Bytes::from(packed.bytes);
    let package = bytes.clone();
    let copy = tokio::task::spawn_blocking(move || copies::of(&package)).await??;
    let received = receive(store, &stored.to_string(), bytes).await?;
    let copy = match copy {
        Some(copy) => Some(receive(store, &copies::key(stored), copy.into()).await?),
        None => None,
    };
    let (name, version) = (note.name.clone(), note.version.clone());
    let row = (pool.clone(), digest.clone(), i64::try_from(size)?);
    let its = store.clone();
    // To its end, also when nobody waits for it any more: the old package goes with its row.
    let keeping = received.keep(move |()| async move {
        let (pool, digest, size) = row;
        let before = record(&pool, &note, app, stored, size, &digest, whence).await?;
        let Some((package, version)) = before else {
            return Ok(None);
        };
        delete(&its, package).await;
        anyhow::Ok(Some(version))
    });
    let instead_of = match copy {
        // The copy first, whole and on the disk: nobody hears of the game before that, and it
        // goes again if the game isn't taken.
        Some(copy) => {
            let its = store.clone();
            let keeping = move |()| async move {
                its.put_on_disk(&copies::key(stored)).await?;
                keeping.await
            };
            copy.keep(keeping).await?
        }
        None => keeping.await?,
    };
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

/// Take in one of the two files of a package, not stored yet.
async fn receive(store: &ObjectStore, key: &str, bytes: Bytes) -> anyhow::Result<Received<()>> {
    let body = futures_util::stream::iter([Ok::<_, Infallible>(bytes)]);
    let limits = PutLimits {
        max_bytes: RULES.max_bytes,
        idle: Duration::from_secs(30),
    };
    let screen = async |_, _| anyhow::Ok(());
    store.receive(key, body, limits, screen).await
}

/// The app registered here as `id`, to name with who registered it: whoever approves the game
/// approves that this app's program hears what people do in it.
async fn app_of(pool: &PgPool, id: &str) -> anyhow::Result<ItsProgram> {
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

/// The game that had the name until now.
#[derive(sqlx::FromRow)]
struct Before {
    id: Uuid,
    package: Uuid,
    version: String,
    maker: String,
    app_id: Option<Uuid>,
}

/// Write the game down. Returns the package and version it had until now.
async fn record(
    pool: &PgPool,
    note: &Note,
    app: Option<Uuid>,
    package: Uuid,
    size: i64,
    digest: &str,
    whence: Whence,
) -> anyhow::Result<Option<(Uuid, String)>> {
    let mut tx = pool.begin().await?;
    // One at a time, so that two can't both be the last one there is room for.
    sqlx::query("LOCK TABLE games IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let before: Option<Before> = sqlx::query_as(
        "SELECT id, package, version, maker, app_id FROM games WHERE lower(name) = lower($1)",
    )
    .bind(note.name.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    // Another game would read what people had saved in this one.
    if let Some(Before { maker, .. }) = &before {
        ensure!(
            maker == note.maker.as_str(),
            "{} here is by {maker}: if this is another game, remove that one first, or give \
             this one another name",
            note.name
        );
    }
    if whence == Whence::Shipped {
        // Anybody can write our name in a note: only our bot makes it our game.
        ensure!(
            before.as_ref().is_none_or(|before| before.app_id == app),
            "{} here isn't the game of the bot {}: remove that one, and ours is there from the \
             next start on",
            note.name,
            note.app.as_deref().unwrap_or_default()
        );
        // Taken away since this began.
        let off = "SELECT EXISTS (SELECT 1 FROM shipped_games_off WHERE app = $1)";
        let off: bool = (sqlx::query_scalar(off).bind(&note.app))
            .fetch_one(&mut *tx)
            .await?;
        ensure!(!off, "{} was switched off meanwhile", note.name);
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
    let id = before
        .as_ref()
        .map_or_else(Uuid::now_v7, |before| before.id);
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
              app_id, places) \
         VALUES ($1, $2, $3, $4, $5, 'web', $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (id) DO UPDATE SET \
             name = excluded.name, maker = excluded.maker, version = excluded.version, \
             licence = excluded.licence, by_keyboard = excluded.by_keyboard, \
             package = excluded.package, size = excluded.size, digest = excluded.digest, \
             app_id = excluded.app_id, places = excluded.places, \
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
    .bind(note.places.map(i16::from))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(before.map(|before| (before.package, before.version)))
}

/// Take the game called `name` away. Apps delete what it kept when they next read the list.
/// `None` if there is none. If it's the one of `pages`, which come with the server, it stays
/// away: no start brings it back ([`super::shipped`]).
pub async fn remove(
    pool: &PgPool,
    store: &ObjectStore,
    pages: &[Page],
    name: &str,
) -> anyhow::Result<Option<Removed>> {
    #[derive(sqlx::FromRow)]
    struct Gone {
        id: Uuid,
        package: Uuid,
        name: String,
        maker: String,
        official: Option<String>,
    }
    let mut tx = pool.begin().await?;
    let gone: Option<Gone> = sqlx::query_as(
        "DELETE FROM games WHERE lower(name) = lower($1) RETURNING id, package, name, maker, \
         (SELECT a.manifest_id FROM apps a WHERE a.id = app_id AND a.official) AS official",
    )
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(gone) = gone else {
        return Ok(None);
    };
    let mut ours = None;
    for page in pages {
        let note = Note::parse(page.note)?;
        let named = note.name.as_str().eq_ignore_ascii_case(&gone.name);
        let has_its_bot = gone.official.as_deref() == Some(page.app);
        if !named && !has_its_bot {
            continue;
        }
        // The one a start would put its page in the place of, and no other: whoever removes
        // another game to have ours gets it.
        if named && has_its_bot && note.maker.as_str() == gone.maker {
            sqlx::query("INSERT INTO shipped_games_off (app) VALUES ($1) ON CONFLICT DO NOTHING")
                .bind(page.app)
                .execute(&mut *tx)
                .await?;
        }
        let off = "SELECT EXISTS (SELECT 1 FROM shipped_games_off WHERE app = $1)";
        let off = sqlx::query_scalar(off).bind(page.app);
        ours = Some(Ours {
            name: note.name,
            app: page.app,
            stays_away: off.fetch_one(&mut *tx).await?,
        });
    }
    tx.commit().await?;
    delete(store, gone.package).await;
    Ok(Some(Removed {
        id: GameId::from_uuid(gone.id),
        ours,
    }))
}

/// A game that was taken away.
#[derive(Debug, PartialEq, Eq)]
pub struct Removed {
    pub id: GameId,
    /// The game that comes with the server and has to do with it: it was that one, or it had its
    /// name or its bot.
    pub ours: Option<Ours>,
}

/// A game that comes with the server, after it or another was removed.
#[derive(Debug, PartialEq, Eq)]
pub struct Ours {
    pub name: GameLabel,
    /// The id of its bot.
    pub app: &'static str,
    /// It's switched off, by this or since before. Else the next start puts it in.
    pub stays_away: bool,
}

/// What [`remove`] did, to print.
pub fn describe_removed(name: &str, removed: &Removed) -> String {
    let mut text = format!("removed {name}\n");
    if let Some(ours) = &removed.ours {
        let _ = match ours.stays_away {
            true => writeln!(
                text,
                "{}, which comes with this server, stays away: `admin games add --shipped {}` \
                 brings it back",
                ours.name,
                short(ours.app)
            ),
            false => writeln!(
                text,
                "{}, which comes with this server, is there from the next start on, if YAPP's \
                 bots are on. `admin games remove {}` then keeps it away",
                ours.name, ours.name
            ),
        };
    }
    text
}

/// What [`add`] did, to print.
pub fn describe_added(added: &Added) -> String {
    let mut text = format!(
        "{} {}: {} files, {} KB stored, {}\n",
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
                 and hears what people do in this game in a community that added it. That says \
                 nothing for the page: you added this one yourself, so look at its files"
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

/// Delete a package that no game has any more, and its copy. One left behind can't be reached.
async fn delete(store: &ObjectStore, package: Uuid) {
    for key in [package.to_string(), copies::key(package)] {
        if let Err(e) = store.delete(&key).await {
            tracing::warn!(error = %e, file = %store.path(&key).display(), "deleting a game's package failed");
        }
    }
}
