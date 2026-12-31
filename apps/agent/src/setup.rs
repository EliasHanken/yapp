//! `yapp-agent setup`: asks what it needs, shows what it found, wants a typed yes, and writes
//! the agent's own folder.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use panel_helper::{shown, terminal_safe};
use url::Url;
use yapp_bot::types::ErrorCode::NotFound;
use yapp_bot::{BotToken, Client};
use yapp_domain::{ChannelId, UserId};

use crate::claude::{self, Version};
use crate::config::{Before, Config, List};
use crate::folder::{self, Around};
use crate::own::{Kind, Own};
use crate::{list, start, yapp};

/// What was said on the command line. The rest is asked.
#[derive(Debug, Clone, Default)]
pub struct Said {
    pub folder: Option<PathBuf>,
    pub server: Option<String>,
    pub token_file: Option<PathBuf>,
    /// The channel's link, or its id.
    pub channel: Option<String>,
    pub runs: Vec<String>,
}

/// Where the questions go, and the answers come from.
pub struct Talk<I, O> {
    pub input: I,
    pub out: O,
}

impl<I: BufRead, O: Write> Talk<I, O> {
    pub(crate) fn say(&mut self, text: &str) -> Result<()> {
        // Names in it are a server's words.
        writeln!(self.out, "{}", terminal_safe(text))?;
        Ok(())
    }

    pub(crate) fn ask(&mut self, question: &str) -> Result<String> {
        write!(self.out, "{question} ")?;
        self.out.flush()?;
        let mut line = String::new();
        if self.input.read_line(&mut line)? == 0 {
            bail!("Nobody answered. Nothing was set up.");
        }
        Ok(line.trim().to_owned())
    }

    pub(crate) fn or_ask(&mut self, said: Option<String>, question: &str) -> Result<String> {
        let answer = match said {
            Some(said) => said,
            None => self.ask(question)?,
        };
        if answer.is_empty() {
            bail!("That's needed. Nothing was set up.");
        }
        Ok(answer)
    }

    fn list(&mut self) -> Result<Vec<String>> {
        self.say(
            "Which commands may it run without asking you? One on each line, such as\n\
             cargo test *\nand an empty line at the end. Claude Code itself runs those that only look, such as\n\
             ls, grep, uname or git log, without asking. Everything else asks you.",
        )?;
        let mut runs = Vec::new();
        loop {
            match self.ask(">")? {
                line if line.is_empty() => return Ok(runs),
                line => match list::check(&line) {
                    Ok(()) => runs.push(line),
                    Err(why) => self.say(&why.to_string())?,
                },
            }
        }
    }
}

/// What was typed or pasted before a question is no answer to it.
pub(crate) fn forget_what_was_typed() {
    #[cfg(unix)]
    {
        use nix::sys::termios::{FlushArg, tcflush};
        // It fails where nobody types.
        let _ = tcflush(std::io::stdin(), FlushArg::TCIFLUSH);
    }
}

/// Set an agent up with this computer's `claude`, or say why not. Agents have their folders in
/// `agents`.
pub async fn run(
    said: Said,
    agents: &Path,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    if cfg!(windows) {
        bail!(
            "Claude Code has no sandbox on Windows itself, so an agent isn't started there. Set \
             it up in WSL 2, with the project in WSL's own disk."
        );
    }
    let around = Around::here(agents)?;
    let path = std::env::var_os("PATH").context("This terminal has no PATH.")?;
    let claude = claude::find(&path)?;

    let folder = said.folder.map(|folder| folder.display().to_string());
    let folder = talk.or_ask(folder, "Which folder shall it work in?")?;
    let folder = folder::check(Path::new(&folder), &around)?;
    let ours = start::ours()?;
    let programs = start::Programs {
        ours: &ours,
        claude: &claude,
        path: Some(&path),
    };
    programs.are_outside(&folder)?;
    programs.are_outside_all(agents)?;
    let version = claude::version(&claude, agents).await?;
    version.check()?;

    let server = talk.or_ask(said.server, "Which YAPP server?")?;
    let server = yapp_server_address::read_with_path(&server)?;
    may_carry_a_secret(&server)?;
    let file = said.token_file.map(|file| file.display().to_string());
    let file = PathBuf::from(talk.or_ask(file, "Which file has the bot's token?")?);
    folder::is_outside(&file, &folder)?;
    let token = BotToken::from_file(&file)?;
    let client = Client::new(server.as_str(), token.clone())?;
    let found = look_up(&client).await?;
    let own = Own::named(agents, &found.agent)?;
    let channel = "Which channel shall it listen and speak in? Right-click it in YAPP, and \
        paste its link:";
    let channel = channel_of(&talk.or_ask(said.channel, channel)?)?;

    for command in &said.runs {
        list::check(command)?;
    }
    let runs = match said.runs.is_empty() {
        true => talk.list()?,
        false => said.runs,
    };
    let also = start::MAYBE;
    let also = also
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
    let config = Config {
        server,
        owner: found.owner,
        channel,
        folder,
        list: List { runs },
        ai: None,
        works_with: None,
        pages_in: None,
        tabs: Before::of(&own).tabs,
    };
    can_read(&client, &config).await?;
    let agent = Agent {
        name: found.name,
        username: found.agent,
        owner_name: found.owner_name,
        owner_username: found.owner_username,
        config,
        token,
        claude,
        version,
        also: also.collect(),
    };
    talk.say(&agent.told(&own))?;
    if talk.ask("Type yes to set it up:")?.to_lowercase() != "yes" {
        bail!("Nothing was set up.");
    }
    if let Some(new) = agent.write(&own, &around, &ours)? {
        talk.say(&new)?;
    }
    talk.say(&format!(
        "Done. Open it in a terminal with this line:\n\n{}\n\nIt has the token now, in {}. \
         Delete {}.",
        start::word(&own.start().display().to_string()),
        own.path().display(),
        file.display()
    ))
}

/// Whether the agent hears its channel, and the server says enough for it.
pub(crate) async fn can_read(client: &Client, config: &Config) -> Result<()> {
    let looked = yapp::look(client, config).await.map(drop);
    looked.map_err(|e| {
        let not_there = e
            .downcast_ref()
            .is_some_and(|e: &yapp_bot::Error| e.is(NotFound));
        match not_there {
            true => anyhow!("There's no such channel that this agent can read."),
            false => e,
        }
    })
}

/// The channel in its link, `yapp://channel/<host>/<id>`, or the id alone.
pub(crate) fn channel_of(said: &str) -> Result<ChannelId> {
    let last = said.trim_end_matches('/').rsplit('/').next();
    let id = last.and_then(|id| id.parse().ok());
    id.context("That isn't a channel's link. Right-click the channel and copy it from there.")
}

pub(crate) fn may_carry_a_secret(server: &Url) -> Result<()> {
    if server.scheme() == "https" || yapp_server_address::is_this_computer(server) {
        return Ok(());
    }
    bail!("The server's address has to start with https://")
}

/// Who's who, by the server's word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The bot's username, and its name for people.
    pub agent: String,
    pub name: String,
    pub owner: UserId,
    pub owner_username: String,
    pub owner_name: String,
}

/// Ask the server who the bot is, and whose. This once: from here on it's that account whose
/// word is an order.
pub async fn look_up(client: &Client) -> Result<Found> {
    let me = client.me().await?;
    let Some(owner) = me.owner else {
        bail!(
            "@{} isn't an agent of somebody's, by what the server says, so there's nobody to take \
             orders from. Make an agent with: yapp-cli agent new. If it is one, the server is too \
             old for this.",
            me.user.username
        );
    };
    Ok(Found {
        agent: me.user.username,
        name: me.user.display_name,
        owner: owner.id,
        owner_username: owner.username,
        owner_name: owner.display_name,
    })
}

/// The names it goes by, as a line, if there's more than one. The server doesn't tell an agent who's
/// there, nor whom a name means.
pub(crate) fn hears(username: &str) -> String {
    let Some(short) = username.strip_suffix("-bot") else {
        return String::new();
    };
    format!(
        "Hears: @{username}, and also @{short}. Is somebody there called {short}? Then this agent \
         takes what you write to them as an order: give it another name.\n"
    )
}

/// A line about one of `names`, variables of this terminal, that has a password in it: the agent's
/// commands see what it sees.
pub(crate) fn proxy_with_a_sign_in(names: &[&str]) -> String {
    let has_password = |name: &&&str| {
        let value = std::env::var(name).unwrap_or_default();
        name.to_lowercase().ends_with("_proxy") && value.contains('@')
    };
    let name = names.iter().find(has_password);
    name.map_or_else(String::new, |name| {
        format!("\nNote: {name} has a sign-in in it, and the agent can read that.")
    })
}

/// Everything that's shown before the yes, and written after it.
struct Agent {
    name: String,
    username: String,
    owner_name: String,
    owner_username: String,
    config: Config,
    token: BotToken,
    claude: PathBuf,
    version: Version,
    also: Vec<&'static str>,
}

impl Agent {
    fn told(&self, own: &Own) -> String {
        let Config {
            server,
            owner,
            channel,
            folder,
            list,
            ai: _,
            works_with: _,
            pages_in: _,
            tabs: _,
        } = &self.config;
        let runs = match list.runs.is_empty() {
            true => "nothing".to_owned(),
            false => list.runs.join(", "),
        };
        let hears = hears(&self.username);
        let mut told = format!(
            "{} (@{}) on {}\n\
             Works in: {}\n\
             Takes orders from: {} (@{}, {owner})\n\
             {hears}\
             Listens and speaks in: channel {channel}, where everybody reads what it says\n\
             In Docs: only the pages that you let it into, and it can tell the channel what they say\n\
             Runs without asking: {runs}\n\
             Also without asking: writes in that folder, and what Claude Code takes for only \
             looking, such as ls, grep, uname or git log\n\
             Claude Code {}: {}",
            self.name,
            self.username,
            shown(server),
            folder.display(),
            self.owner_name,
            self.owner_username,
            self.version,
            self.claude.display(),
        );
        told += &proxy_with_a_sign_in(&self.also);
        if own.config().exists() {
            told += &format!("\nThis replaces what's in {}", own.path().display());
            let old = Config::read(own).ok();
            if let Some(with) = old.as_ref().and_then(|old| old.works_with.as_ref()) {
                told += &format!(
                    ". It won't ask @{} any more: join them again with yapp-agent together",
                    with.username
                );
            }
            if old.is_some_and(|old| old.pages_in.is_some()) {
                told += ". Its jobs make no page any more: choose again with yapp-agent pages-in";
            }
        }
        told.extend(Before::of(own).word.map(|word| format!("\n{word}")));
        told
    }

    /// What's new in the folder, in words, if it was set up before.
    fn write(&self, own: &Own, around: &Around, ours: &Path) -> Result<Option<String>> {
        own.make()?;
        // Not under a console that's open.
        let held = own.hold()?;
        own.put(
            &own.token(),
            &format!("{}\n", self.token.expose()),
            Kind::Kept,
        )?;
        Before::kept_in(own, &self.config).keep(own)?;
        let line = start::Line {
            folder: &self.config.folder,
            ours,
            claude: &self.claude,
            also: self.also.clone(),
        };
        own.put(&own.start(), &start::script(&line, own), Kind::Runs)?;
        // The start holds it itself.
        drop(held);
        let path = std::env::var_os("PATH");
        let programs = start::Programs {
            ours,
            claude: &self.claude,
            path: path.as_deref(),
        };
        start::prepare(own, around, &programs, None)
            .map_err(|e| anyhow!("It's written, but can't start: {e:#}"))
    }
}
