//! Who sees and who changes a doc (`docs.access.v1`, docs/plans/2026-12-27-docs.md, slice 3):
//! set by those who may change the workspace's settings, on a doc they can change. What it comes
//! to for a person is [`super::tree`]'s. The rules here:
//! - whoever sets it stays in it: they're added by name if no role of theirs is listed;
//! - it names roles of this workspace, not everyone's own, and people who are in it;
//! - a role that opens a doc is given only by someone who sees that doc
//!   ([`ensure_opens_nothing_unseen`]), or managing roles would be a way in;
//! - one change at a time in a workspace, on the version its maker saw.

use std::collections::{BTreeSet, HashSet};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{
    DocChangers, DocId, MAX_DOC_PEOPLE, MAX_ROLES_PER_USE, RoleId, UserId, WorkspaceId,
};
use yapp_protocol::docs::{DocAccessResponse, SetDocAccessRequest};
use yapp_protocol::http::{AuditAction, RateLimitKind, UserDto};

use super::agents;
use super::live::Seen;
use super::tree::{CHANGE, Item, Named, SEE, View};
use super::{mentions, read, record_doc};
use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::profiles::user_dto;

/// What's said on `doc` itself of who sees and changes it, for `viewer`, who may set it.
async fn access(pool: &PgPool, viewer: UserId, doc: DocId) -> Result<DocAccessResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let view = View::at(&mut conn, viewer, doc).await?;
    view.may_set_access(doc)?;
    response(&mut conn, &view, doc).await
}

async fn response(
    db: &mut PgConnection,
    view: &View,
    doc: DocId,
) -> Result<DocAccessResponse, AppError> {
    let item = view.item(doc)?;
    let ids = |roles: &HashSet<Uuid>| -> Vec<RoleId> {
        let ids: BTreeSet<Uuid> = roles.iter().copied().collect();
        ids.into_iter().map(RoleId::from_uuid).collect()
    };
    let nobody = Named::default();
    let seen_by = item.seen_by.as_ref().unwrap_or(&nobody);
    Ok(DocAccessResponse {
        version: version(&mut *db, doc).await?,
        everyone: item.seen_by.is_none(),
        roles: ids(&seen_by.roles),
        people: people(&mut *db, &seen_by.people).await?,
        changers: item.changers,
        change_roles: ids(&item.changed_by.roles),
        change_people: people(&mut *db, &item.changed_by.people).await?,
        agents: agents::here(db, view, doc).await?,
    })
}

async fn version(db: &mut PgConnection, doc: DocId) -> Result<i32, AppError> {
    let version = sqlx::query_scalar("SELECT access_version FROM workspace_docs WHERE id = $1");
    let version = version.bind(doc.as_uuid()).fetch_optional(db).await?;
    version.ok_or(AppError::NotFound)
}

async fn people(db: &mut PgConnection, ids: &HashSet<Uuid>) -> Result<Vec<UserDto>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT id, username, display_name, avatar_id, kind = 'bot' FROM users \
         WHERE id = ANY($1) ORDER BY lower(username)",
    )
    .bind(ids.iter().copied().collect::<Vec<_>>())
    .fetch_all(db)
    .await?;
    let dto = |(id, username, name, avatar, bot)| user_dto(id, username, name, avatar, bot);
    Ok(rows.into_iter().map(dto).collect())
}

/// Have `doc` seen and changed as `req` says, as `actor`. Answers what holds then.
async fn set(
    state: &AppState,
    actor: UserId,
    doc: DocId,
    req: &SetDocAccessRequest,
) -> Result<DocAccessResponse, AppError> {
    let (mut seen_by, mut changed_by) = wanted(req)?;
    // First without waiting: only those who may set it hold others up.
    let before = View::now_at(state, actor, doc).await?;
    before.may_set_access(doc)?;
    let _turn = state.docs_live.deciding(before.workspace).await;
    let mut tx = state.pool.begin().await?;
    let view = View::in_turn_at(&mut tx, actor, doc).await?;
    view.may_set_access(doc)?;
    if version(&mut tx, doc).await? != req.from {
        return Err(AppError::Conflict(
            "someone else changed who sees this meanwhile: look at it again first",
        ));
    }
    for named in seen_by.iter_mut().chain(&mut changed_by) {
        if !view.is_among(named) {
            named.people.insert(actor.as_uuid());
        }
        ensure_known(&mut tx, view.workspace, named).await?;
    }
    let item = view.item(doc)?;
    let changed_by = changed_by.unwrap_or_default();
    if (&item.seen_by, item.changers, &item.changed_by) == (&seen_by, req.changers, &changed_by) {
        return response(&mut tx, &view, doc).await;
    }
    store(
        &mut tx,
        view.workspace,
        doc,
        req.changers,
        [(SEE, seen_by.as_ref()), (CHANGE, Some(&changed_by))],
    )
    .await?;
    let was = view;
    let view = View::at(&mut tx, actor, doc).await?;
    let now = response(&mut tx, &view, doc).await?;
    let title = read(&mut tx, doc, None).await?.summary.title;
    let is_at_top = view.parent(doc).is_none();
    let said = in_words(&mut tx, (&title, is_at_top), &now).await?;
    let action = AuditAction::DocAccessChanged;
    record_doc(&mut tx, view.workspace, actor, action, &said, doc).await?;
    let seen = Seen::after(state, &mut tx, view.workspace, vec![doc]).await?;
    tx.commit().await?;
    seen.take_hold(state);
    mentions::tell_who_sees_others(state, &was, &was.whole(doc)).await;
    Ok(now)
}

/// Whom `req` names, checked as far as it can be without looking anything up. `None` where it
/// isn't for some only.
fn wanted(req: &SetDocAccessRequest) -> Result<(Option<Named>, Option<Named>), AppError> {
    let named = |some: bool, roles: &[RoleId], people: &[UserId]| {
        if !some && !(roles.is_empty() && people.is_empty()) {
            return Err(AppError::InvalidRequest(
                "it isn't for some only: there's nobody to name".into(),
            ));
        }
        let named = Named {
            roles: roles.iter().map(|r| r.as_uuid()).collect(),
            people: people.iter().map(|p| p.as_uuid()).collect(),
        };
        if named.roles.len() > MAX_ROLES_PER_USE || named.people.len() > MAX_DOC_PEOPLE {
            return Err(AppError::InvalidRequest(format!(
                "at most {MAX_ROLES_PER_USE} roles and {MAX_DOC_PEOPLE} people for one thing"
            )));
        }
        Ok(some.then_some(named))
    };
    let by_some = req.changers == DocChangers::Some;
    Ok((
        named(!req.everyone, &req.roles, &req.people)?,
        named(by_some, &req.change_roles, &req.change_people)?,
    ))
}

/// Everyone and every role named is `workspace`'s, and no role is everyone's own: that would be
/// an open doc that looks closed.
async fn ensure_known(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    named: &Named,
) -> Result<(), AppError> {
    let roles: Vec<Uuid> = named.roles.iter().copied().collect();
    // Kept until this commits: a role deleted meanwhile takes its rows here along, and so does
    // someone who leaves.
    let found: Vec<bool> = sqlx::query_scalar(
        "SELECT builtin IS NOT DISTINCT FROM 'everyone' FROM workspace_roles \
         WHERE workspace_id = $1 AND id = ANY($2) FOR KEY SHARE",
    )
    .bind(workspace.as_uuid())
    .bind(&roles)
    .fetch_all(&mut *tx)
    .await?;
    let people: Vec<Uuid> = named.people.iter().copied().collect();
    let there: Vec<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = ANY($2) FOR KEY SHARE",
    )
    .bind(workspace.as_uuid())
    .bind(&people)
    .fetch_all(&mut *tx)
    .await?;
    if (found.len(), there.len()) != (roles.len(), people.len()) {
        return Err(AppError::NotFound);
    }
    crate::apps::agents::ensure_none(&mut *tx, &people).await?;
    match found.contains(&true) {
        true => Err(AppError::InvalidRequest(
            "that role is everyone's: say that everyone may instead".into(),
        )),
        false => Ok(()),
    }
}

async fn store(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    doc: DocId,
    changers: DocChangers,
    named: [(&str, Option<&Named>); 2],
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE workspace_docs SET seen_by_some = $2, changers = $3, \
         access_version = access_version + 1 WHERE id = $1",
    )
    .bind(doc.as_uuid())
    .bind(named.iter().any(|(what, by)| *what == SEE && by.is_some()))
    .bind((changers != DocChangers::AsAbove).then(|| changers.as_str()))
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM workspace_doc_access WHERE doc_id = $1")
        .bind(doc.as_uuid())
        .execute(&mut *tx)
        .await?;
    for (what, named) in named {
        let Some(named) = named else {
            continue;
        };
        sqlx::query(
            "INSERT INTO workspace_doc_access (workspace_id, doc_id, what, role_id, user_id) \
             SELECT $1, $2, $3, r, NULL FROM unnest($4::uuid[]) AS r \
             UNION ALL SELECT $1, $2, $3, NULL, p FROM unnest($5::uuid[]) AS p",
        )
        .bind(workspace.as_uuid())
        .bind(doc.as_uuid())
        .bind(what)
        .bind(named.roles.iter().copied().collect::<Vec<_>>())
        .bind(named.people.iter().copied().collect::<Vec<_>>())
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Give `doc` the setting `held`, because of something `actor` did to what it's in, who doesn't
/// see it. Those who do can read in the log that it's closed now.
pub(super) async fn hold(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    doc: DocId,
    held: &Item,
) -> Result<(), AppError> {
    let named = [
        (SEE, held.seen_by.as_ref()),
        (CHANGE, Some(&held.changed_by)),
    ];
    store(&mut *tx, workspace, doc, held.changers, named).await?;
    if *held == held.closed() {
        let title = read(&mut *tx, doc, None).await?.summary.title;
        let said = format!(
            "{title}: seen by the owner and admins; changed by those who manage the workspace"
        );
        let action = AuditAction::DocAccessChanged;
        record_doc(tx, workspace, actor, action, &said, doc).await?;
    }
    Ok(())
}

/// The doc called `title` and its `access`, as the audit log says it.
async fn in_words(
    db: &mut PgConnection,
    (title, is_at_top): (&str, bool),
    access: &DocAccessResponse,
) -> Result<String, AppError> {
    let mut names = Vec::new();
    for roles in [&access.roles, &access.change_roles] {
        let ids: Vec<Uuid> = roles.iter().map(|r| r.as_uuid()).collect();
        let of: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM workspace_roles WHERE id = ANY($1) ORDER BY lower(name)",
        )
        .bind(ids)
        .fetch_all(&mut *db)
        .await?;
        names.push(of);
    }
    let some = |roles: &[String], people: usize| {
        let people = match people {
            1 => "1 person added".to_owned(),
            n => format!("{n} people added"),
        };
        let mut all = roles.to_vec();
        all.push(people);
        all.join(", ")
    };
    let seen = match access.everyone {
        true => "everyone".to_owned(),
        false => some(&names[0], access.people.len()),
    };
    let changed = match access.changers {
        DocChangers::AsAbove if !is_at_top => "the same as what it's in".to_owned(),
        DocChangers::AsAbove | DocChangers::Everyone => "everyone who sees it".to_owned(),
        DocChangers::Some => some(&names[1], access.change_people.len()),
        DocChangers::Managers | DocChangers::Unknown => "those who manage the workspace".to_owned(),
    };
    Ok(format!("{title}: seen by {seen}; changed by {changed}"))
}

/// Those of `roles` that open a doc `viewer` doesn't see. One in the bin counts too: restored, it
/// would be open to them.
pub(crate) async fn opening_unseen(
    db: &mut PgConnection,
    viewer: UserId,
    roles: &[Uuid],
) -> Result<BTreeSet<Uuid>, AppError> {
    let opened: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT workspace_id, doc_id, role_id FROM workspace_doc_access \
         WHERE what = 'see' AND role_id = ANY($1)",
    )
    .bind(roles)
    .fetch_all(&mut *db)
    .await?;
    let mut unseen = BTreeSet::new();
    let places: BTreeSet<Uuid> = opened.iter().map(|(workspace, ..)| *workspace).collect();
    for place in places {
        let view = View::with_bin(&mut *db, viewer, WorkspaceId::from_uuid(place)).await?;
        let here = opened.iter().filter(|(workspace, ..)| *workspace == place);
        let hidden = here.filter(|(_, doc, _)| view.item(DocId::from_uuid(*doc)).is_err());
        unseen.extend(hidden.map(|(.., role)| *role));
    }
    Ok(unseen)
}

/// `actor` may give the role `id`: not one that opens a doc they don't see.
pub(crate) async fn ensure_opens_nothing_unseen(
    tx: &mut PgConnection,
    actor: UserId,
    id: RoleId,
) -> Result<(), AppError> {
    match opening_unseen(tx, actor, &[id.as_uuid()]).await?.is_empty() {
        true => Ok(()),
        false => Err(AppError::Conflict(
            "this role opens a doc you can't see: someone who sees it has to give it",
        )),
    }
}

/// The docs of `workspace` that `viewer` sees, or would if they weren't in the bin.
pub(crate) async fn seen_by(
    db: &mut PgConnection,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<Uuid>, AppError> {
    let view = View::with_bin(db, viewer, workspace).await?;
    Ok(view.seen().map(|doc| doc.as_uuid()).collect())
}

/// `GET /v1/docs/{id}/access`.
pub async fn get(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<Json<DocAccessResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    Ok(Json(access(&state.pool, session.user.id, id).await?))
}

/// `PUT /v1/docs/{id}/access`.
pub async fn put(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<SetDocAccessRequest>, JsonRejection>,
) -> Result<Json<DocAccessResponse>, AppError> {
    let id = parse_id::<DocId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    let me = session.user.id;
    state.limit(RateLimitKind::Roles, me)?;
    to_the_end(async move { Ok(Json(set(&state, me, id, &req).await?)) }).await
}
