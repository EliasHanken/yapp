//! Agents from the client ([`yapp_protocol::agents`]): making one of your own, and saying which
//! pages it reads. `yapp-cli agent` uses these.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{DocId, UserId, WorkspaceId};
use yapp_protocol::agents::{
    AgentDto, AgentMay, AgentsResponse, LetAgentInRequest, LinkAgentRequest, MadeAgentResponse,
    MakeAgentRequest,
};
use yapp_protocol::making::LinkCodeDto;

use crate::client::ClientHandle;
use crate::error::ClientError;
use crate::two_factor::{checked_code, password_error};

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
        let path = format!("/v1/workspaces/{workspace}/agents");
        let all: AgentsResponse = self.shared.api.get_json(&path).await?;
        self.know_agents(all.agents.iter().map(|agent| agent.bot.id));
        Ok(all.agents)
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
