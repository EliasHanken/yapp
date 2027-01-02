//! Agents from the client ([`yapp_protocol::agents`]): making one of your own, and saying which
//! pages it reads. `yapp-cli agent` uses these.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use yapp_domain::{AgentStopId, ChannelId, DocId, UserId, WorkspaceId};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agent_stops::{AgentsGoOnRequest, MyAgentDto, MyAgentsResponse};
use yapp_protocol::agents::{
    AgentDto, AgentMay, AgentsResponse, LetAgentInRequest, LinkAgentRequest, MadeAgentResponse,
    MakeAgentRequest,
};
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::making::LinkCodeDto;

use crate::client::{ClientHandle, Queued, SendOptions};
use crate::error::ClientError;
use crate::two_factor::{checked_code, password_error};

/// What you choose with an order to an agent of yours, of what it offers: [`AgentDto::ways`] and
/// [`AgentDto::models`]. What you leave out is as always.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<AgentWay>,
    /// The id of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The id of one of that model's efforts, or of the usual one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl AgentChoice {
    pub(crate) fn kept(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// One that can't be read is a way that no agent offers, so the order is refused: as an order
    /// without a choice it could do more than you chose.
    pub(crate) fn read(kept: &str) -> AgentChoice {
        serde_json::from_str(kept).unwrap_or(AgentChoice {
            way: Some(AgentWay::Unknown),
            model: None,
            effort: None,
        })
    }
}

impl ClientHandle {
    /// Whether the server has agents (`agents.v1`), as of the last connection; false until
    /// connected once.
    pub fn server_has_agents(&self) -> bool {
        self.shared.server_agents.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said so, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_agents(&self, has: bool) {
        self.shared.server_agents.store(has, Ordering::Relaxed);
    }

    /// Whether agents can be let in to write there (`agents.write.v1`), as [`Self::server_has_agents`].
    pub fn server_agents_write(&self) -> bool {
        self.shared.server_agents_write.load(Ordering::Relaxed)
    }

    /// Whether you can choose what an agent of yours does with an order (`agents.ways.v1`), as
    /// [`Self::server_has_agents`].
    pub fn server_agents_ways(&self) -> bool {
        self.shared.server_agents_ways.load(Ordering::Relaxed)
    }

    /// [`Self::send_with`] for an order to an agent of yours, with your `choice`. The server takes it
    /// only if that agent offers this in `channel`; if not, the message fails with the reason.
    /// Needs [`Self::server_agents_ways`].
    pub async fn send_order(
        &self,
        channel: ChannelId,
        text: &str,
        attachments: Vec<AttachmentDto>,
        options: SendOptions,
        choice: AgentChoice,
    ) -> Result<Queued, ClientError> {
        let chosen = Some(choice).filter(|choice| *choice != AgentChoice::default());
        if chosen.is_some() && !self.server_agents_ways() {
            return Err(ClientError::ServerOutdated);
        }
        self.queue(channel, text, attachments, options, chosen)
            .await
    }

    /// Make an agent of yours in `workspace`, with your password in `request`, and your two-step
    /// code if the account has that ([`ClientError::TwoFactorRequired`] without). The answer has
    /// the code that links its computer.
    pub async fn make_agent(
        &self,
        workspace: WorkspaceId,
        mut request: MakeAgentRequest,
    ) -> Result<MadeAgentResponse, ClientError> {
        request.code = request.code.as_deref().map(checked_code).transpose()?;
        let path = format!("/v1/workspaces/{workspace}/agents");
        let made = self.shared.api.ask_json(Method::POST, &path, &request);
        made.await.map_err(password_error)
    }

    /// A new code that links a computer to `agent`, which is yours: as [`Self::make_agent`].
    pub async fn new_agent_code(
        &self,
        agent: UserId,
        mut request: LinkAgentRequest,
    ) -> Result<LinkCodeDto, ClientError> {
        request.code = request.code.as_deref().map(checked_code).transpose()?;
        let path = format!("/v1/agents/{agent}/link");
        let code = self.shared.api.ask_json(Method::POST, &path, &request);
        code.await.map_err(password_error)
    }

    /// The agents in `workspace`, whoever's they are, oldest first.
    pub async fn agents(&self, workspace: WorkspaceId) -> Result<Vec<AgentDto>, ClientError> {
        Ok(self.agents_here(workspace).await?.agents)
    }

    /// [`Self::agents`], with whether they're all stopped there, since when and by whom. Nobody is told
    /// when a program answers a stop, so ask again while somebody looks.
    pub async fn agents_here(&self, workspace: WorkspaceId) -> Result<AgentsResponse, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/agents");
        let all: AgentsResponse = self.shared.api.get_json(&path).await?;
        self.know_agents(all.agents.iter().map(|agent| agent.bot.id));
        Ok(all)
    }

    /// Whether agents can be stopped all at once there (`agents.stop.v1`), as
    /// [`Self::server_has_agents`].
    pub fn server_agents_stop(&self) -> bool {
        self.shared.server_agents_stop.load(Ordering::Relaxed)
    }

    /// As [`Self::pretend_server_has_agents`].
    #[cfg(feature = "testing")]
    pub fn pretend_server_agents_stop(&self, has: bool) {
        self.shared.server_agents_stop.store(has, Ordering::Relaxed);
    }

    fn needs_agents_stop(&self) -> Result<(), ClientError> {
        match self.server_agents_stop() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Stop all your agents on this server, in every workspace. What they were on ends, what waits is
    /// dropped, and new orders are taken as always. The answer says of each only what's known: that it
    /// was asked to.
    pub async fn stop_my_agents(&self) -> Result<Vec<MyAgentDto>, ClientError> {
        self.needs_agents_stop()?;
        let path = "/v1/agents/stop";
        let all: MyAgentsResponse = self.shared.api.ask_json(Method::POST, path, &()).await?;
        Ok(all.agents)
    }

    /// Your agents on this server, and how each took the last [`Self::stop_my_agents`]. Ask again while
    /// somebody looks, as with [`Self::agents_here`].
    pub async fn my_agents(&self) -> Result<Vec<MyAgentDto>, ClientError> {
        self.needs_agents_stop()?;
        let all: MyAgentsResponse = self.shared.api.get_json("/v1/agents/stop").await?;
        Ok(all.agents)
    }

    /// Stop all agents in `workspace`, whoever's they are. None begins anything there until
    /// [`Self::agents_go_on`]. Both are for who may manage apps.
    pub async fn stop_agents_here(
        &self,
        workspace: WorkspaceId,
    ) -> Result<AgentsResponse, ClientError> {
        self.needs_agents_stop()?;
        let path = format!("/v1/workspaces/{workspace}/agents/stop");
        Ok(self.shared.api.ask_json(Method::POST, &path, &()).await?)
    }

    /// Turn the agents in `workspace` on again after `stop`, the one that somebody saw. If another came
    /// since, it's refused, and they stay stopped.
    pub async fn agents_go_on(
        &self,
        workspace: WorkspaceId,
        stop: AgentStopId,
    ) -> Result<AgentsResponse, ClientError> {
        self.needs_agents_stop()?;
        let path = format!("/v1/workspaces/{workspace}/agents/go-on");
        let request = AgentsGoOnRequest { stop };
        Ok(self
            .shared
            .api
            .ask_json(Method::POST, &path, &request)
            .await?)
    }

    /// Whether `user` is an agent, as far as the server told since this began.
    pub fn is_agent(&self, user: UserId) -> bool {
        let known = self.shared.agents.lock();
        known
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&user)
    }

    fn know_agents(&self, agents: impl Iterator<Item = UserId>) {
        let known = self.shared.agents.lock();
        known.unwrap_or_else(PoisonError::into_inner).extend(agents);
    }

    /// Pretend the server told of `agents`, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_agents(&self, agents: impl Iterator<Item = UserId>) {
        self.know_agents(agents);
    }

    /// Let `agent`, which is yours, read `doc` and what's in it, or change it too. It's as said last.
    /// To write needs [`Self::server_agents_write`].
    pub async fn let_agent_in(
        &self,
        agent: UserId,
        doc: DocId,
        may: AgentMay,
    ) -> Result<AgentDto, ClientError> {
        if may == AgentMay::Write && !self.server_agents_write() {
            return Err(ClientError::ServerOutdated);
        }
        let request = LetAgentInRequest { doc_id: doc, may };
        let path = format!("/v1/agents/{agent}/places");
        Ok((self.shared.api)
            .ask_json(Method::PUT, &path, &request)
            .await?)
    }

    /// Take `agent` out of `doc`: yours, or anyone's if you say who sees that page.
    pub async fn take_agent_out(&self, agent: UserId, doc: DocId) -> Result<AgentDto, ClientError> {
        let path = format!("/v1/agents/{agent}/places/docs/{doc}");
        let nothing = serde_json::json!({});
        Ok((self.shared.api)
            .ask_json(Method::DELETE, &path, &nothing)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_that_cant_be_read_is_none_that_an_agent_offers() {
        let ask = AgentChoice {
            way: Some(AgentWay::Ask),
            model: Some("haiku".into()),
            effort: Some("low".into()),
        };
        assert_eq!(AgentChoice::read(&ask.kept()), ask);
        for broken in ["", "{", "{\"way\":7}", "{\"way\":\"dream\"}"] {
            let read = AgentChoice::read(broken);
            assert_eq!(read.way, Some(AgentWay::Unknown), "{broken}");
        }
    }
}
