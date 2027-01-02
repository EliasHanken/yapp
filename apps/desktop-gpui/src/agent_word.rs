//! What an agent does right now (`agents.doing.v1`), in words and as its ball shows it. A word
//! is only ever one that the server told: nothing here guesses.

use yapp_client_core::agent_doing::AgentDoing;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::agent_doing::{AgentDoingKind, MOST_HELPERS};

use crate::ball::State;
use crate::shell::Shell;

/// For whom an agent waits, who needs a yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose<'a> {
    Yours,
    /// Somebody else's, whose name may not be known.
    Of(Option<&'a str>),
}

/// That it needs a yes, and whose.
pub(crate) fn needs_a_yes(whose: Whose<'_>) -> String {
    match whose {
        Whose::Yours => "Needs your yes".to_owned(),
        Whose::Of(Some(name)) => format!("Waits for {name}"),
        Whose::Of(None) => "Waits for its owner".to_owned(),
    }
}

pub(crate) fn word(doing: &AgentDoing, whose: Whose<'_>) -> String {
    let word = match doing.kind {
        AgentDoingKind::Reading => "Reading",
        AgentDoingKind::Editing => "Editing",
        AgentDoingKind::Running => "Running a command",
        AgentDoingKind::Searching => "Searching",
        AgentDoingKind::LookingUp => "Looking something up",
        AgentDoingKind::Thinking => "Thinking",
        AgentDoingKind::Compacting => "Making room in its memory",
        AgentDoingKind::Helpers => return helpers(doing.helpers),
        AgentDoingKind::WaitingForYes => return needs_a_yes(whose),
        AgentDoingKind::Working => "Working",
    };
    word.to_owned()
}

fn helpers(many: Option<u32>) -> String {
    match many {
        None => "Helpers at work".to_owned(),
        Some(1) => "1 helper at work".to_owned(),
        Some(most) if most >= MOST_HELPERS => format!("{MOST_HELPERS} or more helpers at work"),
        Some(many) => format!("{many} helpers at work"),
    }
}

/// What its ball does meanwhile.
pub(crate) fn state(doing: &AgentDoing, whose: Whose<'_>) -> State {
    match doing.kind {
        AgentDoingKind::Reading => State::Reading,
        AgentDoingKind::Editing => State::Editing,
        AgentDoingKind::Searching => State::Searching,
        AgentDoingKind::LookingUp => State::Lighthouse,
        AgentDoingKind::Thinking => State::Reasoning,
        AgentDoingKind::Compacting => State::Compacting,
        AgentDoingKind::Helpers => State::Helpers,
        AgentDoingKind::WaitingForYes if whose == Whose::Yours => State::YourYes,
        AgentDoingKind::WaitingForYes => State::Waiting,
        AgentDoingKind::Running => State::Using,
        AgentDoingKind::Working => State::Working,
    }
}

impl Shell {
    /// What `agent` does in `channel` for the job that the message `order` began.
    pub(crate) fn doing_for(
        &self,
        channel: ChannelId,
        agent: UserId,
        order: MessageId,
    ) -> Option<AgentDoing> {
        let doing = self.client.agent_doing(channel, agent);
        doing.into_iter().find(|doing| doing.order == order)
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;

    use super::*;

    fn doing(kind: AgentDoingKind, helpers: Option<u32>) -> AgentDoing {
        AgentDoing {
            order: MessageId::new(),
            kind,
            helpers,
            since: OffsetDateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn it_says_for_whom_it_waits() {
        let waits = doing(AgentDoingKind::WaitingForYes, None);
        assert_eq!(word(&waits, Whose::Yours), "Needs your yes");
        assert_eq!(state(&waits, Whose::Yours), State::YourYes);
        assert_eq!(word(&waits, Whose::Of(Some("Kim"))), "Waits for Kim");
        assert_eq!(word(&waits, Whose::Of(None)), "Waits for its owner");
        assert_eq!(state(&waits, Whose::Of(None)), State::Waiting);
    }

    #[test]
    fn helpers_are_counted_only_if_it_said_how_many() {
        let says = |many| word(&doing(AgentDoingKind::Helpers, many), Whose::Yours);
        assert_eq!(says(None), "Helpers at work");
        assert_eq!(says(Some(1)), "1 helper at work");
        assert_eq!(says(Some(3)), "3 helpers at work");
        assert_eq!(says(Some(MOST_HELPERS)), "9 or more helpers at work");
    }
}
