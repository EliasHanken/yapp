//! The people this device knows: names, pictures and whether they're bots. Every place
//! that shows someone reads them here, so all show the same.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusqlite::{Connection, OptionalExtension};
use yapp_domain::{ProfileImageId, UserId};
use yapp_protocol::http::UserDto;

use super::codec::{blob, opt_uuid_at};
use super::{Cache, upsert_user};
use crate::error::Result;

/// When each person last changed while this app ran: a list the server was asked for
/// before that may still have them as they were.
#[derive(Clone, Default)]
pub(super) struct ChangedAt(Arc<Mutex<HashMap<UserId, Instant>>>);

impl ChangedAt {
    fn now(&self, user: UserId) {
        let mut at = self.0.lock().unwrap_or_else(|p| p.into_inner());
        at.insert(user, Instant::now());
    }

    pub(super) fn since(&self, user: UserId, asked: Instant) -> bool {
        let at = self.0.lock().unwrap_or_else(|p| p.into_inner());
        at.get(&user).is_some_and(|at| *at >= asked)
    }
}

impl Cache {
    /// Whether `who` changed after `asked`.
    pub(crate) fn changed_since(&self, who: UserId, asked: Instant) -> bool {
        self.inner.people_changed.since(who, asked)
    }

    /// A cached user, if known.
    pub fn user(&self, id: UserId) -> Result<Option<UserDto>> {
        self.inner.reads.with(|conn| user(conn, id))
    }

    /// Someone's name or picture changed: they are `user` from now on.
    pub async fn store_user(&self, user: UserDto) -> Result<()> {
        let changed = self.inner.people_changed.clone();
        self.inner
            .writer
            .run(move |conn| {
                changed.now(user.id);
                upsert_user(conn, &user)
            })
            .await
    }

    /// `users` as a list has them that the server was asked for at `asked`: people may have
    /// changed while this device was away. Returns whom it knew otherwise.
    pub async fn learn_users(&self, users: Vec<UserDto>, asked: Instant) -> Result<Vec<UserId>> {
        let changed = self.inner.people_changed.clone();
        self.inner
            .writer
            .run(move |conn| {
                let tx = conn.transaction()?;
                let mut otherwise = Vec::new();
                for now in users.iter().filter(|u| !changed.since(u.id, asked)) {
                    let was = user(&tx, now.id)?;
                    if was.as_ref() == Some(now) {
                        continue;
                    }
                    upsert_user(&tx, now)?;
                    otherwise.extend(was.map(|was| was.id));
                }
                tx.commit()?;
                Ok(otherwise)
            })
            .await
    }
}

pub(super) fn user(conn: &Connection, id: UserId) -> Result<Option<UserDto>> {
    Ok(conn
        .query_row(
            "SELECT username, display_name, avatar_id, bot FROM users WHERE id = ?1",
            [blob(id.as_uuid())],
            |r| {
                Ok(UserDto {
                    id,
                    username: r.get(0)?,
                    display_name: r.get(1)?,
                    avatar: opt_uuid_at(r, 2)?.map(ProfileImageId::from_uuid),
                    bot: r.get(3)?,
                })
            },
        )
        .optional()?)
}
