//! The tree a workspace's docs stand in, as one person meets it: what's in what, how deep, and
//! what they may change. Everything that asks about a doc comes here ([`View`]), so no route can
//! forget to.
//!
//! A tree is read whole. It's a thousand short rows at the most, and the rules are plain
//! functions over it instead of SQL in every route.

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{DocId, DocKind, MAX_DOC_DEPTH, Power, UserId, WorkspaceId};

use crate::error::AppError;
use crate::moderation::{BanLock, lock_bans};
use crate::standing::Standing;

/// One doc, without what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) kind: DocKind,
    parent: Option<DocId>,
}

/// What stands in what.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Tree {
    items: HashMap<DocId, Item>,
}

impl Tree {
    async fn of(db: &mut PgConnection, workspace: WorkspaceId) -> Result<Tree, AppError> {
        #[derive(FromRow)]
        struct Row {
            id: Uuid,
            parent_id: Option<Uuid>,
            kind: String,
        }
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, parent_id, kind FROM workspace_docs WHERE workspace_id = $1",
        )
        .bind(workspace.as_uuid())
        .fetch_all(db)
        .await?;
        let item = |r: Row| {
            let item = Item {
                kind: DocKind::parse(&r.kind).unwrap_or(DocKind::Unknown),
                parent: r.parent_id.map(DocId::from_uuid),
            };
            (DocId::from_uuid(r.id), item)
        };
        Ok(Tree {
            items: rows.into_iter().map(item).collect(),
        })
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
    tree: Tree,
}

impl View {
    /// `NotFound` outside the workspace.
    pub(super) async fn of(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<View, AppError> {
        Ok(View {
            workspace,
            standing: Standing::of(&mut *db, user, workspace).await?,
            tree: Tree::of(db, workspace).await?,
        })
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
        self.tree.items.get(&doc).ok_or(AppError::NotFound)
    }

    /// How many docs they see.
    pub(super) fn count(&self) -> usize {
        self.tree.items.len()
    }

    pub(super) fn parent(&self, doc: DocId) -> Option<DocId> {
        self.tree.parent(doc)
    }

    /// They may change `doc`: its title, its text and what's directly in it. `None` is the top
    /// of the tree.
    pub(super) fn may_change(&self, doc: Option<DocId>) -> Result<(), AppError> {
        if let Some(doc) = doc {
            self.item(doc)?;
        }
        self.standing.may(Power::ManageSettings)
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
        let here = self.tree.depth(doc);
        let deepest = self.inside(doc).map(|d| self.tree.depth(d));
        self.may_put(to, deepest.max().unwrap_or(here) - here + 1)
    }

    /// They may delete `doc`: what goes then, itself first and then everything in it.
    pub(super) fn may_delete(&self, doc: DocId) -> Result<Vec<DocId>, AppError> {
        self.may_change(self.parent(doc))?;
        let going: Vec<DocId> = std::iter::once(doc).chain(self.inside(doc)).collect();
        going.iter().try_for_each(|d| self.may_change(Some(*d)))?;
        Ok(going)
    }

    /// Everything they see in `doc`, at any depth.
    fn inside(&self, doc: DocId) -> impl Iterator<Item = DocId> {
        self.tree.inside(doc)
    }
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
            };
            (doc(*id), item)
        };
        Tree {
            items: items.iter().map(item).collect(),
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

    #[test]
    fn a_loop_that_shouldnt_be_there_still_ends() {
        let t = tree(&[(1, Some(2)), (2, Some(1))]);
        assert_eq!(t.depth(doc(1)), 2);
    }
}
