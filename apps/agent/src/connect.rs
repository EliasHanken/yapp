//! `yapp-agent connect HOST/CODE-FINGERPRINT`, run in a project's folder: the one line that joins
//! this computer to an agent made in YAPP. Everything that can be looked at without the server comes
//! first, since the code is good once. Then what it found, one "Go on?", and the agent's own folder.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use panel_helper::computer::Computer;
use panel_helper::{link, shown};
use yapp_bot::{BotToken, Client};
use yapp_domain::ChannelId;

use crate::allows;
use crate::bridge::{self, May, Node};
use crate::claude::Version;
use crate::config::{Ai, Before, Config, List};
use crate::empty::Empty;
use crate::folder::{self, Around};
use crate::job::shown::plainly;
use crate::keep::{Keep, Place};
use crate::key::{Fingerprint, KeyPair};
use crate::level::{self, Level};
use crate::line::Line;
use crate::own::Own;
use crate::setup::{self, Found, Talk};
use crate::tool::{self, Pays, Tool};
use crate::trust::Trust;
use crate::unused::Unused;
use crate::{at_home, config, own_git, start, yapp};

const USED_UP: &str = "The line is used up. Get a new one in YAPP";
/// The server ended its old token as it gave one for the line.
const WAS_HERE: &str = "The agent that was here has no token any more, since the line was used. It \
    needs a new line too.";

/// What was said on the command line.
#[derive(Debug, Clone)]
pub struct Said {
    pub line: Line,
    /// The folder it works in.
    pub folder: PathBuf,
    /// The channel's link, or its id. Asked for if it isn't there: the server doesn't say it yet.
    pub channel: Option<String>,
    pub secrets: Place,
}

/// Connect the agent of `said.line`, or say why not. Agents have their folders in `agents`.
pub async fn run(
    said: Said,
    agents: &Path,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    if cfg!(windows) {
        bail!(
            "An AI has no sandbox on Windows itself, so an agent isn't started there. Connect it \
             in WSL 2, with the project in WSL's own disk."
        );
    }
    let Said {
        line,
        folder,
        channel,
        secrets,
    } = said;
    setup::may_carry_a_secret(&line.server)?;
    // It's kept for the agent, so all that's looked at from here on goes by it.
    let settings = tool::settings_folder();
    let settings = settings.map(std::path::absolute).transpose()?;
    let around = Around::with(agents, settings.clone())?;
    let folder = folder::check(&folder, &around)?;
    let here = Here::look(&folder, agents, settings, talk).await?;
    let question = "Which channel shall it listen and speak in? Right-click it in YAPP, and paste \
        its link:";
    let channel = setup::channel_of(&talk.or_ask(channel, question)?)?;

    let traded = link::trade(&line.server, &line.code, &Computer::name_of_this()).await?;
    let token =
        BotToken::new(traded.token).context("The server gave a token that can't be used")?;
    let client = yapp::client(&line.server, token.clone())?;
    // The token works from here on, whatever comes of this.
    let unused = Unused::watch(client.clone(), &line.server, &token)?;
    let connected = async {
        let agent = Agent::look(&line, client, token, channel, folder, here, secrets).await;
        let agent = agent.context(USED_UP)?;
        set_up(agent, &line, agents, &around, &unused, talk).await
    };
    let (agent, own_key) = match connected.await {
        Ok(connected) => connected,
        Err(why) => {
            if let Some(word) = unused.give_up().await {
                talk.say(word)?;
            }
            return Err(why);
        }
    };
    if agent.config.ai.as_ref().map(Ai::level) == Some(Level::Builder)
        && let Some(word) = own_git::word()
    {
        talk.say(&word)?;
    }
    talk.say(&format!(
        "{} is connected.\nIts own key: {own_key}. YAPP doesn't show it yet.",
        agent.found.name
    ))?;
    let own = Own::named(agents, &agent.found.agent)?;
    allows::once_connected(&own, &agent.found.agent, talk)
}

/// Ask what's left to ask, and write all of it: the agent, and the fingerprint of its own key.
async fn set_up(
    agent: Agent,
    line: &Line,
    agents: &Path,
    around: &Around,
    unused: &Unused,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<(Agent, Fingerprint)> {
    let own = Own::named(agents, &agent.found.agent)?;
    let was_here = own.config().exists();
    let done = set_up_in(&own, agent, line, around, unused, talk).await;
    if done.is_err() && was_here {
        talk.say(WAS_HERE)?;
    }
    done
}

async fn set_up_in(
    own: &Own,
    mut agent: Agent,
    line: &Line,
    around: &Around,
    unused: &Unused,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<(Agent, Fingerprint)> {
    let agents = own.all();
    agent.config.tabs = Before::of(own).tabs;
    config::has_its_folder_alone(own, &agent.config.folder).context(USED_UP)?;
    let before = Trust::before(own)?;
    if let Some(ai) = &mut agent.config.ai
        && level::IS_HERE
    {
        let asked = level::ask(&agent.found.name, &agent.config.folder, talk);
        ai.level = Some(asked.context(USED_UP)?);
    }

    talk.say(&agent.told(own, around, line, before.as_ref()))?;
    setup::forget_what_was_typed();
    let mut answer = talk.ask("Go on? [y/N, m for more]")?.to_lowercase();
    if matches!(answer.as_str(), "m" | "more") {
        talk.say(&agent.more(own, line))?;
        answer = talk.ask("Go on? [y/N]")?.to_lowercase();
    }
    if !matches!(answer.as_str(), "y" | "yes") {
        bail!("Nothing was set up. {USED_UP} for another try.");
    }
    // Before anything of the agent is written: without it nothing works.
    if !bridge::is_here(agents) {
        talk.say("Fetching …")?;
        let fetched = bridge::fetch(agents, &agent.node).await;
        fetched.context(USED_UP)?;
    }
    let key = unused.is_used_by(|| agent.write(own, before, line.owner_key));
    let key =
        key.with_context(|| format!("The agent isn't set up, or not all of it. {USED_UP}"))?;
    Ok((agent, key))
}

/// What it does without asking, and what not. Commands that only look go by a list of Claude Code's.
pub const ASKS: &str = "It changes files there without asking you, and asks before most commands that \
    could change something. No internet.";
/// Said only where this wall was tried, and held.
pub const READS: &str = "It can't read your other files. It can read what every program here can, \
    such as what's in /tmp.";

/// The same of a Builder.
pub const BUILDS: &str = "It works in that folder without asking you, with the web and the usual \
    places for packages. It asks you here before it reaches a new site, and before each command \
    outside its sandbox. In there it can't read your other files, but what every program here can, \
    such as what's in /tmp, and the programs in your home folder.";

/// What it may do there today, for its person's yes, and what they have to know of it.
fn may((today, word): (May, Option<String>)) -> String {
    match (today, word) {
        (May::LookOnly, None) => format!(
            "For now it only reads, in that folder and in Docs. Once you tried its walls (yapp-agent \
             check --connected) it works in both. {ASKS}"
        ),
        (May::LookOnly, Some(why)) => {
            format!("For now it only reads, in that folder and in Docs: {why}")
        }
        (May::WorkInItsFolder, why) => {
            let why = why.map_or(String::new(), |why| format!("\n{why}"));
            format!("It works there and in Docs. {ASKS}\n{READS}{why}")
        }
        (May::Build, _) => format!("It's a Builder. {BUILDS}"),
    }
}

/// Of a careful one's commands, for those who want to know it all.
const LOOKS: &str = "Commands that only look can run without a question, inside the sandbox, and can \
    put what they found in a file in the folder, also in place of what's in it. It can't commit.";

/// The AI tool that this computer has, and how it's signed in.
struct Here {
    tool: &'static dyn Tool,
    program: PathBuf,
    version: Version,
    settings: Option<PathBuf>,
    pays: Pays,
    node: Node,
}

impl Here {
    /// The first that's here, if it may be started. Nothing starts before it's sure that no agent
    /// can change it.
    async fn look(
        folder: &Path,
        agents: &Path,
        settings: Option<PathBuf>,
        talk: &mut Talk<impl BufRead, impl Write>,
    ) -> Result<Here> {
        let path = std::env::var_os("PATH").context("This terminal has no PATH.")?;
        let Some((tool, program)) = tool::installed(&path).into_iter().next() else {
            let names = tool::ALL.map(Tool::name).join(" or ");
            bail!("No AI tool is installed here, or not on the PATH. It works with {names}.");
        };
        let ours = start::ours()?;
        let programs = start::Programs {
            ours: &ours,
            claude: &program,
            path: Some(&path),
        };
        programs.are_outside(folder)?;
        programs.are_outside_all(agents)?;
        let node = Node::find(&path)?;
        node.is_outside(folder, agents)?;
        let empty = Empty::new(agents)?;
        node.check(&empty).await?;
        let version = tool::version(tool, &program, &empty).await?;
        let pays = match tool::pays(tool, &program, settings.as_deref(), &empty).await? {
            Some(pays) => pays,
            None => ask_who_pays(tool, talk)?,
        };
        tool::may_start(tool, pays, tool::own_plan_is_on())?;
        Ok(Here {
            tool,
            program,
            version,
            settings,
            pays,
            node,
        })
    }
}

fn ask_who_pays(tool: &dyn Tool, talk: &mut Talk<impl BufRead, impl Write>) -> Result<Pays> {
    let question = format!(
        "{} doesn't say how it's signed in. With an API key, or with your own plan? [key/plan]",
        tool.name()
    );
    match talk.ask(&question)?.to_lowercase().as_str() {
        "key" => Ok(Pays::Key),
        "plan" => Ok(Pays::Plan),
        _ => bail!("That's neither of the two. Nothing was set up."),
    }
}

/// Everything that's shown before the yes, and written after it.
struct Agent {
    found: Found,
    token: BotToken,
    config: Config,
    tool: &'static dyn Tool,
    version: Version,
    secrets: Place,
    node: Node,
}

impl Agent {
    /// Who it is, by the server's word, and whether it hears `channel`.
    async fn look(
        line: &Line,
        client: Client,
        token: BotToken,
        channel: ChannelId,
        folder: PathBuf,
        here: Here,
        secrets: Place,
    ) -> Result<Agent> {
        let found = setup::look_up(&client).await?;
        let config = Config {
            server: line.server.clone(),
            owner: found.owner,
            channel,
            folder,
            list: List::default(),
            ai: Some(Ai {
                tool: here.tool.id().to_owned(),
                program: here.program,
                settings: here.settings,
                pays: here.pays,
                secrets,
                pause_without_server: config::pause_without_server(),
                level: Some(Level::Careful),
                computer: None,
                quick_model: None,
                deep_model: None,
                asked_for_picks: false,
                models: Vec::new(),
            }),
            pages_in: None,
            tabs: true,
            works_with: None,
        };
        setup::can_read(&client, &config).await?;
        Ok(Agent {
            found,
            token,
            config,
            tool: here.tool,
            version: here.version,
            secrets,
            node: here.node,
        })
    }

    /// What its person has to know before their yes. The rest is [`more`](Self::more).
    fn told(&self, own: &Own, around: &Around, line: &Line, before: Option<&Trust>) -> String {
        let Config {
            server,
            channel,
            folder,
            ..
        } = &self.config;
        let found = &self.found;
        let level = self.config.ai.as_ref().map(Ai::level);
        let today = May::today(level.unwrap_or_default(), around, self.version);
        let mut told = format!(
            "{} (@{}) for {} (@{}), on {}\n\
             Folder: {}, with {} {}\n\
             Channel: {channel}. Everybody there reads what it says.\n\
             {}",
            found.name,
            found.agent,
            found.owner_name,
            found.owner_username,
            shown(server),
            plainly(&folder.display().to_string()),
            self.tool.name(),
            self.version,
            may(today.clone()),
        );
        if !matches!(today, (May::LookOnly, Some(_))) {
            let path = std::env::var_os("PATH");
            let open = match today.0 {
                May::Build => at_home::folders(&around.home),
                May::LookOnly | May::WorkInItsFolder => Vec::new(),
            };
            let shut = at_home::told(path.as_deref(), &around.home, &open);
            told.extend(shut.map(|shut| format!("\n{shut}")));
        }
        told += &setup::proxy_with_a_sign_in(&start::maybe().collect::<Vec<_>>());
        if let Some(key) = line.owner_key {
            let was = before.and_then(|before| before.owner_key.as_deref());
            if was.is_some_and(|was| was != key.to_string()) {
                told += "\nCareful: the line has another key of yours than the last time. Go on only \
                         if you know why.";
            }
        }
        if !bridge::is_here(own.all()) {
            told += "\nFetches once: what lets YAPP speak to Claude Code, 22 MB.";
        }
        if own.config().exists() {
            told += &format!(
                "\nThis replaces what's in {}. What was there has no token any more, since the line \
                 was used: without a yes it needs a new line too.",
                own.path().display()
            );
        }
        told.extend(Before::of(own).word.map(|word| format!("\n{word}")));
        told
    }

    /// For those who want to know it all.
    fn more(&self, own: &Own, line: &Line) -> String {
        let mut more = format!(
            "{}{}\nIts token and key: {}",
            setup::hears(&self.found.agent),
            match self.config.ai.as_ref().map(Ai::level) {
                Some(Level::Builder) => level::WHAT_IT_COSTS,
                _ => LOOKS,
            },
            match self.secrets {
                Place::File => "in a file that only you can read",
                _ => "in the keychain",
            }
        );
        if let Some(key) = line.owner_key {
            more += &format!(
                "\nYour key, by the line: {key}. The server can't show it yet, so nothing was \
                 compared. It's kept for when it can."
            );
        }
        if !bridge::is_here(own.all()) {
            more += &format!("\nFetches once: {}", bridge::WHAT);
        }
        more
    }

    /// The fingerprint of the key that it made.
    fn write(
        &self,
        own: &Own,
        before: Option<Trust>,
        owner_key: Option<Fingerprint>,
    ) -> Result<Fingerprint> {
        own.make()?;
        // Not under one that's running.
        let _held = own.hold()?;
        let before = before.unwrap_or_default();
        // A line without a key takes none away, and no line makes an agent trust more.
        let trust = Trust {
            owner_key: owner_key.map(|key| key.to_string()).or(before.owner_key),
            ..before
        };
        // What an agent from `setup` had: it's started another way, and its token is no good now.
        for old in [own.start(), own.token()] {
            match std::fs::remove_file(&old) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("Can't take away {}", old.display()));
                }
                _ => {}
            }
        }
        let key = KeyPair::new()?;
        Keep::at(own, self.secrets)?.put(&self.token, &key)?;
        trust.keep(own)?;
        Before::kept_in(own, &self.config).keep(own)?;
        Ok(key.fingerprint())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its person says yes to this.
    #[test]
    fn what_it_may_do_is_said_as_it_is() {
        for today in [May::LookOnly, May::WorkInItsFolder] {
            let said = may((today, None));
            assert!(said.contains(ASKS), "{said}");
            let was_tried = today == May::WorkInItsFolder;
            assert_eq!(said.contains(READS), was_tried, "{said}");
            assert!(!said.contains("before each command"), "{said}");
        }
        assert!(may((May::LookOnly, None)).starts_with("For now it only reads"));
        let said = may((May::LookOnly, Some("the check couldn't try that.".into())));
        assert!(
            said.ends_with("in Docs: the check couldn't try that."),
            "{said}"
        );
    }
}
