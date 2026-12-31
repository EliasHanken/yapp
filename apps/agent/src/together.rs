//! `yapp-agent together atlas forge`: lets two agents of one person ask each other. Each is told
//! which account the other is, **as the server says it to that agent's own token**, and both have to
//! have the same owner there. That's why it's done at the computer that has both.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Result, bail};
use yapp_bot::{BotToken, Client};

use crate::config::{Config, Partner};
use crate::own::Own;
use crate::setup::Talk;
use crate::talk::MOST;
use crate::words::Me;
use crate::yapp;

/// One of the two, and what the server says of it.
struct One {
    own: Own,
    config: Config,
    me: Me,
}

impl One {
    async fn find(agents: &Path, name: &str) -> Result<One> {
        let own = find(agents, name)?;
        own.check_private()?;
        let config = Config::read(&own)?;
        if config.ai.is_some() {
            bail!("{name} is an agent that you connected. One like that can't ask another yet.");
        }
        let client = Client::new(config.server.as_str(), BotToken::from_file(&own.token())?)?;
        let me = yapp::look(&client, &config).await?;
        // It's what the other one writes in the channel.
        Own::named(agents, &me.username)?;
        Ok(One { own, config, me })
    }

    fn as_partner(&self) -> Partner {
        Partner {
            agent: self.me.agent,
            username: self.me.username.clone(),
        }
    }

    fn keep(&self, with: &One) -> Result<()> {
        let config = Config {
            works_with: Some(with.as_partner()),
            ..self.config.clone()
        };
        config.keep(&self.own)
    }
}

/// The agent that goes by `name`, with or without the ending that every bot gets.
fn find(agents: &Path, name: &str) -> Result<Own> {
    let name = name.trim_start_matches('@');
    for name in [name.to_owned(), format!("{name}-bot")] {
        let own = Own::named(agents, &name)?;
        if own.config().exists() {
            return Ok(own);
        }
    }
    bail!("There's no agent called {name} on this computer. Set it up with: yapp-agent setup")
}

/// Whether the two are different ones of the same person, in the same channel.
fn may_work_together(on_one_server: bool, one: &Me, other: &Me) -> Result<()> {
    if on_one_server && one.agent == other.agent {
        bail!("That's the same agent twice.");
    }
    if !on_one_server || one.owner != other.owner {
        bail!("The two have to be on one server, and yours both.");
    }
    if one.channel != other.channel {
        bail!(
            "The two speak in different channels. Run yapp-agent setup again for one of them, with \
             the other's channel."
        );
    }
    Ok(())
}

/// Join the two called `names`, after a typed yes.
pub async fn join(
    agents: &Path,
    names: [&str; 2],
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let [first, second] = names;
    let first = One::find(agents, first).await?;
    let second = One::find(agents, second).await?;
    may_work_together(
        first.config.server == second.config.server,
        &first.me,
        &second.me,
    )?;
    // Not under a console that's open: it goes by what was there at its start.
    let _held = (first.own.hold()?, second.own.hold()?);
    let (one, other) = (&first.me.username, &second.me.username);
    let mut told = format!(
        "@{one} and @{other} will ask each other, in channel {}.\n\
         Everybody there reads that. After {MOST} messages between them both wait for a word of {}.\n\
         What one asks, the other may do: change files in its own folder, run what's on its list, \
         change the pages it was let into. So words that somebody planted where one reads can reach \
         the other.",
        first.me.channel, first.me.owner_name
    );
    for (at, with) in [(&first, &second), (&second, &first)] {
        if let Some(before) = &at.config.works_with
            && before.agent != with.me.agent
        {
            told += &format!(
                "\n@{} worked with @{} until now, and that ends.",
                at.me.username, before.username
            );
        }
    }
    talk.say(&told)?;
    if talk.ask("Type yes to join them:")?.to_lowercase() != "yes" {
        bail!("Nothing was changed.");
    }
    first.keep(&second)?;
    second.keep(&first)?;
    talk.say("Done. It counts from the next start of each console.")
}

/// The agent called `name` works alone again. What's said then.
pub fn part(agents: &Path, name: &str) -> Result<String> {
    let own = find(agents, name)?;
    let _held = own.hold()?;
    let mut config = Config::read(&own)?;
    let Some(with) = config.works_with.take() else {
        return Ok("It works alone already.".to_owned());
    };
    config.keep(&own)?;
    Ok(format!(
        "Done. It asks @{} nothing any more, and takes no question of it.",
        with.username
    ))
}

#[cfg(test)]
mod tests {
    use yapp_domain::{ChannelId, UserId};

    use super::*;
    use crate::words::tests::me;

    #[test]
    fn only_two_of_one_owner_in_one_channel_are_joined() {
        let atlas = me();
        let forge = Me {
            agent: UserId::new(),
            ..atlas.clone()
        };
        let theirs = Me {
            owner: UserId::new(),
            ..forge.clone()
        };
        let elsewhere = Me {
            channel: ChannelId::new(),
            ..forge.clone()
        };
        may_work_together(true, &atlas, &forge).unwrap();
        for (on_one_server, other, why) in [
            (true, &atlas, "same agent twice"),
            (true, &theirs, "yours both"),
            (false, &forge, "on one server"),
            (true, &elsewhere, "different channels"),
        ] {
            let said = may_work_together(on_one_server, &atlas, other).unwrap_err();
            assert!(said.to_string().contains(why), "{said}");
        }
    }
}
