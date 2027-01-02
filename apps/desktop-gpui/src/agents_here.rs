//! The agents of each workspace, as the server told last: which bots are agents, whose each is, and
//! whether it's connected. Kept once, for the message field ([`crate::ai_field`]) and for the panel
//! beside the chat (`details/agents.rs`).
//!
//! Asked as something happens that may change them. The server tells nobody that an agent's computer
//! came or went, so it's asked again each minute too, but **only while the panel is drawn**: the
//! drawing itself asks. With the panel closed, a thread or a page in its place, or the window out of
//! sight, nothing draws it, and nobody asks.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{Context, Task};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::agents::AgentDto;

use crate::shell::Shell;

/// So often it's asked again whether they're connected. The server takes two minutes to tell.
pub(crate) const ASKED_AGAIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct AgentsHere {
    known: HashMap<WorkspaceId, Vec<AgentDto>>,
    /// The workspace they were asked for last, unless they may have changed since.
    asked: Option<WorkspaceId>,
    /// The answer isn't here yet.
    waits: bool,
    /// Waits for the answer, and then for a minute. A new ask stops it.
    asking: Option<Task<()>>,
    /// How often they were asked for, for tests.
    #[cfg(test)]
    pub(crate) asks: usize,
}

impl AgentsHere {
    /// They, or whether they're connected, may have changed.
    pub(crate) fn may_be_old(&mut self) {
        self.asked = None;
    }

    /// Those of `workspace`, if anything is known of them.
    pub(crate) fn of(&self, workspace: WorkspaceId) -> Option<&[AgentDto]> {
        self.known.get(&workspace).map(Vec::as_slice)
    }

    pub(crate) fn one(&self, workspace: WorkspaceId, bot: UserId) -> Option<&AgentDto> {
        (self.of(workspace)?.iter()).find(|agent| agent.bot.id == bot)
    }

    /// Whether `owner` has an agent in a workspace that was opened here.
    pub(crate) fn has_one_of(&self, owner: UserId) -> bool {
        let mut all = self.known.values().flatten();
        all.any(|agent| agent.owner.id == owner)
    }

    /// The first answer is on its way.
    pub(crate) fn waits(&self) -> bool {
        self.waits
    }
}

impl Shell {
    /// Ask the server now for the agents where you are.
    pub(crate) fn look_at_agents(&mut self, cx: &mut Context<Self>) {
        let workspace = self.channel.and_then(|channel| self.workspace_of(channel));
        if let Some(workspace) = workspace.filter(|_| self.client.server_has_agents()) {
            self.ask_for_agents(workspace, cx);
        }
    }

    /// Those of `workspace` are being drawn with how they are now: ask for them unless that was just
    /// done.
    pub(crate) fn agents_are_drawn(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let here = &self.agents_here;
        let online = self.connection == ConnectionState::Online;
        let new = here.asked != Some(workspace) && (online || here.of(workspace).is_none());
        if new && self.client.server_has_agents() {
            self.ask_for_agents(workspace, cx);
        }
    }

    fn ask_for_agents(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.agents(workspace).await });
        let here = &mut self.agents_here;
        (here.asked, here.waits) = (Some(workspace), true);
        #[cfg(test)]
        {
            here.asks += 1;
        }
        here.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| this.agents_are(workspace, answer, cx));
            cx.background_executor().timer(ASKED_AGAIN).await;
            let _ = this.update(cx, |this, cx| {
                this.agents_here.may_be_old();
                // Whoever draws them asks.
                cx.notify();
            });
        }));
    }

    /// Draws only what changed: an answer that's the same as before is most of them.
    pub(crate) fn agents_are(
        &mut self,
        workspace: WorkspaceId,
        answer: Result<Vec<AgentDto>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let here = &mut self.agents_here;
        let waited = std::mem::take(&mut here.waits);
        match answer {
            Ok(mut agents) => {
                // That's new each time, and not shown.
                agents.iter_mut().for_each(|agent| agent.heard_at = None);
                if here.known.get(&workspace) != Some(&agents) {
                    here.known.insert(workspace, agents);
                    cx.notify();
                }
            }
            Err(e) => {
                log::info!("looking for the agents here: {e}");
                // Without any answer the bots are listed as they were before there were agents.
                if waited && here.of(workspace).is_none() {
                    cx.notify();
                }
            }
        }
    }
}
