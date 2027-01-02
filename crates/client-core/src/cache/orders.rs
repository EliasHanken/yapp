//! Your orders to agents as this device holds them: what you chose with each ([`AgentChoice`]). The
//! server tells that to nobody, so it's known only of those that were sent from here.

use rusqlite::{OptionalExtension as _, params};
use yapp_domain::MessageId;

use super::Cache;
use super::codec::blob;
use crate::agents::AgentChoice;
use crate::error::Result;

impl Cache {
    /// What you chose with your message `order`, if it was sent from here and with a choice.
    pub fn choice_of(&self, order: MessageId) -> Result<Option<AgentChoice>> {
        self.inner.reads.with(|conn| {
            let mut find =
                conn.prepare_cached("SELECT agent_choice FROM messages WHERE id = ?1")?;
            let kept = find
                .query_row([blob(order.as_uuid())], |r| r.get::<_, Option<String>>(0))
                .optional()?;
            Ok(kept.flatten().map(|kept| AgentChoice::read(&kept)))
        })
    }

    /// The choices of your messages that answer `message`, those on their way too.
    pub fn choices_behind(&self, message: MessageId) -> Result<Vec<AgentChoice>> {
        self.inner.reads.with(|conn| {
            let mut find = conn.prepare_cached(
                // What was written here came after it, so older rows needn't be looked through.
                "SELECT m.agent_choice FROM messages p JOIN messages m ON m.local_id > p.local_id
                 WHERE p.id = ?1 AND m.channel_id = p.channel_id AND m.reply_to = ?1
                   AND m.agent_choice IS NOT NULL",
            )?;
            let kept =
                find.query_map(params![blob(message.as_uuid())], |r| r.get::<_, String>(0))?;
            let kept = kept.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(kept.iter().map(|kept| AgentChoice::read(kept)).collect())
        })
    }

    #[cfg(feature = "testing")]
    pub(crate) async fn pretend_choice_of(
        &self,
        order: MessageId,
        choice: AgentChoice,
    ) -> Result<()> {
        let set = move |conn: &mut rusqlite::Connection| {
            conn.execute(
                "UPDATE messages SET agent_choice = ?2 WHERE id = ?1",
                params![blob(order.as_uuid()), choice.kept()],
            )?;
            Ok(())
        };
        self.inner.writer.run(set).await
    }

    #[cfg(feature = "testing")]
    pub(crate) fn last_choice(&self) -> Result<Option<AgentChoice>> {
        self.inner.reads.with(|conn| {
            let last =
                "SELECT m.agent_choice FROM outbox o JOIN messages m ON m.local_id = o.local_id
                 ORDER BY o.local_id DESC LIMIT 1";
            let kept = conn
                .query_row(last, [], |r| r.get::<_, Option<String>>(0))
                .optional()?;
            Ok(kept.flatten().map(|kept| AgentChoice::read(&kept)))
        })
    }
}
