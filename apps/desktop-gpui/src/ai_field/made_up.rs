//! Made-up agents of yours, for tests and for `drawing ai`.

use gpui::Context;
use yapp_domain::{InstallationId, UserId};
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use crate::shell::Shell;

fn user(id: UserId, name: &str, bot: bool) -> UserDto {
    UserDto {
        id,
        username: match bot {
            true => format!("{}-bot", name.to_lowercase()),
            false => name.to_lowercase(),
        },
        display_name: name.into(),
        avatar: None,
        bot,
    }
}

/// An agent called `name` that belongs to `owner`.
pub(crate) fn agent(name: &str, owner: UserId, connected: bool) -> AgentDto {
    AgentDto {
        bot: user(UserId::new(), name, true),
        installation_id: InstallationId::new(),
        owner: user(owner, "Ida", false),
        connected,
        heard_at: None,
        off: false,
        stop: None,
        computer_label: None,
        places: Vec::new(),
        scopes: Vec::new(),
        channel: None,
        ways: Vec::new(),
        models: Vec::new(),
        usual_model: None,
        quick_model: None,
        deep_model: None,
        computer: None,
    }
}

impl Shell {
    /// `agents` are those of the workspace, and all of them read the open channel.
    pub(crate) fn pretend_agents(&mut self, agents: Vec<AgentDto>, cx: &mut Context<Self>) {
        let channel = self.channel.expect("an open channel");
        let workspace = self.workspace_of(channel).expect("its workspace");
        let bots = agents.iter().map(|agent| agent.bot.clone()).collect();
        self.channel_people.insert(channel, bots);
        (self.client).pretend_agents(agents.iter().map(|agent| agent.bot.id));
        self.agents_are(workspace, Ok(agents), cx);
        cx.notify();
    }
}
