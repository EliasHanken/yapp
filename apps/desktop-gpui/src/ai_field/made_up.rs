//! Made-up agents of yours, for tests and for `drawing ai`.

use gpui::Context;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::agent_offer::{AgentEffortDto, AgentModelDto, AgentWay};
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

/// A model that thinks as hard as each of `efforts`, and as the first of them without a choice.
pub(crate) fn model(id: &str, name: &str, efforts: &[&str]) -> AgentModelDto {
    let effort = |id: &&str| {
        let mut name = id.to_string();
        name[..1].make_ascii_uppercase();
        AgentEffortDto {
            id: id.to_string(),
            name,
        }
    };
    AgentModelDto {
        id: id.into(),
        name: name.into(),
        usual_effort: efforts.first().map(|id| id.to_string()),
        efforts: efforts.iter().map(effort).collect(),
    }
}

/// `agent` takes orders in `channel`, and offers all there is to choose from.
pub(crate) fn offering(mut agent: AgentDto, channel: ChannelId) -> AgentDto {
    agent.channel = Some(channel);
    agent.ways = vec![AgentWay::Ask, AgentWay::Plan, AgentWay::Build];
    agent.models = vec![
        model("swift", "Swift", &["low", "medium"]),
        model("grand", "Grand", &["low", "medium", "high"]),
    ];
    agent.usual_model = Some("swift".into());
    agent.quick_model = Some("swift".into());
    agent.deep_model = Some("grand".into());
    agent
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
