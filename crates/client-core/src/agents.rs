//! Agents from the client ([`yapp_protocol::agents`]): making one of your own, and saying which
//! pages it reads. `yapp-cli agent` uses these.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{DocId, UserId, WorkspaceId};
use yapp_protocol::agents::{
    AgentDto, AgentMay, AgentsResponse, LetAgentInRequest, MadeAgentResponse, MakeAgentRequest,
};

use crate::client::ClientHandle;
use crate::error::ClientError;

impl ClientHandle {
    /// Whether the server has agents (`agents.v1`), as of the last connection; false until
    /// connected once.
    pub fn server_has_agents(&self) -> bool {
        self.shared.server_agents.load(Ordering::Relaxed)
    }

    /// Make an agent of yours in `workspace`. The answer has the code that links its computer.
    pub async fn make_agent(
        &self,
        workspace: WorkspaceId,
        request: &MakeAgentRequest,
    ) -> Result<MadeAgentResponse, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/agents");
        Ok((self.shared.api)
            .ask_json(Method::POST, &path, request)
            .await?)
    }

    /// The agents in `workspace`, whoever's they are, oldest first.
    pub async fn agents(&self, workspace: WorkspaceId) -> Result<Vec<AgentDto>, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/agents");
        let all: AgentsResponse = self.shared.api.get_json(&path).await?;
        Ok(all.agents)
    }

    /// Let `agent`, which is yours, read `doc` and what's in it.
    pub async fn let_agent_in(&self, agent: UserId, doc: DocId) -> Result<AgentDto, ClientError> {
        let request = LetAgentInRequest {
            doc_id: doc,
            may: AgentMay::Read,
        };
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
