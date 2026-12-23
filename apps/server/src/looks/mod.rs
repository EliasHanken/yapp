//! How a workspace looks (`look.v1`, docs/plans/2026-12-23-community-look.md): its icon and
//! banner, and its name.
//!
//! - Whoever may change the look chooses all of it at once, from the version they saw: of
//!   two who save at once, the second is told ([`change`]).
//! - The look before this one stays for a week, and can be put back ([`put_back`]).
//! - A picture is sent first and named by a look after. One no look shows is deleted with
//!   its file ([`pictures`]).
//! - The server's admins can take a reported look away, and then nobody changes it until
//!   they allow it ([`take_away`], [`allow`]).

pub mod http;
pub mod operator;
mod pictures;

use sqlx::{FromRow, PgConnection, PgPool};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{
    IconEmoji, IconLetters, IconShape, LAST_LOOK_DAYS, LookPictureId, MAX_LOOK_CHANGES_PER_HOUR,
    MAX_NEW_NAMES_PER_DAY, Power, ProfileColour, UserId, WorkspaceId, WorkspaceName,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::look::{BannerDto, IconDto, LastLookDto, LookDto, LookPageDto};

use self::pictures::Place;
use crate::error::AppError;
use crate::moderation::{self, BanLock, maybe_user};
use crate::standing;

pub use self::pictures::sweep;
pub(crate) use self::pictures::{delete_files, spawn_sweeper};

/// A look as it's stored, read with [`look_columns`]: all of it `None` where there is no row.
#[derive(Debug, Clone, Default, FromRow)]
pub(crate) struct Stored {
    look_colour: Option<String>,
    look_shape: Option<String>,
    look_icon: Option<String>,
    look_icon_text: Option<String>,
    look_icon_picture: Option<Uuid>,
    look_banner: Option<String>,
    look_banner_picture: Option<Uuid>,
}

/// The columns of `workspace_looks`, called `$k` in the query, that [`Stored`] reads.
macro_rules! look_columns {
    ($k:literal) => {
        concat!(
            $k,
            ".colour AS look_colour, ",
            $k,
            ".shape AS look_shape, ",
            $k,
            ".icon AS look_icon, ",
            $k,
            ".icon_text AS look_icon_text, ",
            $k,
            ".icon_picture AS look_icon_picture, ",
            $k,
            ".banner AS look_banner, ",
            $k,
            ".banner_picture AS look_banner_picture "
        )
    };
}
pub(crate) use look_columns;

impl Stored {
    pub(crate) fn look(self) -> LookDto {
        let picture = |id: Option<Uuid>| id.map(LookPictureId::from_uuid);
        let icon = match (self.look_icon.as_deref(), self.look_icon_text) {
            (Some("letters"), Some(letters)) => IconDto::Letters { letters },
            (Some("emoji"), Some(emoji)) => IconDto::Emoji { emoji },
            (Some("picture"), _) => picture(self.look_icon_picture)
                .map_or_else(IconDto::default, |picture| IconDto::Picture { picture }),
            _ => IconDto::Name,
        };
        let banner = match self.look_banner.as_deref() {
            Some("drawn") => BannerDto::Drawn,
            Some("picture") => picture(self.look_banner_picture)
                .map_or_else(BannerDto::default, |picture| BannerDto::Picture { picture }),
            _ => BannerDto::None,
        };
        LookDto {
            colour: self.look_colour.as_deref().and_then(ProfileColour::parse),
            shape: self.look_shape.as_deref().and_then(IconShape::parse),
            icon,
            banner,
        }
    }
}

/// `look` with its words as they're stored, if they may be on an icon.
fn checked(look: LookDto) -> Result<LookDto, AppError> {
    let invalid = |e: yapp_domain::IconTextError| AppError::InvalidRequest(e.to_string());
    let icon = match look.icon {
        IconDto::Letters { letters } => IconDto::Letters {
            letters: (IconLetters::parse(&letters).map_err(invalid)?)
                .as_str()
                .to_owned(),
        },
        IconDto::Emoji { emoji } => IconDto::Emoji {
            emoji: (IconEmoji::parse(&emoji).map_err(invalid)?)
                .as_str()
                .to_owned(),
        },
        other => other,
    };
    Ok(LookDto { icon, ..look })
}

/// What a look's page says besides the look itself.
#[derive(FromRow)]
struct State {
    look_version: i32,
    look_locked: bool,
}

impl State {
    /// `workspace`'s, once it's the caller's turn there.
    async fn read(conn: &mut PgConnection, workspace: WorkspaceId) -> Result<State, AppError> {
        let state = "SELECT look_version, look_locked FROM workspaces WHERE id = $1";
        sqlx::query_as(state)
            .bind(workspace.as_uuid())
            .fetch_optional(conn)
            .await?
            .ok_or(AppError::NotFound)
    }

    fn version(&self) -> u32 {
        u32::try_from(self.look_version).unwrap_or(0)
    }

    /// Whether someone who saw `version` may change it now.
    fn ensure_open(&self, version: u32) -> Result<(), AppError> {
        if self.look_locked {
            return Err(AppError::Forbidden);
        }
        if self.version() != version {
            return Err(AppError::Conflict(
                "someone else changed the look: load it again",
            ));
        }
        Ok(())
    }
}

#[derive(FromRow)]
struct PageRow {
    is_last: bool,
    #[sqlx(flatten)]
    look: Stored,
    changed_at: OffsetDateTime,
    by_id: Option<Uuid>,
    by_username: Option<String>,
    by_display_name: Option<String>,
    by_avatar: Option<Uuid>,
    by_bot: Option<bool>,
}

/// `workspace`'s look, and what someone who may change it needs to know.
async fn page(conn: &mut PgConnection, workspace: WorkspaceId) -> Result<LookPageDto, AppError> {
    let state = State::read(&mut *conn, workspace).await?;
    let rows: Vec<PageRow> = sqlx::query_as(concat!(
        "SELECT l.is_last, l.changed_at, u.id AS by_id, u.username AS by_username, \
         u.display_name AS by_display_name, u.avatar_id AS by_avatar, u.kind = 'bot' AS by_bot, ",
        look_columns!("l"),
        "FROM workspace_looks l LEFT JOIN users u ON u.id = l.changed_by \
         WHERE l.workspace_id = $1",
    ))
    .bind(workspace.as_uuid())
    .fetch_all(conn)
    .await?;
    let (last, now): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| row.is_last);
    let mut page = LookPageDto {
        look: LookDto::default(),
        version: state.version(),
        changed_by: None,
        changed_at: None,
        last: None,
        locked: state.look_locked,
    };
    if let Some(now) = now.into_iter().next() {
        let until = now.changed_at + Duration::days(LAST_LOOK_DAYS);
        page.last = (last.into_iter().next())
            .filter(|_| until > OffsetDateTime::now_utc())
            .map(|last| LastLookDto {
                look: last.look.look(),
                until,
            });
        page.look = now.look.look();
        page.changed_at = Some(now.changed_at);
        page.changed_by = maybe_user(
            now.by_id,
            now.by_username,
            now.by_display_name,
            now.by_avatar,
            now.by_bot,
        );
    }
    Ok(page)
}

/// `workspace`'s look for `actor`, who may change it.
async fn read(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<LookPageDto, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::ChangeLook).await?;
    page(&mut conn, workspace).await
}

/// What a change did.
struct Changed {
    page: LookPageDto,
    /// Pictures no look shows any more: their files can go.
    unused: Vec<LookPictureId>,
}

/// Give `workspace` the look `new`, as `actor` who saw `version`. The look it had becomes
/// the last one. The page still says `version` when it looked so already.
async fn change(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    new: LookDto,
    version: u32,
) -> Result<Changed, AppError> {
    let new = checked(new)?;
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ChangeLook).await?;
    State::read(&mut tx, workspace)
        .await?
        .ensure_open(version)?;
    let before = page(&mut tx, workspace).await?;
    if before.look == new {
        return Ok(Changed {
            page: before,
            unused: Vec::new(),
        });
    }
    LOOKS.ensure_rested(&mut tx, workspace).await?;
    pictures::ensure_sent(&mut tx, workspace, &new).await?;
    let dropped = replace(&mut tx, actor, workspace, &new).await?;
    let detail = parts_changed(&before.look, &new);
    finish_change(&mut tx, actor, workspace, &detail).await?;
    let unused = pictures::forget_unused(&mut tx, workspace, &dropped).await?;
    let page = page(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(Changed { page, unused })
}

/// Give `workspace`, which `owner` is making in `tx`, the look it starts with.
pub(crate) async fn begin_with(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    owner: UserId,
    look: LookDto,
) -> Result<(), AppError> {
    let look = checked(look)?;
    let picture = matches!(look.icon, IconDto::Picture { .. })
        || matches!(look.banner, BannerDto::Picture { .. });
    if picture {
        return Err(AppError::InvalidRequest(
            "a new workspace has no pictures yet: send them once it's made".into(),
        ));
    }
    match look.is_made_up() {
        true => Ok(()),
        false => insert(tx, owner, workspace, &look).await,
    }
}

/// Make `new` the look of `workspace` and the one it had the last one. Returns the pictures
/// of the look that was the last one until now.
async fn replace(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    new: &LookDto,
) -> Result<Vec<Uuid>, AppError> {
    let dropped: Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "DELETE FROM workspace_looks WHERE workspace_id = $1 AND is_last \
         RETURNING icon_picture, banner_picture",
    )
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let kept = sqlx::query("UPDATE workspace_looks SET is_last = true WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    if kept.rows_affected() == 0 {
        // The one it had was made up: that can be put back too.
        sqlx::query("INSERT INTO workspace_looks (workspace_id, is_last) VALUES ($1, true)")
            .bind(workspace.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    insert(tx, actor, workspace, new).await?;
    let (icon, banner) = dropped.unwrap_or_default();
    Ok(icon.into_iter().chain(banner).collect())
}

/// Store `new` as the look `workspace` has now; it has none.
async fn insert(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    new: &LookDto,
) -> Result<(), AppError> {
    let (icon, text, icon_picture) = match &new.icon {
        IconDto::Letters { letters } => ("letters", Some(letters), None),
        IconDto::Emoji { emoji } => ("emoji", Some(emoji), None),
        IconDto::Picture { picture } => ("picture", None, Some(picture.as_uuid())),
        IconDto::Name | IconDto::Unknown => ("name", None, None),
    };
    let (banner, banner_picture) = match new.banner {
        BannerDto::Drawn => ("drawn", None),
        BannerDto::Picture { picture } => ("picture", Some(picture.as_uuid())),
        BannerDto::None | BannerDto::Unknown => ("none", None),
    };
    sqlx::query(
        "INSERT INTO workspace_looks (workspace_id, is_last, colour, shape, icon, icon_text, \
         icon_picture, banner, banner_picture, changed_by) \
         VALUES ($1, false, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(workspace.as_uuid())
    .bind(new.colour.map(ProfileColour::as_str))
    .bind(new.shape.map(IconShape::as_str))
    .bind(icon)
    .bind(text)
    .bind(icon_picture)
    .bind(banner)
    .bind(banner_picture)
    .bind(actor.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// Count the change and write it down.
async fn finish_change(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    detail: &str,
) -> Result<(), AppError> {
    sqlx::query("UPDATE workspaces SET look_version = look_version + 1 WHERE id = $1")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::LookChanged;
    moderation::record(tx, workspace, actor, action, None, detail).await
}

/// What the log says was changed between `before` and `after`.
fn parts_changed(before: &LookDto, after: &LookDto) -> String {
    if after.is_made_up() {
        return "the look back to the made-up one".into();
    }
    let parts: Vec<&str> = [
        ("the icon", before.icon != after.icon),
        ("the colour", before.colour != after.colour),
        ("the shape", before.shape != after.shape),
        ("the banner", before.banner != after.banner),
    ]
    .into_iter()
    .filter_map(|(part, changed)| changed.then_some(part))
    .collect();
    match parts.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Make the last look of `workspace` its look again, as `actor` who saw `version`; the one
/// it had becomes the last one.
async fn put_back(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    version: u32,
) -> Result<LookPageDto, AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ChangeLook).await?;
    State::read(&mut tx, workspace)
        .await?
        .ensure_open(version)?;
    if page(&mut tx, workspace).await?.last.is_none() {
        return Err(AppError::NotFound);
    }
    LOOKS.ensure_rested(&mut tx, workspace).await?;
    let swapped = sqlx::query(
        "UPDATE workspace_looks SET is_last = NOT is_last, \
         changed_by = CASE WHEN is_last THEN $2 ELSE changed_by END, \
         changed_at = CASE WHEN is_last THEN now() ELSE changed_at END \
         WHERE workspace_id = $1",
    )
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    // The last one may have been swept away meanwhile.
    if swapped.rows_affected() != 2 {
        return Err(AppError::NotFound);
    }
    let detail = "the look back to the one before";
    finish_change(&mut tx, actor, workspace, detail).await?;
    let page = page(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(page)
}

/// Call `workspace` `name`, as `actor`. Whether that's a new name.
async fn rename(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    name: &WorkspaceName,
) -> Result<bool, AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageSettings).await?;
    let before: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if before == name.as_str() {
        return Ok(false);
    }
    NAMES.ensure_rested(&mut tx, workspace).await?;
    sqlx::query("UPDATE workspaces SET name = $2 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
    let detail = format!("{before} to {}", name.as_str());
    let action = AuditAction::WorkspaceRenamed;
    moderation::record(&mut tx, workspace, actor, action, None, &detail).await?;
    tx.commit().await?;
    Ok(true)
}

/// How often something may be done in a workspace, whoever does it. Counted in its log, so
/// neither a second account nor a restart starts it again.
struct Rest {
    action: AuditAction,
    most: usize,
    within: Duration,
}

const LOOKS: Rest = Rest {
    action: AuditAction::LookChanged,
    most: MAX_LOOK_CHANGES_PER_HOUR,
    within: Duration::HOUR,
};

const NAMES: Rest = Rest {
    action: AuditAction::WorkspaceRenamed,
    most: MAX_NEW_NAMES_PER_DAY,
    within: Duration::DAY,
};

impl Rest {
    async fn ensure_rested(
        &self,
        tx: &mut PgConnection,
        workspace: WorkspaceId,
    ) -> Result<(), AppError> {
        // The oldest of the last `most`: once that's long enough ago, there is room for one.
        let oldest: Option<OffsetDateTime> = sqlx::query_scalar(
            "SELECT created_at FROM audit_log WHERE workspace_id = $1 AND action = $2 \
             ORDER BY id DESC OFFSET $3 LIMIT 1",
        )
        .bind(workspace.as_uuid())
        .bind(moderation::action_name(self.action))
        .bind(i64::try_from(self.most.saturating_sub(1)).unwrap_or(i64::MAX))
        .fetch_optional(tx)
        .await?;
        let left = oldest.map(|at| at + self.within - OffsetDateTime::now_utc());
        match left.filter(|left| left.is_positive()) {
            None => Ok(()),
            Some(left) => Err(AppError::RateLimited {
                retry_after_s: left.whole_seconds().unsigned_abs() + 1,
                limit: None,
            }),
        }
    }
}

/// Take `workspace`'s look away, with every picture it has and the look before it, and keep
/// it from being changed, in `tx`. Returns the pictures, whose files can go once that's
/// committed.
pub(crate) async fn take_away(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<LookPictureId>, AppError> {
    moderation::lock_bans(&mut *tx, workspace, BanLock::Change).await?;
    sqlx::query("DELETE FROM workspace_looks WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    let pictures: Vec<Uuid> =
        sqlx::query_scalar("DELETE FROM look_pictures WHERE workspace_id = $1 RETURNING id")
            .bind(workspace.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    sqlx::query(
        "UPDATE workspaces SET look_version = look_version + 1, look_locked = true \
         WHERE id = $1",
    )
    .bind(workspace.as_uuid())
    .execute(&mut *tx)
    .await?;
    moderation::record_without_actor(tx, workspace, AuditAction::LookRemoved, None, "").await?;
    Ok(pictures.into_iter().map(LookPictureId::from_uuid).collect())
}

/// Let `workspace` choose a look again.
pub async fn allow(pool: &PgPool, workspace: WorkspaceId) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    moderation::lock_bans(&mut tx, workspace, BanLock::Change).await?;
    if State::read(&mut tx, workspace).await?.look_locked {
        sqlx::query("UPDATE workspaces SET look_locked = false WHERE id = $1")
            .bind(workspace.as_uuid())
            .execute(&mut *tx)
            .await?;
        let action = AuditAction::LookAllowed;
        moderation::record_without_actor(&mut tx, workspace, action, None, "").await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Workspaces as the server's admins are shown them in a report.
pub(crate) struct Reported {
    pub name: String,
    pub look: LookDto,
    pub version: i32,
    pub locked: bool,
}

/// `workspaces` as they look now.
pub(crate) async fn reported(
    conn: &mut PgConnection,
    workspaces: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, Reported>, AppError> {
    #[derive(FromRow)]
    struct Row {
        id: Uuid,
        name: String,
        #[sqlx(flatten)]
        state: State,
        #[sqlx(flatten)]
        look: Stored,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT w.id, w.name, w.look_version, w.look_locked, ",
        look_columns!("l"),
        "FROM workspaces w \
         LEFT JOIN workspace_looks l ON l.workspace_id = w.id AND NOT l.is_last \
         WHERE w.id = ANY($1)",
    ))
    .bind(workspaces)
    .fetch_all(conn)
    .await?;
    let reported = |row: Row| Reported {
        name: row.name,
        look: row.look.look(),
        version: row.state.look_version,
        locked: row.state.look_locked,
    };
    Ok(rows
        .into_iter()
        .map(|row| (row.id, reported(row)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_says_which_parts_changed() {
        let plain = LookDto {
            colour: Some(ProfileColour::Teal),
            ..LookDto::default()
        };
        assert_eq!(parts_changed(&LookDto::default(), &plain), "the colour");
        let more = LookDto {
            icon: IconDto::Emoji {
                emoji: "🎲".into()
            },
            shape: Some(IconShape::Moon),
            banner: BannerDto::Drawn,
            ..plain.clone()
        };
        assert_eq!(
            parts_changed(&plain, &more),
            "the icon, the shape and the banner"
        );
        assert_eq!(
            parts_changed(&more, &LookDto::default()),
            "the look back to the made-up one"
        );
    }
}
