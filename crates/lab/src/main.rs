//! `yapp-lab`: what scripts/lab.sh does through the API. See docs/testing-on-screen.md.

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use time::UtcOffset;
use time::macros::format_description;
use yapp_lab::seed::{self, Outcome};
use yapp_lab::story::{Now, Story};

#[derive(Parser)]
#[command(name = "yapp-lab", about = "Seeds the test lab (scripts/lab.sh)")]
struct Cli {
    /// The lab's server, on this machine.
    #[arg(long, env = "YAPP_SERVER")]
    server: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Make the community and its two weeks of messages. The owner's account must exist.
    Seed {
        /// The lab's own database, to date the messages.
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        database_url: String,
        /// The clocks the story's times are on, as `date +%z` says them: `+0100`.
        #[arg(long, default_value = "+0000", value_parser = offset, allow_hyphen_values = true)]
        utc_offset: UtcOffset,
    },
    /// Print the username of the community's owner.
    Owner,
    /// Print the community's name.
    Place,
    /// Add YAPP's own bots.
    Bots,
    /// Let an installed app into a channel and use one of its commands there as the owner,
    /// until it says something new.
    Use {
        /// The app's id, as in its manifest.
        #[arg(long)]
        app: String,
        #[arg(long)]
        channel: String,
        command: String,
        text: String,
    },
}

fn offset(text: &str) -> Result<UtcOffset, String> {
    let format = format_description!("[offset_hour sign:mandatory][offset_minute]");
    UtcOffset::parse(text, format).map_err(|e| e.to_string())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let story = Story::shipped()?;
    match cli.cmd {
        Cmd::Seed {
            database_url,
            utc_offset,
        } => {
            let db = sqlx::PgPool::connect(&database_url)
                .await
                .context("the lab's database")?;
            let name = &story.community.name;
            match seed::seed(&cli.server, &db, &story, Now::at(utc_offset)).await? {
                Outcome::Seeded(messages) => println!(
                    "{name}: {} people, {} channels, {messages} messages",
                    story.people.len(),
                    story.channels.len()
                ),
                Outcome::AlreadyThere => println!("{name} is there already"),
            }
        }
        Cmd::Owner => println!("{}", story.owner().name),
        Cmd::Place => println!("{}", story.community.name),
        Cmd::Use {
            app,
            channel,
            command,
            text,
        } => {
            let said =
                yapp_lab::bots::use_command(&cli.server, &story, &app, &channel, &command, &text);
            println!("#{channel}: {}", said.await?);
        }
        Cmd::Bots => {
            let bots = yapp_lab::bots::add_official(&cli.server, &story).await?;
            println!("bots: {}", bots.join(", "));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_read_as_date_prints_them() {
        assert_eq!(offset("+0100"), Ok(time::macros::offset!(+1)));
        assert_eq!(offset("-0330"), Ok(time::macros::offset!(-3:30)));
        assert!(offset("CET").is_err());
    }
}
