//! `yapp-cli agent`: an agent of your own, a bot that your AI tool speaks through, and the pages it
//! reads (docs/plans/2026-12-29-agents-server.md).

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use panel_helper::computer::Computer;
use panel_helper::link::Folder;
use panel_helper::secrets;
use url::Url;
use yapp_client_core::ClientHandle;
use yapp_domain::{DocId, WorkspaceId};
use yapp_protocol::agents::{AgentDto, MakeAgentRequest};

#[derive(Subcommand)]
pub enum AgentCmd {
    /// Make an agent of yours in <workspace>, and keep its token in this folder, in
    /// .yapp/bot-token. It sees no page until you let it in; in channels it's like any other
    /// bot.
    New {
        name: String,
        workspace: String,
        /// What you call the computer it's on; only you see it.
        #[arg(long)]
        label: Option<String>,
        /// The agent's folder, one for each (default: this one). Not the project it works on.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Let your agent read the page called <page>, and what's in it.
    LetIn {
        agent: String,
        page: String,
        /// Where they are, if you're in more than one with such an agent.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Take an agent out of the page called <page> again.
    TakeOut {
        agent: String,
        page: String,
        /// Where they are, if you're in more than one with such an agent.
        #[arg(long)]
        workspace: Option<String>,
    },
}

/// What it may do. Where, its owner says.
const SCOPES: [&str; 3] = ["docs:read", "messages:read", "messages:write"];

/// Do `cmd` as `c`, signed in to `server`. What was done, to print; never a token or a code.
pub async fn run(c: &ClientHandle, server: &Url, cmd: &AgentCmd) -> Result<String> {
    if !c.server_has_agents() {
        bail!("this server has no agents: whoever runs it starts it with --docs and --mcp");
    }
    match cmd {
        AgentCmd::New {
            name,
            workspace,
            label,
            dir,
        } => new(c, server, (name, workspace, label.as_deref()), dir).await,
        AgentCmd::LetIn {
            agent,
            page,
            workspace,
        } => {
            let (agent, title, doc) = both(c, agent, page, workspace.as_deref()).await?;
            c.let_agent_in(agent.bot.id, doc).await?;
            Ok(format!(
                "{} reads \"{title}\" now, and what's in it",
                agent.bot.display_name
            ))
        }
        AgentCmd::TakeOut {
            agent,
            page,
            workspace,
        } => {
            let (agent, title, doc) = both(c, agent, page, workspace.as_deref()).await?;
            c.take_agent_out(agent.bot.id, doc).await?;
            Ok(format!("{} is out of \"{title}\"", agent.bot.display_name))
        }
    }
}

async fn new(
    c: &ClientHandle,
    server: &Url,
    (name, workspace, label): (&str, &str, Option<&str>),
    dir: &Path,
) -> Result<String> {
    let place = workspace_named(c, workspace)?;
    let token = secrets::token_file(dir);
    // Before anything is made: a bot's token that's here would be lost.
    if token.exists() {
        bail!(
            "{} is another bot's: make this agent in a folder of its own (--dir)",
            token.display()
        );
    }
    std::fs::create_dir_all(dir)?;
    let folder = Folder::hold(dir, Computer::this())?;
    let request = MakeAgentRequest {
        name: name.to_owned(),
        computer_label: label.map(str::to_owned),
        scopes: SCOPES.map(str::to_owned).to_vec(),
    };
    let made = c.make_agent(place, &request).await?;
    folder.link_to(server, &made.link.code).await.map_err(|e| {
        e.context(format!(
            "{name} is made, but this folder doesn't have its token: remove it in YAPP under \
             the workspace's apps, and try again"
        ))
    })?;
    Ok(format!(
        "made {} (@{}) in {workspace}; its token is in {} (only you can read it)",
        made.agent.bot.display_name,
        made.agent.bot.username,
        token.display()
    ))
}

/// The workspace named `name` (any case) among yours.
fn workspace_named(c: &ClientHandle, name: &str) -> Result<WorkspaceId> {
    let all = c.workspaces()?;
    let found = all.iter().find(|w| w.name.eq_ignore_ascii_case(name));
    found.map(|w| w.id).ok_or_else(|| {
        let known: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
        anyhow!("no workspace {name:?}; yours: {}", known.join(", "))
    })
}

/// The one agent called `agent`, and the one page called `page` where that is.
async fn both(
    c: &ClientHandle,
    agent: &str,
    page: &str,
    workspace: Option<&str>,
) -> Result<(AgentDto, String, DocId)> {
    let places = match workspace {
        Some(name) => vec![workspace_named(c, name)?],
        None => c.workspaces()?.iter().map(|w| w.id).collect(),
    };
    let mut found = Vec::new();
    for place in places {
        for one in c.agents(place).await? {
            if is_called(&one, agent) {
                found.push((place, one));
            }
        }
    }
    // Your own before somebody else's of the same name.
    let me = c.user().id;
    if found.iter().any(|(_, one)| one.owner.id == me) {
        found.retain(|(_, one)| one.owner.id == me);
    }
    let (place, one) = only(found, &format!("agent called {agent:?}"))?;
    let docs = c.docs(place).await?.docs.into_iter();
    let pages = docs.filter(|d| d.kind.is_page() && same(&d.title, page));
    let doc = only(pages.collect(), &format!("page called {page:?}"))?;
    Ok((one, doc.title, doc.id))
}

/// By its username, with or without an `@`, or its name.
fn is_called(agent: &AgentDto, name: &str) -> bool {
    same(&agent.bot.display_name, name)
        || same(&agent.bot.username, name.strip_prefix('@').unwrap_or(name))
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.trim().to_lowercase()
}

/// The one there is. With two, one of them might be the wrong one.
fn only<T>(mut found: Vec<T>, what: &str) -> Result<T> {
    match (found.pop(), found.is_empty()) {
        (Some(one), true) => Ok(one),
        (Some(_), false) => bail!("there's more than one {what}: say which with another name"),
        (None, _) => bail!("there's no {what}, or you can't see it"),
    }
}
