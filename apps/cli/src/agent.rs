//! `yapp-cli agent`: an agent of your own, a bot that your AI tool speaks through, and the pages it
//! reads (docs/plans/2026-12-29-agents-server.md).

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use panel_helper::computer::Computer;
use panel_helper::link::{self, Folder};
use panel_helper::secrets;
use url::Url;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{DocId, InstallationId, WorkspaceId};
use yapp_protocol::agents::{AgentDto, AgentMay, LinkAgentRequest, MakeAgentRequest};

#[derive(Subcommand)]
pub enum AgentCmd {
    /// Make an agent of yours in <workspace>, and keep its token in this folder, in
    /// .yapp/bot-token. It sees no page until you let it in; in channels it's like any other
    /// bot. It asks for your password (or takes YAPP_PASSWORD), and for your two-step code (or
    /// YAPP_CODE) if you have that.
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
    /// Give your agent's folder a new token: on another computer, or after you changed your
    /// password, which takes the one it had. It asks for your password, as `new` does.
    Link {
        agent: String,
        /// Where it is, if you're in more than one with such an agent.
        #[arg(long)]
        workspace: Option<String>,
        /// The agent's folder (default: this one).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Let your agent read a page, and what's in it. Say it again with or without --write to
    /// change that.
    LetIn {
        agent: String,
        /// Its title, its id, or a link that ends in its id.
        page: String,
        /// Let it change what the page says too, as far as you may.
        #[arg(long)]
        write: bool,
        /// Where they are, if you're in more than one with such an agent.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Take an agent out of a page again. If you don't see the page any more, say its id.
    TakeOut {
        agent: String,
        /// Its title, its id, or a link that ends in its id.
        page: String,
        /// Where they are, if you're in more than one with such an agent.
        #[arg(long)]
        workspace: Option<String>,
    },
}

/// What it may do. Where, its owner says.
const SCOPES: [&str; 3] = ["docs:read", "messages:read", "messages:write"];
/// And on a server that knows of it.
const WRITES: &str = "docs:write";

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
        AgentCmd::Link {
            agent,
            workspace,
            dir,
        } => {
            let (_, agent) = agent_named(c, agent, workspace.as_deref()).await?;
            link_anew(c, server, &agent, dir).await
        }
        AgentCmd::LetIn {
            agent,
            page,
            write,
            workspace,
        } => {
            if *write {
                server_knows_writing(c.server_agents_write())?;
            }
            let (agent, page) = both(c, agent, page, workspace.as_deref()).await?;
            let name = &agent.bot.display_name;
            if *write {
                made_to_write(name, &agent.scopes)?;
            }
            let (may, does) = match write {
                true => (AgentMay::Write, "reads and changes"),
                false => (AgentMay::Read, "reads"),
            };
            c.let_agent_in(agent.bot.id, page.id, may).await?;
            Ok(format!("{name} {does} {page} now, and what's in it"))
        }
        AgentCmd::TakeOut {
            agent,
            page,
            workspace,
        } => {
            let (agent, page) = both(c, agent, page, workspace.as_deref()).await?;
            c.take_agent_out(agent.bot.id, page.id).await?;
            Ok(format!("{} is out of {page}", agent.bot.display_name))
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
    // Before anything is made: a bot's token that's here would be lost.
    let folder = folder_for(dir, None)?;
    let writes = c.server_agents_write().then_some(WRITES);
    let scopes: Vec<&str> = SCOPES.into_iter().chain(writes).collect();
    let made = with_password(async |password, code| {
        let request = MakeAgentRequest {
            name: name.to_owned(),
            computer_label: label.map(str::to_owned),
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
            password,
            code,
        };
        c.make_agent(place, request).await
    })
    .await?;
    let (name, username) = (&made.agent.bot.display_name, &made.agent.bot.username);
    folder.link_to(server, &made.link.code).await.map_err(|e| {
        e.context(format!(
            "{name} is made, but this folder doesn't have its token: try \
             `yapp-cli agent link {username}`"
        ))
    })?;
    Ok(format!(
        "made {name} (@{username}) in {workspace}; its token is in {} (only you can read it)",
        secrets::token_file(dir).display()
    ))
}

async fn link_anew(c: &ClientHandle, server: &Url, agent: &AgentDto, dir: &Path) -> Result<String> {
    let folder = folder_for(dir, Some(agent.installation_id))?;
    let code = with_password(async |password, code| {
        let request = LinkAgentRequest { password, code };
        c.new_agent_code(agent.bot.id, request).await
    })
    .await?;
    folder.link_to(server, &code.code).await?;
    Ok(format!(
        "{} is linked; its new token is in {}",
        agent.bot.display_name,
        secrets::token_file(dir).display()
    ))
}

/// `dir`, made if it isn't there, if it has no bot's token yet but `agent`'s own.
fn folder_for(dir: &Path, agent: Option<InstallationId>) -> Result<Folder> {
    let token = secrets::token_file(dir);
    let its_own = || Ok::<_, anyhow::Error>(link::of(dir)?.map(|l| l.installation_id) == agent);
    if token.exists() && (agent.is_none() || !its_own()?) {
        bail!(
            "{} is another bot's: give this agent a folder of its own (--dir)",
            token.display()
        );
    }
    std::fs::create_dir_all(dir)?;
    Folder::hold(dir, Computer::this())
}

/// Do `ask` with your password, and with your two-step code too if the account asks for it.
async fn with_password<T>(
    ask: impl AsyncFn(String, Option<String>) -> Result<T, ClientError>,
) -> Result<T> {
    let (password, code) = (crate::password()?, std::env::var("YAPP_CODE").ok());
    match ask(password.clone(), code.clone()).await {
        Err(ClientError::TwoFactorRequired) if code.is_none() => {
            Ok(ask(password, Some(crate::ask_code()?)).await?)
        }
        other => Ok(other?),
    }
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

/// The one agent called `agent`, and where it is.
async fn agent_named(
    c: &ClientHandle,
    agent: &str,
    workspace: Option<&str>,
) -> Result<(WorkspaceId, AgentDto)> {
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
    match (found.pop(), found.is_empty()) {
        (Some(one), true) => Ok(one),
        (Some(_), false) => bail!(
            "there's more than one agent called {agent:?}: say its @username, or its --workspace"
        ),
        (None, _) => bail!("there's no agent called {agent:?}"),
    }
}

/// A page, and its title if you see it.
struct Page {
    id: DocId,
    title: Option<String>,
}

impl std::fmt::Display for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.title {
            Some(title) => write!(f, "\"{title}\" ({})", self.id),
            None => write!(f, "{}", self.id),
        }
    }
}

/// The one agent called `agent`, and the one page that `page` says where that is.
async fn both(
    c: &ClientHandle,
    agent: &str,
    page: &str,
    workspace: Option<&str>,
) -> Result<(AgentDto, Page)> {
    let (place, agent) = agent_named(c, agent, workspace).await?;
    let docs = c.docs(place).await?.docs.into_iter();
    let mut pages: Vec<_> = docs.filter(|d| d.kind.is_page()).collect();
    if let Some(id) = id_in(page) {
        let seen = pages.into_iter().find(|d| d.id == id);
        let title = seen.map(|d| d.title);
        return Ok((agent, Page { id, title }));
    }
    pages.retain(|d| same(&d.title, page));
    match &pages[..] {
        [one] => {
            let title = Some(one.title.clone());
            Ok((agent, Page { id: one.id, title }))
        }
        [] => bail!("there's no page called {page:?}, or you can't see it"),
        several => {
            let ids: Vec<String> = several.iter().map(|d| d.id.to_string()).collect();
            bail!(
                "there's more than one page called {page:?}: say which by its id, {}",
                ids.join(" or ")
            )
        }
    }
}

/// The id that `page` is, or that a link ends in.
fn id_in(page: &str) -> Option<DocId> {
    let page = page.trim().trim_end_matches('/');
    page.rsplit('/').next()?.parse().ok()
}

/// By its username or its name, with or without an `@`.
fn is_called(agent: &AgentDto, name: &str) -> bool {
    let name = name.strip_prefix('@').unwrap_or(name);
    same(&agent.bot.display_name, name) || same(&agent.bot.username, name)
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.trim().to_lowercase()
}

fn server_knows_writing(writes: bool) -> Result<()> {
    if !writes {
        bail!(
            "this server is too old for agents that write: whoever runs it has to update it. \
             Nothing was changed. Without --write your agent can read the page"
        );
    }
    Ok(())
}

/// What an agent may do at all is said when it's made.
fn made_to_write(name: &str, scopes: &[String]) -> Result<()> {
    if !scopes.iter().any(|s| s == WRITES) {
        bail!(
            "{name} was made without the right to write, and can't get it later. Nothing was \
             changed. Make a new one in a folder of its own, and let that in: \
             yapp-cli agent new \"{name} 2\" \"<workspace>\" --dir <folder>"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_said_by_its_id_or_a_link_that_ends_in_it() {
        let id = DocId::new();
        for said in [
            format!("{id}"),
            format!(" {id} "),
            format!("https://chat.example.org/docs/{id}"),
            format!("yapp://doc/chat.example.org/{id}/"),
        ] {
            assert_eq!(id_in(&said), Some(id), "{said}");
        }
        for title in ["Checkout", "Plan/B", "", "/"] {
            assert_eq!(id_in(title), None, "{title}");
        }
    }

    #[test]
    fn letting_in_to_write_says_what_stands_in_its_way() {
        assert!(server_knows_writing(true).is_ok());
        let old = server_knows_writing(false).unwrap_err().to_string();
        assert!(old.contains("server is too old"), "{old}");
        let made = made_to_write("Atlas", &SCOPES.map(str::to_owned));
        let made = made.unwrap_err().to_string();
        assert!(made.contains("yapp-cli agent new \"Atlas 2\""), "{made}");
        assert!(made_to_write("Atlas", &[WRITES.to_owned()]).is_ok());
    }
}
