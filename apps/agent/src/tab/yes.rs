//! The two that have to say yes to the tabs of an agent's jobs. **Whoever manages the channel** says it
//! in the app, once for each agent, and that may be somebody else than the agent's owner. So **its
//! owner** hears of it at their own computer before anything is on a tab, and can say no there:
//! `yapp-agent tabs atlas --off`. Then no name leaves this computer, whatever the channel says.

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use panel_helper::terminal_safe;
use tokio::time::sleep;
use yapp_bot::types::{AGENTS_TAB, AGENTS_TAB_2, JobHow};
use yapp_bot::{Client, Error};
use yapp_domain::{ChannelId, MessageId};

use crate::config::Config;
use crate::own::Own;

/// How often it's asked whether somebody allowed it meanwhile. Each job asks for itself, too.
const EVERY: Duration = Duration::from_mins(1);

/// What the server takes of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Takes {
    /// An older one.
    Page,
    /// Also what came of it, who does a step and which one didn't work.
    More,
}

#[derive(Clone)]
pub struct Yes {
    client: Client,
    pub(super) channel: ChannelId,
    /// What the agent is called at this computer.
    agent: String,
    owners: bool,
    /// Its owner heard of the yes that holds now.
    was_told: Arc<AtomicBool>,
}

impl Yes {
    pub fn new(client: Client, own: &Own, config: &Config) -> Yes {
        let agent = own.path().file_name().unwrap_or_default();
        Yes {
            client,
            channel: config.channel,
            agent: agent.to_string_lossy().into_owned(),
            owners: config.tabs,
            was_told: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn made_up(client: Client) -> Yes {
        Yes {
            client,
            channel: ChannelId::new(),
            agent: "forge-bot".to_owned(),
            owners: true,
            was_told: Arc::default(),
        }
    }

    pub(super) fn is_its_owners(&self) -> bool {
        self.owners
    }

    /// For whoever starts the agent, if they said no. Else they hear of it once somebody allows it.
    pub fn word_at_the_start(&self) -> Option<String> {
        if self.owners {
            tokio::spawn(self.clone().keeps_asking());
            return None;
        }
        Some(format!(
            "Its jobs have no tabs in the channel: you turned them off here. To turn them on again, \
             end this one and type: yapp-agent tabs {} --on",
            self.agent
        ))
    }

    async fn keeps_asking(self) {
        loop {
            // If there's no answer now, there's one later.
            let _ = self.is_there().await;
            sleep(EVERY).await;
        }
    }

    /// What the server takes of its jobs, if whoever manages the channel allows its tabs there now. If so,
    /// its owner knows once this is back.
    pub(super) async fn is_there(&self) -> Result<Option<Takes>, Error> {
        let me = self.client.me().await?;
        let knows = |feature: &str| me.features.iter().any(|f| f == feature);
        let is_there = knows(AGENTS_TAB) && self.is_allowed().await?;
        let was_told = self.was_told.swap(is_there, Ordering::SeqCst);
        if is_there && !was_told {
            let _ = writeln!(std::io::stderr(), "{}", terminal_safe(&self.told()));
        }
        let takes = match knows(AGENTS_TAB_2) {
            true => Takes::More,
            false => Takes::Page,
        };
        Ok(is_there.then_some(takes))
    }

    /// The server says so of every tab, before it looks for it: one that nobody ever made is forbidden
    /// without a yes, and isn't found with one.
    async fn is_allowed(&self) -> Result<bool, Error> {
        let nobodys = MessageId::new();
        let ended = self.client.end_tab(self.channel, nobodys, JobHow::CutOff);
        match ended.await {
            Ok(()) | Err(Error::Api { status: 404, .. }) => Ok(true),
            Err(Error::Api { status: 403, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn told(&self) -> String {
        format!(
            "Its jobs have tabs in the channel it works in, {}: everybody there can read the plan, \
             the names of the files that change, and in the agent's words why, and that pages \
             came of it. If you don't want that, end this one and type: yapp-agent tabs {} --off",
            self.channel, self.agent
        )
    }
}

/// Whether the jobs of the agent called `name` may have tabs, by its owner. What's said then.
pub fn may(agents: &Path, name: &str, tabs: bool) -> Result<&'static str> {
    let own = Own::find(agents, name)?;
    // One that runs goes by what was there at its start.
    let _held = own.hold()?;
    let config = Config::read(&own)?;
    Config { tabs, ..config }.keep(&own)?;
    Ok(match tabs {
        true => {
            "Done. Its jobs have tabs where whoever manages the channel allows them. The agent says \
             so when it runs."
        }
        false => {
            "Done. Its jobs have no tabs, whatever the channel allows. Those that are there stay \
             until they go by themselves, or until you take them out in YAPP."
        }
    })
}
