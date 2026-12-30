//! A workspace's roles (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md, T105):
//! making and changing them, and giving and taking the custom ones. What they come to for a
//! person is [`crate::standing`]'s. The rules here:
//! - changing roles needs [`Power::ManageRoles`], and nobody gives, takes or changes a role
//!   that turns on something they don't have, before the change or after it;
//! - nobody gives to or takes from someone who isn't below them, themselves aside, nor
//!   changes what such a person has by changing a role they hold; but what they gave stays
//!   theirs to change and take from someone it made level with them;
//! - nobody but an admin turns more on in a role they have from someone else: that would be
//!   giving it to themselves, and would stay when they may no longer manage roles;
//! - only admins and the owner say who manages roles: they alone put it on a role, and give
//!   such a role to someone else. They alone say what everyone and moderators may do;
//! - whoever loses a role keeps nothing by one they gave themselves ([`losing`]);
//! - a role that opens a private channel is given only by someone who can read that channel
//!   ([`reach`]), and what giving or taking one did to who reads what counts at once;
//! - one change at a time in a workspace, each decided on what holds once it's its turn, so
//!   two at once can't add up to more than either.

pub mod http;
mod losing;

use serde::Serialize;
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{
    Level, MAX_CUSTOM_ROLES, MAX_ROLES_PER_PERSON, Power, ProfileColour, Role, RoleIcon, RoleId,
    RoleName, Switch, Switches, UserId, WorkspaceId,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::roles::{BuiltInRole, RoleDto, StillRoleDto, WentRoleDto};

use crate::channel_access::reach::{self, Moved, Reach};
use crate::error::AppError;
use crate::moderation::record;
use crate::standing::{self, Standing};
use crate::{docs, workspaces};

/// A custom role to make.
#[derive(Debug, Clone)]
pub struct New {
    pub name: RoleName,
    pub icon: RoleIcon,
    pub colour: Option<ProfileColour>,
    pub mentionable: bool,
    pub switches: Switches,
}

/// What to change about a role: what's `None` stays.
#[derive(Debug, Clone, Default)]
pub struct Edit {
    /// The version it was made on: `Conflict` when the role is another by now.
    pub from: Option<i32>,
    pub name: Option<RoleName>,
    pub icon: Option<RoleIcon>,
    pub colour: Option<Option<ProfileColour>>,
    pub mentionable: Option<bool>,
    pub switches: Option<Switches>,
}

/// What a change to roles did: for whom, for telling them and holding them to it at once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    /// Those whose roles, or what they do, changed.
    pub people: Vec<UserId>,
    /// Whether they may work reports now or no longer.
    pub reports: bool,
    /// Custom roles that went with it, from the person it was about.
    pub went: Vec<WentRoleDto>,
    /// Roles they gave themselves that still do some of what was taken from them.
    pub still: Vec<StillRoleDto>,
    /// Someone was lowered and lost roles by it: their connections start over, as when
    /// someone is removed.
    pub lowered: bool,
    /// The private channels they came to read by it, or no longer do.
    pub moved: Moved,
}

impl Changed {
    fn by(people: Vec<UserId>, turned: Switches) -> Changed {
        Changed {
            people,
            reports: turned.has(Switch::HandleReports),
            ..Changed::default()
        }
    }

    /// And `went` from `people`, of which only `from`'s are for the answer to say.
    fn taking_along(mut self, went: Vec<losing::Went>, from: Option<UserId>) -> Changed {
        let of_reports = |r: &losing::Went| r.turned_on().has(Switch::HandleReports);
        self.reports |= went.iter().any(of_reports);
        let theirs = went
            .into_iter()
            .filter(|r| from.is_some_and(|u| r.is_from(u)));
        self.went.extend(theirs.map(losing::Went::into_dto));
        self
    }
}

/// A role as stored: [`role_columns!`].
#[derive(Clone, PartialEq, FromRow)]
struct RoleRow {
    id: Uuid,
    builtin: Option<String>,
    name: String,
    handle: Option<String>,
    icon: String,
    colour: Option<String>,
    mentionable: bool,
    version: i32,
    switches: Vec<String>,
}

macro_rules! role_columns {
    () => {
        "id, builtin, name, handle, icon, colour, mentionable, version, switches"
    };
}

impl RoleRow {
    fn built_in(&self) -> Option<BuiltInRole> {
        Some(match self.builtin.as_deref()? {
            "everyone" => BuiltInRole::Everyone,
            "moderator" => BuiltInRole::Moderator,
            "admin" => BuiltInRole::Admin,
            _ => BuiltInRole::Unknown,
        })
    }

    fn turns_on(&self) -> Switches {
        match self.built_in() {
            Some(BuiltInRole::Admin) => Role::Admin.switches(),
            _ => Switches::from_names(&self.switches),
        }
    }

    /// As someone who may see what it turns on is told if they're `to_staff`; `opens_unseen`
    /// is for those who give roles.
    fn into_dto(self, to_staff: bool, opens_unseen: bool) -> RoleDto {
        RoleDto {
            id: RoleId::from_uuid(self.id),
            built_in: self.built_in(),
            icon: RoleIcon::parse(&self.icon).unwrap_or(RoleIcon::Unknown),
            colour: (self.colour.as_deref())
                .map(|c| ProfileColour::parse(c).unwrap_or(ProfileColour::Unknown)),
            mentionable: self.mentionable,
            version: self.version,
            switches: to_staff.then(|| self.turns_on().iter().collect()),
            name: self.name,
            opens_unseen,
        }
    }
}

/// Give `workspace` its built-in roles, everyone with `everyone` on, in its making
/// transaction; one it has already stays as it is.
pub(crate) async fn make_built_in(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    everyone: Switches,
) -> Result<(), sqlx::Error> {
    let all = ["member", "moderator", "admin", "owner"];
    let (moderator, person_check) = (Switches::MODERATOR, RoleIcon::PersonCheck);
    for (builtin, name, icon, switches, held_by) in [
        ("everyone", "Everyone", RoleIcon::People, everyone, &all[..]),
        ("moderator", "Moderator", person_check, moderator, &all[1..]),
        // An admin's switches never change, so they aren't kept.
        (
            "admin",
            "Admin",
            RoleIcon::Shield,
            Switches::NONE,
            &all[2..],
        ),
    ] {
        sqlx::query(
            "INSERT INTO workspace_roles \
             (id, workspace_id, builtin, name, handle, icon, switches, staff, held_by) \
             VALUES ($1, $2, $3, $4, $3, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
        )
        .bind(RoleId::new().as_uuid())
        .bind(workspace.as_uuid())
        .bind(builtin)
        .bind(name)
        .bind(icon.as_str())
        .bind(names(switches))
        .bind(builtin != "everyone")
        .bind(held_by)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// Give every workspace the built-in roles it lacks: a server from before roles, still
/// running while this one takes over, makes workspaces without them. Returns how many lacked
/// any. Run at every start, before anyone is served.
pub async fn fill_in_built_in(pool: &PgPool) -> Result<usize, AppError> {
    let lacking: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspaces w WHERE (SELECT count(*) FROM workspace_roles r \
         WHERE r.workspace_id = w.id AND r.builtin IS NOT NULL) < 3",
    )
    .fetch_all(pool)
    .await?;
    for id in &lacking {
        fill_in(&mut *pool.acquire().await?, WorkspaceId::from_uuid(*id)).await?;
    }
    Ok(lacking.len())
}

/// The built-in roles `workspace` lacks, everyone with what that older server let them.
async fn fill_in(db: &mut PgConnection, workspace: WorkspaceId) -> Result<(), AppError> {
    let moves: Option<bool> =
        sqlx::query_scalar("SELECT everyone_moves FROM workspaces WHERE id = $1")
            .bind(workspace.as_uuid())
            .fetch_optional(&mut *db)
            .await?;
    let everyone = match moves {
        Some(true) => Switches::of(&[Switch::MovePeople]),
        Some(false) => Switches::NONE,
        None => return Err(AppError::NotFound),
    };
    Ok(make_built_in(db, workspace, everyone).await?)
}

fn names(switches: Switches) -> Vec<&'static str> {
    switches.iter().map(Switch::as_str).collect()
}

/// `workspace`'s roles, for its member `viewer`: what each turns on only if they're staff.
pub async fn list(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<RoleDto>, AppError> {
    let mut conn = pool.acquire().await?;
    let standing = Standing::of(&mut conn, viewer, workspace).await?;
    let to_staff = standing.level().is_at_least(Level::Staff);
    let rows: Vec<RoleRow> = sqlx::query_as(
        concat!("SELECT ", role_columns!(), " FROM workspace_roles WHERE workspace_id = $1 \
         ORDER BY builtin IS NULL, array_position(ARRAY['admin', 'moderator', 'everyone'], builtin), \
                  lower(name)"),
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let unseen = match standing.who().may(Power::ManageRoles) {
        true => {
            let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
            let mut unseen = reach::opening_unseen(&mut conn, viewer, &ids).await?;
            unseen.extend(docs::access::opening_unseen(&mut conn, viewer, &ids).await?);
            unseen
        }
        false => Default::default(),
    };
    let dto = |r: RoleRow| {
        let opens_unseen = unseen.contains(&r.id);
        r.into_dto(to_staff, opens_unseen)
    };
    Ok(rows.into_iter().map(dto).collect())
}

/// `actor` may manage roles in `workspace`, and theirs is the only change to its roles until
/// `tx` ends. What they may do is read once it's their turn.
pub(crate) async fn take_turn(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Standing, AppError> {
    standing::take_turn(tx, actor, workspace, Power::ManageRoles).await
}

/// `actor` has everything `switches` holds: nobody gives, takes or changes what they lack.
fn ensure_covers(actor: &Standing, switches: Switches) -> Result<(), AppError> {
    match actor.who().covers(switches) {
        true => Ok(()),
        false => Err(AppError::Forbidden),
    }
}

/// `actor` may change what the role `now` turns on to `then`.
fn ensure_may_turn(actor: &Standing, now: Switches, then: Switches) -> Result<(), AppError> {
    ensure_covers(actor, now)?;
    ensure_covers(actor, then)?;
    let newly = then.less(now);
    if newly.has(Switch::ManageRoles) && !actor.level().is_at_least(Level::Admin) {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

async fn role(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: RoleId,
) -> Result<RoleRow, AppError> {
    sqlx::query_as(concat!(
        "SELECT ",
        role_columns!(),
        " FROM workspace_roles \
         WHERE workspace_id = $1 AND id = $2"
    ))
    .bind(workspace.as_uuid())
    .bind(id.as_uuid())
    .fetch_optional(tx)
    .await?
    .ok_or(AppError::NotFound)
}

/// `workspace`'s built-in role stored as `which`, filled in if it lacks it
/// ([`fill_in_built_in`]).
async fn built_in_role(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    which: &str,
) -> Result<RoleRow, AppError> {
    const FIND: &str = concat!(
        "SELECT ",
        role_columns!(),
        " FROM workspace_roles WHERE workspace_id = $1 AND builtin = $2"
    );
    let find = || {
        let query = sqlx::query_as(FIND);
        query.bind(workspace.as_uuid()).bind(which.to_owned())
    };
    if let Some(role) = find().fetch_optional(&mut *tx).await? {
        return Ok(role);
    }
    fill_in(&mut *tx, workspace).await?;
    find().fetch_optional(tx).await?.ok_or(AppError::NotFound)
}

/// [`role`], if it's a custom one: a built-in one isn't given, taken or deleted here.
async fn custom_role(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: RoleId,
) -> Result<RoleRow, AppError> {
    let role = role(tx, workspace, id).await?;
    match role.built_in() {
        None => Ok(role),
        Some(_) => Err(AppError::InvalidRequest(
            "that's a role every workspace has".into(),
        )),
    }
}

/// Who holds `role`, given to them or with their membership's own, but not by standing above
/// it.
async fn holders(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    role: &RoleRow,
) -> Result<Vec<UserId>, AppError> {
    let ids: Vec<Uuid> = match role.built_in() {
        Some(BuiltInRole::Everyone) => {
            return workspaces::member_ids(tx, workspace).await;
        }
        Some(_) => sqlx::query_scalar(
            "SELECT user_id FROM memberships WHERE workspace_id = $1 \
             AND role = (SELECT builtin FROM workspace_roles WHERE id = $2)",
        ),
        None => sqlx::query_scalar(
            "SELECT user_id FROM member_roles WHERE workspace_id = $1 AND role_id = $2",
        ),
    }
    .bind(workspace.as_uuid())
    .bind(role.id)
    .fetch_all(tx)
    .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// Everyone else with the custom `role` is someone whose it is `actor`'s to change
/// ([`may_undo`]).
/// What a role turns on is nothing to admins and the owner, who have it all: unless
/// `admins_too`, they aren't looked at.
async fn ensure_above(
    tx: &mut PgConnection,
    (actor, standing): (UserId, &Standing),
    workspace: WorkspaceId,
    role: &RoleRow,
    admins_too: bool,
) -> Result<(), AppError> {
    let me = standing.level();
    // Admins are above everyone but admins: so nobody is looked up for a built-in role, which
    // is theirs to change and may be everyone's.
    if me.is_at_least(Level::Admin) && !admins_too {
        return Ok(());
    }
    let others = standing::others_given(tx, workspace, role.id, actor).await?;
    let in_the_way = others.iter().any(|other| {
        let untouched = other.level.is_at_least(Level::Admin) && !admins_too;
        !untouched && !may_undo(me, other.level, other.yours)
    });
    match in_the_way {
        true => Err(AppError::Forbidden),
        false => Ok(()),
    }
}

/// Whether someone at `me` may take or change what someone else at `level` has: from those
/// below them, and what they gave (`yours`) also from someone level with them. Giving a role
/// that makes its holder staff could otherwise not be undone by who did it.
fn may_undo(me: Level, level: Level, yours: bool) -> bool {
    me.outranks(Some(level)) || (yours && me.is_at_least(level))
}

/// `actor` may turn on `newly` in `role`: unless they're an admin, not if they have it from
/// someone else. They'd have it by a role that isn't their own giving, so it would stay with
/// them once they may no longer manage roles ([`losing`]).
async fn ensure_not_for_themselves(
    tx: &mut PgConnection,
    (actor, standing): (UserId, &Standing),
    workspace: WorkspaceId,
    role: &RoleRow,
    newly: Switches,
) -> Result<(), AppError> {
    if newly.is_empty() || standing.level().is_at_least(Level::Admin) {
        return Ok(());
    }
    match given_by(tx, workspace, actor, role).await? {
        Some(giver) if giver != Some(actor) => Err(AppError::Forbidden),
        _ => Ok(()),
    }
}

/// Who gave `user` the custom `role`: `None` if they don't have it, and `Some(None)` if who
/// did is gone.
async fn given_by(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
    role: &RoleRow,
) -> Result<Option<Option<UserId>>, AppError> {
    let given_by: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT given_by FROM member_roles \
         WHERE workspace_id = $1 AND user_id = $2 AND role_id = $3",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .bind(role.id)
    .fetch_optional(tx)
    .await?;
    Ok(given_by.map(|giver| giver.map(UserId::from_uuid)))
}

/// Another role in `workspace` than `id` has the name, or is mentioned as it is.
async fn ensure_free(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    id: Uuid,
    name: &RoleName,
) -> Result<(), AppError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_roles WHERE workspace_id = $1 AND id <> $2 \
         AND (lower(name) = lower($3) OR handle = $4))",
    )
    .bind(workspace.as_uuid())
    .bind(id)
    .bind(name.as_str())
    .bind(name.handle())
    .fetch_one(tx)
    .await?;
    match taken {
        true => Err(AppError::RoleNameTaken),
        false => Ok(()),
    }
}

/// Make the custom role `new` in `workspace`.
pub async fn create(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    new: New,
) -> Result<RoleDto, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    ensure_may_turn(&standing, Switches::NONE, new.switches)?;
    let made: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_roles WHERE workspace_id = $1 AND builtin IS NULL",
    )
    .bind(workspace.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if usize::try_from(made).unwrap_or(usize::MAX) >= MAX_CUSTOM_ROLES {
        return Err(AppError::Conflict(
            "this workspace has as many roles as it may: delete one first",
        ));
    }
    let row = RoleRow {
        id: RoleId::new().as_uuid(),
        builtin: None,
        handle: new.name.handle(),
        name: new.name.as_str().to_owned(),
        icon: new.icon.as_str().to_owned(),
        colour: new.colour.map(|c| c.as_str().to_owned()),
        mentionable: new.mentionable,
        version: 1,
        switches: names(new.switches).into_iter().map(str::to_owned).collect(),
    };
    ensure_free(&mut tx, workspace, row.id, &new.name).await?;
    sqlx::query("INSERT INTO workspace_roles (id, workspace_id, name) VALUES ($1, $2, $3)")
        .bind(row.id)
        .bind(workspace.as_uuid())
        .bind(&row.name)
        .execute(&mut *tx)
        .await?;
    store(&mut tx, &row).await?;
    let action = AuditAction::RoleCreated;
    let detail = with_turned(&row.name, Switches::NONE, new.switches);
    record(&mut tx, workspace, actor, action, None, &detail).await?;
    tx.commit().await?;
    Ok(row.into_dto(true, false))
}

/// Write all that may change about `role`.
async fn store(tx: &mut PgConnection, role: &RoleRow) -> Result<(), AppError> {
    let staff = role.turns_on().make_staff() || role.built_in() == Some(BuiltInRole::Moderator);
    sqlx::query(
        "UPDATE workspace_roles SET name = $2, handle = $3, icon = $4, colour = $5, \
         mentionable = $6, switches = $7, staff = $8, version = $9 WHERE id = $1",
    )
    .bind(role.id)
    .bind(&role.name)
    .bind(&role.handle)
    .bind(&role.icon)
    .bind(&role.colour)
    .bind(role.mentionable)
    .bind(&role.switches)
    .bind(staff)
    .bind(role.version)
    .execute(tx)
    .await?;
    Ok(())
}

/// `role`, and what was turned on and off, as the audit log says it.
fn with_turned(role: &str, before: Switches, after: Switches) -> String {
    let mut said = role.to_owned();
    for (turned, how) in [(after.less(before), "on"), (before.less(after), "off")] {
        let words: Vec<&str> = turned.iter().map(Switch::words).collect();
        if !words.is_empty() {
            said.push_str(&format!("; {how}: {}", words.join(", ")));
        }
    }
    said
}

/// What became of a role, as the audit log says it.
fn changes(before: &RoleRow, after: &RoleRow) -> String {
    let name = match before.name == after.name {
        true => before.name.clone(),
        false => format!("{} (now {})", before.name, after.name),
    };
    let mut said = with_turned(&name, before.turns_on(), after.turns_on());
    if (&before.icon, &before.colour) != (&after.icon, &after.colour) {
        said.push_str("; a new look");
    }
    if before.mentionable != after.mentionable {
        said.push_str(match after.mentionable {
            true => "; everyone may mention it",
            false => "; only those who manage roles may mention it",
        });
    }
    said
}

/// Change the role `id`.
pub async fn edit(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    id: RoleId,
    edit: Edit,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let role = role(&mut tx, workspace, id).await?;
    let changed = edit_in(&mut tx, (actor, &standing), workspace, &role, edit).await?;
    let Some((changed, detail)) = changed else {
        return Ok(Changed::default());
    };
    let action = AuditAction::RoleEdited;
    record(&mut tx, workspace, actor, action, None, &detail).await?;
    let changed = settled(&mut tx, actor, workspace, changed).await?;
    tx.commit().await?;
    Ok(changed)
}

/// What an edit did.
struct Edited {
    told: Changed,
    /// Those who have less by it.
    lost: Vec<UserId>,
}

/// What followed from the edit `done` for those who have less by it: roles they gave
/// themselves may go, and the channels those opened with them.
async fn settled(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    done: Edited,
) -> Result<Changed, AppError> {
    let reach = Reach::of(&mut *tx, workspace, &done.lost).await?;
    let went = losing::settle(&mut *tx, actor, workspace, &done.lost).await?;
    let changed = Changed {
        moved: reach.moved(tx).await?,
        ..done.told
    };
    Ok(changed.taking_along(went, None))
}

/// [`edit`] in the caller's transaction, whose turn it is: what it did, and how the audit log
/// says it. `None` when it was so already.
async fn edit_in(
    tx: &mut PgConnection,
    (actor, standing): (UserId, &Standing),
    workspace: WorkspaceId,
    role: &RoleRow,
    edit: Edit,
) -> Result<Option<(Edited, String)>, AppError> {
    if edit.from.is_some_and(|from| from != role.version) {
        return Err(AppError::Conflict(
            "someone else changed this role meanwhile: look at it again first",
        ));
    }
    let now = role.turns_on();
    if let Some(built_in) = role.built_in() {
        ensure_may_edit_built_in(standing, built_in, &edit)?;
    }
    // What a newer server stored stays, and is only the owner's to change around.
    let unknown = now.less(now.iter().collect());
    let then = edit.switches.map_or(now, |s| s.and(unknown));
    ensure_may_turn(standing, now, then)?;
    let (newly, lost) = (then.less(now), now.less(then));
    ensure_not_for_themselves(&mut *tx, (actor, standing), workspace, role, newly).await?;
    let mut after = role.clone();
    if let Some(name) = &edit.name {
        ensure_free(&mut *tx, workspace, role.id, name).await?;
        (after.name, after.handle) = (name.as_str().to_owned(), name.handle());
    }
    if let Some(icon) = edit.icon {
        after.icon = icon.as_str().to_owned();
    }
    if let Some(colour) = edit.colour {
        after.colour = colour.map(|c| c.as_str().to_owned());
    }
    after.mentionable = edit.mentionable.unwrap_or(role.mentionable);
    if then != now {
        let newer = role.switches.iter().filter(|n| Switch::parse(n).is_none());
        after.switches = (names(then).into_iter().map(str::to_owned))
            .chain(newer.cloned())
            .collect();
    }
    if after == *role {
        return Ok(None);
    }
    // How a role looks shows on whoever has it, an admin too. The built-in ones are an
    // admin's to change, whoever has them.
    let looks_new = RoleRow {
        switches: role.switches.clone(),
        ..after.clone()
    } != *role;
    let admins_too = looks_new && role.built_in().is_none();
    ensure_above(&mut *tx, (actor, standing), workspace, role, admins_too).await?;
    after.version += 1;
    store(&mut *tx, &after).await?;
    let turned = newly.and(lost);
    // How Everyone looks changes nothing for all those who have it, so they aren't told.
    let nobody = turned.is_empty() && role.built_in() == Some(BuiltInRole::Everyone);
    let people = match nobody {
        true => Vec::new(),
        false => holders(&mut *tx, workspace, role).await?,
    };
    let lost = match lost.is_empty() {
        true => Vec::new(),
        false => people.clone(),
    };
    let told = Changed::by(people, turned);
    Ok(Some((Edited { told, lost }, changes(role, &after))))
}

/// Admins and the owner change what everyone and moderators may do, and how those roles
/// look. Their names stay, and so does all about an admin's.
fn ensure_may_edit_built_in(
    standing: &Standing,
    role: BuiltInRole,
    edit: &Edit,
) -> Result<(), AppError> {
    let refused = if edit.name.is_some() {
        "a role every workspace has keeps its name"
    } else if !matches!(role, BuiltInRole::Everyone | BuiltInRole::Moderator) {
        "that role doesn't change"
    } else if !standing.level().is_at_least(Level::Admin) {
        return Err(AppError::Forbidden);
    } else if role == BuiltInRole::Everyone && edit.switches.is_some_and(Switches::make_staff) {
        "everyone can only have what doesn't make someone staff"
    } else {
        return Ok(());
    };
    Err(AppError::InvalidRequest(refused.into()))
}

/// Let everyone in `workspace` move people between voice rooms, or only those given it, as
/// `actor`: the setting from before there were roles (`voice.host.v1`), which is a switch of
/// Everyone's. Returns what that did: nothing when it was so already.
pub(crate) async fn let_everyone_move(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    may: bool,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let everyone = built_in_role(&mut tx, workspace, "everyone").await?;
    let move_people = Switches::of(&[Switch::MovePeople]);
    let then = match may {
        true => everyone.turns_on().and(move_people),
        false => everyone.turns_on().less(move_people),
    };
    let edit = Edit {
        switches: Some(then),
        ..Edit::default()
    };
    let changed = edit_in(&mut tx, (actor, &standing), workspace, &everyone, edit).await?;
    let Some((changed, _)) = changed else {
        return Ok(Changed::default());
    };
    let detail = match may {
        true => "everyone may move people",
        false => "moderators and up may move people",
    };
    let action = AuditAction::VoiceSettingsChanged;
    record(&mut tx, workspace, actor, action, None, detail).await?;
    let changed = settled(&mut tx, actor, workspace, changed).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Delete the custom role `id`: whoever has it loses it.
pub async fn delete(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    id: RoleId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let role = custom_role(&mut tx, workspace, id).await?;
    ensure_covers(&standing, role.turns_on())?;
    let people = holders(&mut tx, workspace, &role).await?;
    ensure_above(&mut tx, (actor, &standing), workspace, &role, true).await?;
    let reach = Reach::of(&mut tx, workspace, &people).await?;
    sqlx::query("DELETE FROM workspace_roles WHERE id = $1")
        .bind(role.id)
        .execute(&mut *tx)
        .await?;
    let action = AuditAction::RoleDeleted;
    record(&mut tx, workspace, actor, action, None, &role.name).await?;
    let went = losing::settle(&mut tx, actor, workspace, &people).await?;
    let moved = reach.moved(&mut tx).await?;
    tx.commit().await?;
    let changed = Changed {
        moved,
        ..Changed::by(people, role.turns_on())
    };
    Ok(changed.taking_along(went, None))
}

/// Give `target`, in `workspace`, the custom role `id`.
pub async fn give(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    id: RoleId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let role = custom_role(&mut tx, workspace, id).await?;
    ensure_covers(&standing, role.turns_on())?;
    let level = member(&mut tx, workspace, target).await?;
    crate::apps::agents::ensure_none(&mut tx, &[target.as_uuid()]).await?;
    if target != actor {
        // Handed on, managing roles would outlast being taken from whoever handed it on.
        let hands_on = role.turns_on().has(Switch::ManageRoles);
        let may_hand_on = !hands_on || standing.level().is_at_least(Level::Admin);
        if !may_hand_on || !standing.level().outranks(Some(level)) {
            return Err(AppError::Forbidden);
        }
    }
    let held: Vec<Uuid> = sqlx::query_scalar(
        "SELECT role_id FROM member_roles WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    if held.contains(&role.id) {
        return Ok(Changed::default());
    }
    if held.len() >= MAX_ROLES_PER_PERSON {
        return Err(AppError::Conflict(
            "they have as many roles as one person may: take one first",
        ));
    }
    reach::ensure_opens_nothing_unseen(&mut tx, actor, id).await?;
    docs::access::ensure_opens_nothing_unseen(&mut tx, actor, id).await?;
    let reach = Reach::of(&mut tx, workspace, &[target]).await?;
    sqlx::query(
        "INSERT INTO member_roles (workspace_id, user_id, role_id, given_by) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .bind(role.id)
    .bind(actor.as_uuid())
    .execute(&mut *tx)
    .await?;
    let action = AuditAction::RoleGiven;
    record(&mut tx, workspace, actor, action, Some(target), &role.name).await?;
    let moved = reach.moved(&mut tx).await?;
    tx.commit().await?;
    Ok(Changed {
        moved,
        ..Changed::by(vec![target], role.turns_on())
    })
}

/// Take the custom role `id` from `target`, and what goes with it ([`losing`]). From someone
/// level with you only if you gave it to them ([`may_undo`]).
pub async fn take(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    id: RoleId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = take_turn(&mut tx, actor, workspace).await?;
    let role = custom_role(&mut tx, workspace, id).await?;
    ensure_covers(&standing, role.turns_on())?;
    let level = member(&mut tx, workspace, target).await?;
    let giver = given_by(&mut tx, workspace, target, &role).await?;
    if target != actor && !may_undo(standing.level(), level, giver == Some(Some(actor))) {
        return Err(AppError::Forbidden);
    }
    if giver.is_none() {
        return Ok(Changed::default());
    }
    let reach = Reach::of(&mut tx, workspace, &[target]).await?;
    sqlx::query(
        "DELETE FROM member_roles WHERE workspace_id = $1 AND user_id = $2 AND role_id = $3",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .bind(role.id)
    .execute(&mut *tx)
    .await?;
    let action = AuditAction::RoleTaken;
    record(&mut tx, workspace, actor, action, Some(target), &role.name).await?;
    let went = losing::settle(&mut tx, actor, workspace, &[target]).await?;
    // Someone who puts a role down themselves knows what they gave themselves.
    let still = match target == actor {
        true => Vec::new(),
        false => losing::still(&mut tx, workspace, target, role.turns_on()).await?,
    };
    let moved = reach.moved(&mut tx).await?;
    tx.commit().await?;
    let changed = Changed {
        still,
        moved,
        ..Changed::by(vec![target], role.turns_on())
    };
    Ok(changed.taking_along(went, Some(target)))
}

/// A workspace someone is in, and the roles they hold there, by name.
#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize)]
pub struct Held {
    workspace: String,
    role: String,
    /// The custom ones.
    roles: Vec<String>,
}

/// The workspaces `user` is in and their own roles there, for the export of their data.
pub async fn exported(pool: &PgPool, user: UserId) -> Result<Vec<Held>, AppError> {
    Ok(sqlx::query_as(
        "SELECT w.name AS workspace, m.role, \
         ARRAY(SELECT r.name FROM member_roles mr JOIN workspace_roles r ON r.id = mr.role_id \
             WHERE mr.workspace_id = w.id AND mr.user_id = m.user_id ORDER BY lower(r.name)) \
             AS roles \
         FROM memberships m JOIN workspaces w ON w.id = m.workspace_id \
         WHERE m.user_id = $1 ORDER BY w.name, w.id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?)
}

/// How high `user` stands in `workspace`, whose membership stays until `tx` ends.
async fn member(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<Level, AppError> {
    sqlx::query("SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR KEY SHARE")
        .bind(workspace.as_uuid())
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?;
    standing::level_of(tx, user, workspace)
        .await?
        .ok_or(AppError::NotFound)
}

/// `actor` may make someone at `level` who holds the built-in role `from` hold `to`, neither
/// of them the owner's: admins and up, on someone below them, to a role below their own,
/// only with all that a moderator may do if it's about one, and not to one that opens a
/// private channel they can't read.
pub(crate) async fn ensure_may_set(
    tx: &mut PgConnection,
    (actor, standing): (UserId, &Standing),
    workspace: WorkspaceId,
    level: Level,
    (from, to): (Role, Role),
) -> Result<(), AppError> {
    let me = standing.level();
    if !me.is_at_least(Level::Admin) || !me.outranks(Some(level)) || !me.above(to.level()) {
        return Err(AppError::Forbidden);
    }
    if from == Role::Moderator || to == Role::Moderator {
        let moderator = built_in_role(tx, workspace, "moderator").await?;
        ensure_covers(standing, moderator.turns_on())?;
    }
    reach::ensure_setting_opens_nothing_unseen(tx, actor, workspace, (from, to)).await
}

/// `target`'s built-in role in `workspace` went `from` one `to` another, as `actor`'s doing:
/// take what they'd otherwise keep, and say whom it's to be told and held to. `reach` was
/// theirs before.
pub(crate) async fn after_setting(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    (from, to): (Role, Role),
    reach: Reach,
) -> Result<Changed, AppError> {
    let mut went = Vec::new();
    if from.level().above(to.level()) {
        went = losing::when_lowered(&mut *tx, actor, workspace, target).await?;
    }
    let changed = Changed {
        people: vec![target],
        reports: true,
        lowered: !went.is_empty(),
        ..Changed::default()
    };
    went.extend(losing::settle(&mut *tx, actor, workspace, &[target]).await?);
    let changed = Changed {
        moved: reach.moved(tx).await?,
        ..changed
    };
    Ok(changed.taking_along(went, Some(target)))
}
