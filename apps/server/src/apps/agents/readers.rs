//! Who reads a page or a channel, as an agent hears it before it writes there: how many people,
//! whether everybody may, and a digest that stays the same as long as they do. Never who.

use hmac::{KeyInit as _, Mac as _};
use uuid::Uuid;
use yapp_domain::{ChannelId, DocId, UserId};
use yapp_protocol::agents::AgentReadersDto;

use crate::app::AppState;
use crate::error::AppError;

/// The people, bots aside, who read something now.
pub(crate) struct Readers {
    pub people: Vec<Uuid>,
    /// It's open to everybody in the workspace, and nobody is kept out.
    pub everyone: bool,
}

/// What they read.
#[derive(Debug, Clone, Copy)]
pub(super) enum Of {
    Page(DocId),
    Channel(ChannelId),
}

impl Readers {
    pub(super) async fn told(
        self,
        state: &AppState,
        agent: UserId,
        of: Of,
    ) -> Result<AgentReadersDto, AppError> {
        let key = state
            .readers_key
            .get_or_try_init(|| crate::server_keys::key(&state.pool, "agent-readers"))
            .await?;
        Ok(AgentReadersDto {
            people: u32::try_from(self.people.len()).unwrap_or(u32::MAX),
            everyone: self.everyone,
            digest: digest(key, agent, of, self.people),
            above: Vec::new(),
        })
    }
}

/// Without `key`, which never leaves this server, nobody can try out who `people` are. Another
/// `agent` hears another one for the same people, so two agents can't put theirs together. So does
/// this one of something else, so it can't tell that a channel and a page have the same people.
///
/// All that goes in has a fixed length, one byte for what it's of and 16 for each id, and only the
/// ids at the end can be more or fewer: nothing else reads as the same bytes.
fn digest(key: &[u8; 32], agent: UserId, of: Of, mut people: Vec<Uuid>) -> String {
    people.sort_unstable();
    people.dedup();
    let (tag, id) = match &of {
        Of::Page(page) => (1, page.as_uuid()),
        Of::Channel(channel) => (2, channel.as_uuid()),
    };
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
    mac.update(agent.as_uuid().as_bytes());
    mac.update(&[tag]);
    mac.update(id.as_bytes());
    for person in people {
        mac.update(person.as_bytes());
    }
    let digest = mac.finalize().into_bytes();
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_is_of_these_people_for_this_agent_here() {
        let (key, agent) = ([7; 32], UserId::new());
        let [a, b, c] = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
        let page = Of::Page(DocId::from_uuid(a));
        let two = digest(&key, agent, page, vec![a, b]);
        assert_eq!(two.len(), 32);
        assert_eq!(digest(&key, agent, page, vec![b, a, b]), two);
        // With the same id too, a channel is no page.
        let channel = Of::Channel(ChannelId::from_uuid(a));
        let another = Of::Page(DocId::from_uuid(b));
        for other in [
            digest(&key, agent, page, vec![a, c]),
            digest(&key, agent, page, vec![a]),
            digest(&key, agent, page, vec![a, b, c]),
            digest(&key, agent, channel, vec![a, b]),
            digest(&key, agent, another, vec![a, b]),
            digest(&key, agent, another, vec![a]),
            digest(&key, UserId::new(), page, vec![a, b]),
            digest(&[8; 32], agent, page, vec![a, b]),
        ] {
            assert_ne!(other, two);
        }
    }
}
