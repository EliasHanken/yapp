//! Your friends and friend requests (Friends, slice 2), as the server last said: its
//! whole answer to `GET /v1/friends`, kept as JSON in one row so the lists draw at once
//! on launch. The server's word replaces it each time; it's never edited here.

use rusqlite::{OptionalExtension, params};
use yapp_protocol::friends::FriendsResponse;

use super::Cache;
use crate::error::Result;

impl Cache {
    /// The lists last stored, if any. Lists this build can't read (a newer app wrote
    /// them) read as none: the server's next answer replaces them.
    pub fn friends(&self) -> Result<Option<FriendsResponse>> {
        let json: Option<String> = self.inner.reads.with(|conn| {
            Ok(conn
                .query_row("SELECT lists FROM friends WHERE id = 1", [], |r| r.get(0))
                .optional()?)
        })?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    /// Keep `lists`, or none (a server without friends).
    pub async fn store_friends(&self, lists: Option<&FriendsResponse>) -> Result<()> {
        let json = lists
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| crate::error::ClientError::Corrupt(format!("encoding friends: {e}")))?;
        self.inner
            .writer
            .run(move |conn| {
                match json {
                    Some(json) => conn.execute(
                        "INSERT INTO friends (id, lists) VALUES (1, ?1)
                         ON CONFLICT (id) DO UPDATE SET lists = excluded.lists",
                        params![json],
                    )?,
                    None => conn.execute("DELETE FROM friends", [])?,
                };
                Ok(())
            })
            .await
    }
}
