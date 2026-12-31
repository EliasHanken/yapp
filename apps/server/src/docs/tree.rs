//! The tree a workspace's docs stand in, as one person meets it: what's in what, how deep, who
//! sees what and who may change it. Everything that asks about a doc comes here ([`View`]), so
//! no route can forget to.
//!
//! - **Seeing narrows on the way in:** a doc is seen by those who see everything it's in and
//!   whom its own setting lets in. So whoever sees a doc sees where it stands.
//! - **Changing goes by the nearest setting** on the way out, among those who see the doc.
//!   Without one everyone who sees it does.
//! - **Deleting** is for who made it, and for those who may [`Power::ManageSettings`]: everyone
//!   may write, and nobody empties the place.
//! - **Moving** is for those who may change both places. Only those who may [`Power::ManageSettings`]
//!   open or hide a doc by it: the others take nothing out of a place that's for some only, and
//!   into one only what's theirs.
//! - **An agent** sees what its owner let it into and what's in that, down to anything with a setting
//!   of its own; and of that only what its owner sees now. It changes nothing.
//! - **The owner and admins** always see and change every doc, so nobody can lock them all out.
//!
//! A doc somebody doesn't see is never counted or named to them, here or in an error.
//!
//! **What's in the bin isn't in the tree**, so no route finds it. Only [`View::with_bin`] has both:
//! a deleted doc is there to those who'd see it, if everything it stood in were still there.
//!
//! A tree is read whole. It's a thousand short rows at the most, and the rules are plain
//! functions over it instead of SQL in every route.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{
    DocChangers, DocId, DocKind, Level, MAX_DOC_DEPTH, MAX_DOCS_EACH, Power, UserId, WorkspaceId,
};

use crate::app::AppState;
use crate::apps::agents::readers::Readers;
use crate::error::AppError;
use crate::moderation::{BanLock, lock_bans};
use crate::standing::{Standing, everyone_in, holds_role};

/// The roles and people a setting names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Named {
    pub(super) roles: HashSet<Uuid>,
    pub(super) people: HashSet<Uuid>,
}

/// One doc, without what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) kind: DocKind,
    parent: Option<DocId>,
    /// Only these see it, of those who see what it's in.
    pub(super) seen_by: Option<Named>,
    pub(super) changers: DocChangers,
    /// Whom [`DocChangers::Some`] means.
    pub(super) changed_by: Named,
    /// Who made it, if that's known.
    made_by: Option<Uuid>,
    /// It's in the bin, where this was deleted: itself, or what it stood in.
    pub(super) deleted_with: Option<DocId>,
    /// Who did that.
    deleted_by: Option<Uuid>,
}

impl Item {
    /// The same doc for the owner and admins only, until one of them lets others in. Those who
    /// manage the workspace change it then.
    pub(super) fn closed(&self) -> Item {
        Item {
            seen_by: Some(Named::default()),
            changers: DocChangers::Managers,
            changed_by: Named::default(),
            ..self.clone()
        }
    }
}

/// Who someone is to a setting.
#[derive(Debug, Clone, Default)]
struct Who {
    id: Uuid,
    roles: HashSet<Uuid>,
    /// The owner or an admin.
    runs_it: bool,
    /// It's an agent. Then nothing above opens anything to it.
    agent: Option<Box<Agent>>,
}

/// What an agent goes by.
#[derive(Debug, Clone, Default)]
struct Agent {
    /// The docs it was let into, and whether to write there.
    let_into: HashMap<DocId, bool>,
    owner: Who,
    /// What its owner may do in the workspace.
    standing: Option<Standing>,
}

impl Who {
    fn is_among(&self, named: &Named) -> bool {
        self.runs_it || named.people.contains(&self.id) || !named.roles.is_disjoint(&self.roles)
    }
}

/// How `workspace_doc_access` spells what somebody is named for.
pub(super) const SEE: &str = "see";
pub(super) const CHANGE: &str = "change";

/// What stands in what, and whom the settings name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Tree {
    items: Arc<HashMap<DocId, Item>>,
}

impl Tree {
    /// With what's in the bin if `with_bin`.
    async fn of(
        db: &mut PgConnection,
        workspace: WorkspaceId,
        with_bin: bool,
    ) -> Result<Tree, AppError> {
        #[derive(FromRow)]
        struct Row {
            id: Uuid,
            parent_id: Option<Uuid>,
            kind: String,
            seen_by_some: bool,
            changers: Option<String>,
            made_by: Option<Uuid>,
            deleted_with: Option<Uuid>,
            deleted_by: Option<Uuid>,
        }
        #[derive(FromRow)]
        struct NamedRow {
            doc_id: Uuid,
            what: String,
            role_id: Option<Uuid>,
            user_id: Option<Uuid>,
        }
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, parent_id, kind, seen_by_some, changers, made_by, deleted_with, deleted_by \
             FROM workspace_docs WHERE workspace_id = $1 AND ($2 OR deleted_with IS NULL)",
        )
        .bind(workspace.as_uuid())
        .bind(with_bin)
        .fetch_all(&mut *db)
        .await?;
        let item = |r: Row| {
            let item = Item {
                kind: DocKind::parse(&r.kind).unwrap_or(DocKind::Unknown),
                parent: r.parent_id.map(DocId::from_uuid),
                seen_by: r.seen_by_some.then(Named::default),
                changers: match r.changers {
                    // One a newer server stored names nobody here.
                    Some(who) => DocChangers::parse(&who).unwrap_or(DocChangers::Unknown),
                    None => DocChangers::AsAbove,
                },
                changed_by: Named::default(),
                made_by: r.made_by,
                deleted_with: r.deleted_with.map(DocId::from_uuid),
                deleted_by: r.deleted_by,
            };
            (DocId::from_uuid(r.id), item)
        };
        let mut items: HashMap<DocId, Item> = rows.into_iter().map(item).collect();
        let named: Vec<NamedRow> = sqlx::query_as(
            "SELECT doc_id, what, role_id, user_id FROM workspace_doc_access \
             WHERE workspace_id = $1",
        )
        .bind(workspace.as_uuid())
        .fetch_all(db)
        .await?;
        for row in named {
            let Some(item) = items.get_mut(&DocId::from_uuid(row.doc_id)) else {
                continue;
            };
            let named = match row.what.as_str() {
                SEE => item.seen_by.as_mut(),
                CHANGE => Some(&mut item.changed_by),
                _ => None,
            };
            if let Some(named) = named {
                named.roles.extend(row.role_id);
                named.people.extend(row.user_id);
            }
        }
        Ok(Tree {
            items: Arc::new(items),
        })
    }

    fn sees(&self, who: &Who, doc: DocId) -> bool {
        if let Some(agent) = &who.agent {
            return self.let_into(agent, doc).is_some() && self.sees(&agent.owner, doc);
        }
        self.items.contains_key(&doc)
            && self.up_from(doc).all(|at| {
                let seen_by = self.items.get(&at).and_then(|i| i.seen_by.as_ref());
                seen_by.is_none_or(|named| who.is_among(named))
            })
    }

    /// What `agent` was let into that has `doc` in it, or is it. Not past something with a setting
    /// of its own: whoever let it in outside said nothing of that.
    fn let_into(&self, agent: &Agent, doc: DocId) -> Option<DocId> {
        for at in self.up_from(doc) {
            if agent.let_into.contains_key(&at) {
                return Some(at);
            }
            if self.items.get(&at)?.seen_by.is_some() {
                return None;
            }
        }
        None
    }

    /// Whether everyone in the workspace sees `doc`.
    fn is_open(&self, doc: DocId) -> bool {
        self.sees(&Who::default(), doc)
    }

    /// The nearest that says who changes `doc`: itself, or what it's in.
    fn changers(&self, doc: DocId) -> Option<&Item> {
        let mut up = self.up_from(doc).filter_map(|at| self.items.get(&at));
        up.find(|item| item.changers != DocChangers::AsAbove)
    }

    /// Who changes what's in `place` (`None`: the top) and says nothing itself.
    fn changers_in(&self, place: Option<DocId>) -> (DocChangers, Named) {
        let nearest = place.and_then(|place| self.changers(place));
        nearest.map_or((DocChangers::Everyone, Named::default()), |item| {
            (item.changers, item.changed_by.clone())
        })
    }

    /// Whom `place` and what it's in are for, each that is for some only.
    fn seen_by_around(&self, place: Option<DocId>) -> Vec<&Named> {
        let around = place.into_iter().flat_map(|place| self.up_from(place));
        around
            .filter_map(|at| self.items.get(&at)?.seen_by.as_ref())
            .collect()
    }

    fn parent(&self, doc: DocId) -> Option<DocId> {
        self.items.get(&doc)?.parent
    }

    /// `doc` and what it stands in, from the inside out. No longer than there are docs, so a
    /// loop, which nothing can make, wouldn't hang the server.
    fn up_from(&self, doc: DocId) -> impl Iterator<Item = DocId> {
        std::iter::successors(Some(doc), |at| self.parent(*at)).take(self.items.len())
    }

    /// How deep `doc` stands: 1 at the top.
    fn depth(&self, doc: DocId) -> usize {
        self.up_from(doc).count()
    }

    fn is_in(&self, doc: DocId, outer: DocId) -> bool {
        self.up_from(doc).skip(1).any(|at| at == outer)
    }

    /// Everything in `doc`, at any depth.
    fn inside(&self, doc: DocId) -> impl Iterator<Item = DocId> {
        self.items
            .keys()
            .copied()
            .filter(move |d| self.is_in(*d, doc))
    }
}

/// A workspace's docs, for one person.
pub(super) struct View {
    pub(super) workspace: WorkspaceId,
    standing: Standing,
    who: Who,
    tree: Tree,
    /// Those of them they see.
    seen: HashSet<DocId>,
}

impl View {
    /// `NotFound` outside the workspace.
    pub(super) async fn of(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<View, AppError> {
        // First, so that nothing is read for someone outside it.
        let (standing, who) = View::who(&mut *db, user, workspace).await?;
        let tree = Tree::of(db, workspace, false).await?;
        Ok(View::with(workspace, standing, who, tree))
    }

    /// [`Self::of`], and what's in the bin as well.
    pub(super) async fn with_bin(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<View, AppError> {
        let (standing, who) = View::who(&mut *db, user, workspace).await?;
        let tree = Tree::of(db, workspace, true).await?;
        Ok(View::with(workspace, standing, who, tree))
    }

    /// Each of `users`' view of `workspace`; none for someone who isn't in it.
    pub(super) async fn of_each(
        db: &mut PgConnection,
        users: HashSet<UserId>,
        workspace: WorkspaceId,
    ) -> Result<HashMap<UserId, View>, AppError> {
        let tree = Tree::of(&mut *db, workspace, false).await?;
        let mut views = HashMap::new();
        for user in users {
            match View::who(&mut *db, user, workspace).await {
                Ok((standing, who)) => {
                    let view = View::with(workspace, standing, who, tree.clone());
                    views.insert(user, view);
                }
                Err(AppError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(views)
    }

    async fn who(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<(Standing, Who), AppError> {
        let (standing, who, is_agent) = View::member(&mut *db, user, workspace).await?;
        if !is_agent {
            return Ok((standing, who));
        }
        // One whose owner isn't known, or isn't there any more, sees nothing at all.
        let owner: Option<Uuid> =
            sqlx::query_scalar("SELECT owner_id FROM agents WHERE bot_id = $1")
                .bind(user.as_uuid())
                .fetch_optional(&mut *db)
                .await?;
        let owner = UserId::from_uuid(owner.ok_or(AppError::NotFound)?);
        let (owners, owner, _) = View::member(&mut *db, owner, workspace).await?;
        let let_into: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT doc_id, may = 'write' FROM agent_places \
             WHERE bot_id = $1 AND doc_id IS NOT NULL",
        )
        .bind(user.as_uuid())
        .fetch_all(db)
        .await?;
        let agent = Agent {
            let_into: (let_into.into_iter())
                .map(|(doc, writes)| (DocId::from_uuid(doc), writes))
                .collect(),
            owner,
            standing: Some(owners),
        };
        let who = Who {
            id: user.as_uuid(),
            agent: Some(Box::new(agent)),
            ..Who::default()
        };
        Ok((standing, who))
    }

    /// A member as if they were a person, and whether they're an agent.
    async fn member(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<(Standing, Who, bool), AppError> {
        let standing = Standing::of(&mut *db, user, workspace).await?;
        let (is_agent, roles): (bool, Vec<Uuid>) = sqlx::query_as(concat!(
            "SELECT m.only_let_in, ARRAY(SELECT wr.id FROM workspace_roles wr \
             WHERE wr.workspace_id = m.workspace_id AND ",
            holds_role!("m", "wr"),
            ") FROM memberships m WHERE m.workspace_id = $1 AND m.user_id = $2"
        ))
        .bind(workspace.as_uuid())
        .bind(user.as_uuid())
        .fetch_optional(db)
        .await?
        .ok_or(AppError::NotFound)?;
        let who = Who {
            id: user.as_uuid(),
            roles: roles.into_iter().collect(),
            runs_it: standing.level().is_at_least(Level::Admin),
            agent: None,
        };
        Ok((standing, who, is_agent))
    }

    fn with(workspace: WorkspaceId, standing: Standing, who: Who, tree: Tree) -> View {
        let seen = tree.items.keys().copied();
        View {
            workspace,
            standing,
            seen: seen.filter(|doc| tree.sees(&who, *doc)).collect(),
            who,
            tree,
        }
    }

    /// Of the workspace `doc` is in: `NotFound` unless they see that doc.
    pub(super) async fn at(
        db: &mut PgConnection,
        user: UserId,
        doc: DocId,
    ) -> Result<View, AppError> {
        let workspace: Option<Uuid> =
            sqlx::query_scalar("SELECT workspace_id FROM workspace_docs WHERE id = $1")
                .bind(doc.as_uuid())
                .fetch_optional(&mut *db)
                .await?;
        let workspace = WorkspaceId::from_uuid(workspace.ok_or(AppError::NotFound)?);
        let view = View::of(db, user, workspace).await?;
        view.item(doc)?;
        Ok(view)
    }

    /// [`Self::at`], before anyone's turn is waited for: the connection it takes is given back.
    pub(super) async fn now_at(
        state: &AppState,
        user: UserId,
        doc: DocId,
    ) -> Result<View, AppError> {
        let mut conn = state.pool.acquire().await?;
        View::at(&mut conn, user, doc).await
    }

    /// [`Self::at`], as the only one changing the tree until `tx` ends. Read again once it's
    /// their turn: the doc may be gone by then, or be closed to them.
    pub(super) async fn in_turn_at(
        tx: &mut PgConnection,
        user: UserId,
        doc: DocId,
    ) -> Result<View, AppError> {
        // First without waiting: only those who see it hold others up.
        let before = View::at(&mut *tx, user, doc).await?;
        lock_bans(&mut *tx, before.workspace, BanLock::Change).await?;
        View::at(tx, user, doc).await
    }

    /// `doc`, if they see it.
    pub(super) fn item(&self, doc: DocId) -> Result<&Item, AppError> {
        let seen = self.seen.contains(&doc);
        let item = self.tree.items.get(&doc).filter(|_| seen);
        item.ok_or(AppError::NotFound)
    }

    /// How many docs they see.
    pub(super) fn count(&self) -> usize {
        self.seen.len()
    }

    /// How many there are, whoever sees them: for the workspace's own limit, which says no
    /// number.
    pub(super) fn count_of_all(&self) -> usize {
        self.tree.items.len()
    }

    /// `doc` and everything in it, whoever sees it.
    pub(super) fn whole(&self, doc: DocId) -> Vec<DocId> {
        std::iter::once(doc).chain(self.tree.inside(doc)).collect()
    }

    /// Whether the person `now` is for saw another part of `docs` when the tree was as it is here.
    pub(super) fn differs_for(&self, now: &View, docs: impl IntoIterator<Item = DocId>) -> bool {
        let mut docs = docs.into_iter();
        docs.any(|doc| self.tree.sees(&now.who, doc) != now.seen.contains(&doc))
    }

    pub(super) fn seen(&self) -> impl Iterator<Item = DocId> {
        self.seen.iter().copied()
    }

    pub(super) fn is_agent(&self) -> bool {
        self.who.agent.is_some()
    }

    /// They may change the workspace's settings.
    pub(super) fn manages(&self) -> bool {
        self.standing.may(Power::ManageSettings).is_ok()
    }

    pub(super) fn is_among(&self, named: &Named) -> bool {
        self.who.is_among(named)
    }

    pub(super) fn parent(&self, doc: DocId) -> Option<DocId> {
        self.tree.parent(doc)
    }

    /// Whether `doc`, or something it's in, is for some only.
    pub(super) fn is_closed(&self, doc: DocId) -> bool {
        !self.tree.seen_by_around(Some(doc)).is_empty()
    }

    /// The people of the workspace, bots aside, who see `doc`, and whether everybody there does.
    pub(super) async fn people_who_see(
        &self,
        db: &mut PgConnection,
        doc: DocId,
    ) -> Result<Readers, AppError> {
        self.item(doc)?;
        let standings = everyone_in(&mut *db, self.workspace).await?;
        let people: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(concat!(
            "SELECT m.user_id, ARRAY(SELECT wr.id FROM workspace_roles wr \
             WHERE wr.workspace_id = m.workspace_id AND ",
            holds_role!("m", "wr"),
            ") FROM memberships m JOIN users u ON u.id = m.user_id \
             WHERE m.workspace_id = $1 AND u.kind <> 'bot'"
        ))
        .bind(self.workspace.as_uuid())
        .fetch_all(db)
        .await?;
        let sees = |(id, roles): &(Uuid, Vec<Uuid>)| {
            let standing = standings.get(&UserId::from_uuid(*id));
            let who = Who {
                id: *id,
                roles: roles.iter().copied().collect(),
                runs_it: standing.is_some_and(|s| s.level().is_at_least(Level::Admin)),
                agent: None,
            };
            self.tree.sees(&who, doc)
        };
        let seen = people.iter().filter(|one| sees(one));
        Ok(Readers {
            people: seen.map(|(id, _)| *id).collect(),
            everyone: self.tree.is_open(doc),
        })
    }

    /// `doc` and what it's in, from the inside out.
    pub(super) fn up_from(&self, doc: DocId) -> impl Iterator<Item = DocId> {
        self.tree.up_from(doc)
    }

    /// The pages that `doc` is in, from the inside out, as far as they see them.
    pub(super) fn pages_above(&self, doc: DocId) -> Vec<DocId> {
        let above = self.tree.up_from(doc).skip(1);
        let is_page = |at: &DocId| self.item(*at).is_ok_and(|item| item.kind.is_page());
        above.filter(is_page).collect()
    }

    /// If this is an agent's: what it was let into that `doc` is in, or is.
    pub(super) fn let_into(&self, doc: DocId) -> Option<DocId> {
        self.item(doc).ok()?;
        self.tree.let_into(self.who.agent.as_deref()?, doc)
    }

    /// They may change `doc`: its title, its text and what's directly in it. `None` is the top
    /// of the tree. Never an agent, which has [`Self::agent_may_change`].
    pub(super) fn may_change(&self, doc: Option<DocId>) -> Result<(), AppError> {
        if let Some(doc) = doc {
            self.item(doc)?;
        }
        match self.who.agent {
            Some(_) => Err(AppError::Forbidden),
            None => self.may_change_as(&self.who, &self.standing, doc),
        }
    }

    /// If this is an agent's: it may change what the page `doc` says, and make pages in it. It was
    /// let in to write, by the nearest place it was let into, and its owner may change that page
    /// themselves.
    pub(super) fn agent_may_change(&self, doc: DocId) -> Result<(), AppError> {
        let kind = self.item(doc)?.kind;
        let agent = self.who.agent.as_deref().ok_or(AppError::Forbidden)?;
        // It isn't told of folders.
        if !kind.is_page() {
            return Err(AppError::NotFound);
        }
        let place = self.tree.let_into(agent, doc);
        let writes = place.and_then(|place| agent.let_into.get(&place));
        match (writes, &agent.standing) {
            (Some(true), Some(owners)) => self.may_change_as(&agent.owner, owners, Some(doc)),
            _ => Err(AppError::Forbidden),
        }
    }

    /// `who`, with this `standing`, may change `doc`, which they see.
    fn may_change_as(
        &self,
        who: &Who,
        standing: &Standing,
        doc: Option<DocId>,
    ) -> Result<(), AppError> {
        let nearest = doc.and_then(|doc| self.tree.changers(doc));
        let changers = nearest.map_or(DocChangers::Everyone, |item| item.changers);
        match (changers, nearest) {
            // Whatever is said there.
            _ if who.runs_it => standing.may_act(),
            (DocChangers::Everyone, _) => standing.may_act_as_anyone(),
            (DocChangers::Some, Some(item)) if who.is_among(&item.changed_by) => standing.may_act(),
            (DocChangers::AsAbove | DocChangers::Managers, _) => {
                standing.may(Power::ManageSettings)
            }
            (DocChangers::Some | DocChangers::Unknown, _) => Err(AppError::Forbidden),
        }
    }

    /// They may write about `doc`: everyone who sees it, as they'd write a message.
    pub(super) fn may_comment(&self, doc: DocId) -> Result<(), AppError> {
        self.item(doc)?;
        match self.who.agent {
            Some(_) => Err(AppError::Forbidden),
            None => self.standing.may_act_as_anyone(),
        }
    }

    /// They may say who sees and changes `doc`.
    pub(super) fn may_set_access(&self, doc: DocId) -> Result<(), AppError> {
        self.item(doc)?;
        self.standing.may(Power::ManageSettings)?;
        self.may_change(Some(doc))
    }

    /// They may put something `high` levels high into `place` (`None`: the top), as far as
    /// they see how deep that gets.
    pub(super) fn may_put(&self, place: Option<DocId>, high: usize) -> Result<(), AppError> {
        self.may_change(place)?;
        let over = place.map_or(0, |doc| self.tree.depth(doc));
        match over + high <= MAX_DOC_DEPTH {
            true => Ok(()),
            false => Err(AppError::InvalidRequest(format!(
                "docs stand at most {MAX_DOC_DEPTH} deep"
            ))),
        }
    }

    /// They may take `doc` from where it is and put it into `to`.
    pub(super) fn may_move(&self, doc: DocId, to: Option<DocId>) -> Result<(), AppError> {
        self.may_change(Some(doc))?;
        self.may_change(self.parent(doc))?;
        // Before anything is said of where it is.
        self.may_change(to)?;
        if to.is_some_and(|to| to == doc || self.tree.is_in(to, doc)) {
            return Err(AppError::InvalidRequest(
                "a doc can't go inside itself".into(),
            ));
        }
        self.may_change_who_sees(doc, to)?;
        let here = self.tree.depth(doc);
        let deepest = self.inside(doc).map(|d| self.tree.depth(d));
        self.may_put(to, deepest.max().unwrap_or(here) - here + 1)
    }

    /// They may have `doc` seen by whom `to` is for, instead of whom it's among now: where that's
    /// not the same, it takes what setting it takes. Whoever made all of it may close it off, too.
    ///
    /// Only what they see counts. That something else is in it isn't said by refusing it.
    fn may_change_who_sees(&self, doc: DocId, to: Option<DocId>) -> Result<(), AppError> {
        let from = self.tree.seen_by_around(self.parent(doc));
        let into = self.tree.seen_by_around(to);
        let leaves = from.iter().any(|named| !into.contains(named));
        let enters = into.iter().any(|named| !from.contains(named));
        let mut going = std::iter::once(doc).chain(self.inside(doc));
        let may = self.manages() || !leaves && (!enters || going.all(|d| self.is_theirs(d)));
        match may {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }

    /// They made `doc`, or manage the workspace: what it takes to delete it, besides changing it.
    /// Its place is no way around it.
    fn is_theirs(&self, doc: DocId) -> bool {
        let made_by = self.tree.items.get(&doc).and_then(|item| item.made_by);
        self.manages() || made_by == Some(self.who.id)
    }

    /// They may delete `doc` itself, as far as it's about that and not its place or what's in it.
    pub(super) fn may_delete_it(&self, doc: DocId) -> Result<(), AppError> {
        self.may_change(Some(doc))?;
        match self.is_theirs(doc) {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }

    /// How many more docs they may make in `place` before theirs are a lot; `None` if nothing
    /// counts: they manage the workspace, or were named to change what's there.
    pub(super) fn share_left(&self, place: Option<DocId>) -> Option<usize> {
        let is_everyones = |place| self.tree.changers_in(place).0 == DocChangers::Everyone;
        if self.manages() || !is_everyones(place) {
            return None;
        }
        let items = self.tree.items.iter();
        let made = items.filter(|(doc, item)| {
            let is_theirs = item.made_by == Some(self.who.id) && item.deleted_with.is_none();
            is_theirs && is_everyones(Some(**doc))
        });
        Some(MAX_DOCS_EACH.saturating_sub(made.count()))
    }

    /// They may delete `doc`: what goes then, itself first and then everything in it.
    pub(super) fn may_delete(&self, doc: DocId) -> Result<Vec<DocId>, AppError> {
        self.may_change(self.parent(doc))?;
        let going: Vec<DocId> = std::iter::once(doc).chain(self.inside(doc)).collect();
        going.iter().try_for_each(|d| self.may_delete_it(*d))?;
        Ok(going)
    }

    /// What was deleted together, by the outermost of it: all of it that they see, that one first.
    pub(super) fn deleted(&self) -> HashMap<DocId, Vec<DocId>> {
        let mut deleted: HashMap<DocId, Vec<DocId>> = HashMap::new();
        for doc in self.seen() {
            let with = self.tree.items.get(&doc).and_then(|item| item.deleted_with);
            if let Some(with) = with.filter(|with| self.seen.contains(with)) {
                let docs = deleted.entry(with).or_default();
                let at = if doc == with { 0 } else { docs.len() };
                docs.insert(at, doc);
            }
        }
        deleted
    }

    /// They may restore `docs`, one of [`Self::deleted`]: whoever may delete them there now, and
    /// did. What somebody else took down stays down until one who manages the workspace says so.
    pub(super) fn may_restore(&self, docs: &[DocId]) -> Result<(), AppError> {
        self.may_change(docs.first().and_then(|doc| self.parent(*doc)))?;
        docs.iter().try_for_each(|doc| self.may_delete_it(*doc))?;
        let by_them = |doc: &DocId| {
            let item = self.tree.items.get(doc);
            item.is_some_and(|item| item.deleted_by == Some(self.who.id))
        };
        match self.manages() || docs.iter().all(by_them) {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }

    /// Everything that was deleted with `doc`, itself among it, whoever sees it.
    pub(super) fn deleted_with(&self, doc: DocId) -> Vec<DocId> {
        let docs = self.tree.items.iter();
        let with = docs.filter(|(_, item)| item.deleted_with == Some(doc));
        with.map(|(doc, _)| *doc).collect()
    }

    /// `docs`, which were deleted with `doc`, fit where that stood: it's still there, and not too
    /// deep by now.
    pub(super) fn fits_back(&self, doc: DocId, docs: &[DocId]) -> bool {
        let is_there = |parent: DocId| {
            let item = self.tree.items.get(&parent);
            item.is_some_and(|item| item.deleted_with.is_none())
        };
        self.parent(doc).is_none_or(is_there)
            && docs
                .iter()
                .all(|doc| self.tree.depth(*doc) <= MAX_DOC_DEPTH)
    }

    /// Everything they see in `doc`, at any depth.
    pub(super) fn inside(&self, doc: DocId) -> impl Iterator<Item = DocId> {
        self.tree.inside(doc).filter(|d| self.seen.contains(d))
    }

    /// Of the docs they don't see, those that stand right in one of `going`. They have a
    /// setting of their own: without one they'd be seen.
    pub(super) fn unseen_in(&self, going: &[DocId]) -> Vec<DocId> {
        let docs = self.tree.items.iter();
        docs.filter(|(doc, item)| {
            !self.seen.contains(doc) && item.parent.is_some_and(|p| going.contains(&p))
        })
        .map(|(doc, _)| *doc)
        .collect()
    }

    /// The setting that `unseen`, which they don't see, needs before `moved` goes into `to`: that
    /// doc itself, or one it's in. With it nobody sees or changes the doc there who couldn't where
    /// it is. They can't be asked about it, or refused, as that would say that something is there.
    ///
    /// - If a place it leaves is for some only, and nothing around `to` is for just the same,
    ///   others could see it: it's [`Item::closed`].
    /// - If others change what's in `to`, it keeps those who change it now.
    pub(super) fn held_when_moved(
        &self,
        unseen: DocId,
        moved: DocId,
        to: Option<DocId>,
    ) -> Option<Item> {
        let item = self.tree.items.get(&unseen)?;
        let from = self.parent(moved);
        let around = self.tree.seen_by_around(to);
        let mut left = self.tree.seen_by_around(from).into_iter();
        if left.any(|named| !around.contains(&named)) {
            return Some(item.closed());
        }
        let (changers, changed_by) = self.tree.changers_in(from);
        let mut going = (self.tree.up_from(unseen))
            .take_while(|at| Some(*at) != from)
            .filter_map(|at| self.tree.items.get(&at));
        let goes_by_place = going.all(|item| item.changers == DocChangers::AsAbove);
        let same = self.tree.changers_in(to) == (changers, changed_by.clone());
        (goes_by_place && !same).then(|| Item {
            changers,
            changed_by,
            ..item.clone()
        })
    }
}

/// The docs of `workspace` that everyone there sees, or would if they weren't in the bin.
pub(super) async fn open_to_all(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<DocId>, AppError> {
    let tree = Tree::of(db, workspace, true).await?;
    let docs = tree.items.keys().copied();
    Ok(docs.filter(|doc| tree.is_open(*doc)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Docs named by number, each with what it's in.
    fn tree(items: &[(u128, Option<u128>)]) -> Tree {
        let item = |(id, parent): &(u128, Option<u128>)| {
            let item = Item {
                kind: DocKind::Page,
                parent: parent.map(doc),
                seen_by: None,
                changers: DocChangers::AsAbove,
                changed_by: Named::default(),
                made_by: None,
                deleted_with: None,
                deleted_by: None,
            };
            (doc(*id), item)
        };
        Tree {
            items: Arc::new(items.iter().map(item).collect()),
        }
    }

    fn doc(n: u128) -> DocId {
        DocId::from_uuid(Uuid::from_u128(n))
    }

    #[test]
    fn a_doc_knows_what_its_in_and_whats_in_it() {
        let t = tree(&[
            (1, None),
            (2, Some(1)),
            (3, Some(2)),
            (4, Some(1)),
            (5, None),
        ]);
        assert_eq!((t.depth(doc(1)), t.depth(doc(3))), (1, 3));
        let mut inside: Vec<DocId> = t.inside(doc(1)).collect();
        inside.sort();
        assert_eq!(inside, [doc(2), doc(3), doc(4)]);
        assert_eq!(t.inside(doc(5)).count(), 0);
        assert!(t.is_in(doc(3), doc(1)) && !t.is_in(doc(1), doc(3)));
        assert!(!t.is_in(doc(1), doc(1)));
    }

    fn set(t: &mut Tree, n: u128) -> &mut Item {
        let items = Arc::get_mut(&mut t.items).unwrap();
        items.get_mut(&doc(n)).unwrap()
    }

    fn people(ids: &[u128]) -> Named {
        Named {
            people: ids.iter().map(|n| Uuid::from_u128(*n)).collect(),
            ..Named::default()
        }
    }

    fn who(id: u128) -> Who {
        Who {
            id: Uuid::from_u128(id),
            ..Who::default()
        }
    }

    #[test]
    fn seeing_narrows_on_the_way_in() {
        let mut t = tree(&[(1, None), (2, Some(1)), (3, Some(2)), (4, None)]);
        set(&mut t, 1).seen_by = Some(people(&[70, 71]));
        // One of them isn't let into what it's in.
        set(&mut t, 2).seen_by = Some(people(&[71, 72]));
        let sees = |id: u128| [1, 2, 3, 4].map(|n| t.sees(&who(id), doc(n)));
        assert_eq!(sees(70), [true, false, false, true]);
        assert_eq!(sees(71), [true, true, true, true]);
        assert_eq!(sees(72), [false, false, false, true]);
        let admin = Who {
            runs_it: true,
            ..who(73)
        };
        assert!(t.sees(&admin, doc(3)) && !t.sees(&admin, doc(9)));
        assert!(t.is_open(doc(4)) && !t.is_open(doc(3)));
    }

    #[test]
    fn a_role_lets_in_whoever_holds_it() {
        let role = Uuid::from_u128(50);
        let named = Named {
            roles: HashSet::from([role]),
            ..Named::default()
        };
        let holder = Who {
            roles: HashSet::from([role]),
            ..who(70)
        };
        assert!(holder.is_among(&named) && !who(70).is_among(&named));
    }

    #[test]
    fn who_changes_a_doc_is_said_by_the_nearest() {
        let mut t = tree(&[(1, None), (2, Some(1)), (3, Some(2))]);
        assert_eq!(t.changers(doc(3)), None);
        set(&mut t, 1).changers = DocChangers::Everyone;
        assert_eq!(t.changers(doc(3)).unwrap().changers, DocChangers::Everyone);
        set(&mut t, 3).changers = DocChangers::Managers;
        assert_eq!(t.changers(doc(3)).unwrap().changers, DocChangers::Managers);
        assert_eq!(t.changers(doc(2)).unwrap().changers, DocChangers::Everyone);
    }

    fn agent(let_into: &[u128], owner: Who) -> Who {
        let let_into = let_into.iter().map(|n| (doc(*n), false)).collect();
        let agent = Agent {
            let_into,
            owner,
            standing: None,
        };
        Who {
            agent: Some(Box::new(agent)),
            ..who(90)
        }
    }

    #[test]
    fn an_agent_sees_what_it_was_let_into_and_its_owner_sees() {
        // 1 holds 2, which holds 3; 4 stands beside them.
        let mut t = tree(&[(1, None), (2, Some(1)), (3, Some(2)), (4, None)]);
        let sees = |t: &Tree, who: &Who| [1, 2, 3, 4].map(|n| t.sees(who, doc(n)));
        assert_eq!(sees(&t, &agent(&[], who(70))), [false; 4]);
        let in_2 = agent(&[2], who(70));
        assert_eq!(sees(&t, &in_2), [false, true, true, false]);
        // Naming the agent itself, or a role it might have, opens nothing.
        set(&mut t, 4).seen_by = Some(people(&[70, 90]));
        assert_eq!(sees(&t, &in_2), [false, true, true, false]);
        // What it's let into may be closed, and what's closed further in isn't part of it, though
        // its owner sees it.
        set(&mut t, 2).seen_by = Some(people(&[70]));
        set(&mut t, 3).seen_by = Some(people(&[70]));
        assert_eq!(sees(&t, &in_2), [false, true, false, false]);
        assert_eq!(
            sees(&t, &agent(&[2, 3], who(70))),
            [false, true, true, false]
        );
        // An owner who's kept out keeps it out, at any height.
        set(&mut t, 1).seen_by = Some(people(&[71]));
        assert_eq!(sees(&t, &in_2), [false; 4]);
    }

    #[test]
    fn a_loop_that_shouldnt_be_there_still_ends() {
        let t = tree(&[(1, Some(2)), (2, Some(1))]);
        assert_eq!(t.depth(doc(1)), 2);
    }
}
