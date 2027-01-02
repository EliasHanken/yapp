//! `yapp-lab`: what scripts/lab.sh and scripts/showcase.sh do through the API. See
//! docs/testing-on-screen.md.

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use time::UtcOffset;
use time::macros::format_description;
use yapp_lab::making;
use yapp_lab::panels;
use yapp_lab::seed::{self, Outcome};
use yapp_lab::story::{Now, Story};

#[derive(Parser)]
#[command(name = "yapp-lab", about = "Seeds the test lab (scripts/lab.sh)")]
struct Cli {
    /// The lab's server, on this machine.
    #[arg(long, env = "YAPP_SERVER")]
    server: String,
    /// Whose place: club, workplace, dev, arcade or northside.
    #[arg(long, default_value = "club")]
    story: String,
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
    /// Add channels to a community that's there already, with what was said in them, and print
    /// which. What's there stays as it is.
    AddRooms {
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        database_url: String,
        /// As for `seed`.
        #[arg(long, default_value = "+0000", value_parser = offset, allow_hyphen_values = true)]
        utc_offset: UtcOffset,
        #[arg(required = true)]
        rooms: Vec<String>,
    },
    /// Print the community's channels.
    Rooms,
    /// Make a panel as its owner, the way people make their own, and print the code that links
    /// a folder to it.
    MakePanel {
        #[arg(long)]
        channel: String,
        /// The bot's name, if it isn't the panel's.
        #[arg(long)]
        bot: Option<String>,
        name: String,
    },
    /// Show a panel that was made to everyone, once its program runs, and use it as the story
    /// says.
    ShowPanel {
        #[arg(long)]
        channel: String,
        name: String,
    },
    /// Print the username of the community's owner.
    Owner,
    /// Print the community's name.
    Place,
    /// Add YAPP's own bots.
    Bots {
        /// Only the one with this id. May be given more than once.
        #[arg(long)]
        only: Vec<String>,
    },
    /// Make channels of made-up panels for the sandbox: good ones, some with lines, and
    /// one in each state without a page.
    Panels {
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[command(flatten)]
        at: Place,
    },
    /// Answer presses on Game night's panels, until stopped.
    PanelsBot {
        #[command(flatten)]
        at: Place,
    },
    /// Take one of the good ones out, to see it go in an open app.
    RemovePanel {
        /// Its name on the tab.
        title: String,
        #[command(flatten)]
        at: Place,
    },
    /// Put an installed app's panels in a channel.
    AddPanels {
        /// The app's id, as in its manifest.
        #[arg(long)]
        app: String,
        #[arg(long)]
        channel: String,
    },
    /// Let everyone who reads a channel follow the logs on an installed app's panels there.
    OpenLogs {
        /// The app's id, as in its manifest.
        #[arg(long)]
        app: String,
        #[arg(long)]
        channel: String,
    },
    /// Let the made-up people go about their day while an app of the showcase is open, until
    /// stopped.
    People {
        /// The showcase's folder, with the pid files of its apps.
        dir: std::path::PathBuf,
        /// Also while no app is open, for pictures without a window.
        #[arg(long)]
        always: bool,
    },
    /// Have some of the people play Game night's games, for its Scores: in the club or in The Arcade.
    Games {
        /// As for `seed`: which day it is.
        #[arg(long, default_value = "+0000", value_parser = offset, allow_hyphen_values = true)]
        utc_offset: UtcOffset,
    },
    /// Ask the front desk for a few things, as the people of the workplace.
    Requests,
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

/// A workspace that's there already, and its owner.
#[derive(clap::Args)]
struct Place {
    #[arg(long, default_value = "alice")]
    owner: String,
    #[arg(long, default_value = "Dev Collective")]
    workspace: String,
}

fn offset(text: &str) -> Result<UtcOffset, String> {
    let format = format_description!("[offset_hour sign:mandatory][offset_minute]");
    UtcOffset::parse(text, format).map_err(|e| e.to_string())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let story = Story::called(&cli.story)?;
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
        Cmd::AddRooms {
            database_url,
            utc_offset,
            rooms,
        } => {
            let db = sqlx::PgPool::connect(&database_url)
                .await
                .context("the showcase's database")?;
            let now = Now::at(utc_offset);
            let made = seed::add_rooms(&cli.server, &db, &story, now, &rooms).await?;
            made.iter().for_each(|room| println!("{room}"));
        }
        Cmd::Rooms => story.channels.iter().for_each(|c| println!("{}", c.name)),
        Cmd::MakePanel { channel, bot, name } => {
            println!(
                "{}",
                making::make_panel(&cli.server, &story, &channel, &name, bot).await?
            );
        }
        Cmd::ShowPanel { channel, name } => {
            let pressed = making::show_panel(&cli.server, &story, &channel, &name).await?;
            println!("#{channel}: {name} on a tab, pressed {pressed} times");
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
        Cmd::OpenLogs { app, channel } => {
            let opened = yapp_lab::bots::open_logs(&cli.server, &story, &app, &channel);
            println!(
                "#{channel}: everyone can watch {}",
                opened.await?.join(", ")
            );
        }
        Cmd::AddPanels { app, channel } => {
            let added = yapp_lab::bots::add_panels(&cli.server, &story, &app, &channel).await?;
            println!("#{channel}: {} on a tab", added.join(", "));
        }
        Cmd::People { dir, always } => {
            yapp_lab::people::live(&cli.server, &dir, always).await?;
        }
        Cmd::Games { utc_offset } => {
            let today = Now::at(utc_offset).day(0);
            let evening = yapp_lab::bots::Evening::of(&cli.story)?;
            let played = yapp_lab::bots::play_games(&cli.server, &story, evening, today).await?;
            println!("#{}: {played} games played", evening.channel);
        }
        Cmd::Requests => {
            let asked = yapp_lab::bots::ask_the_front_desk(&cli.server, &story).await?;
            println!("#front-desk: {asked} requests");
        }
        Cmd::Panels { database_url, at } => {
            let db = sqlx::PgPool::connect(&database_url)
                .await
                .context("the sandbox's database")?;
            let made = panels::seed(&cli.server, &db, &at.owner, &at.workspace).await?;
            let how = if made { "" } else { " already" };
            let (good, lines, moving) = (panels::GOOD, panels::LINES, panels::MOVING);
            let (states, private) = (panels::STATES, panels::PRIVATE);
            println!(
                "panels: in #{good}, #{lines}, #{moving} and #{states}, and some to add in {private}{how}"
            );
        }
        Cmd::PanelsBot { at } => {
            panels::bot::run(&cli.server, &at.owner, &at.workspace).await?;
        }
        Cmd::RemovePanel { title, at } => {
            panels::take_out(&cli.server, &at.owner, &at.workspace, &title).await?;
            println!("panels: {title} is out of #{}", panels::GOOD);
        }
        Cmd::Bots { only } => {
            let bots = yapp_lab::bots::add_official(&cli.server, &story, &only).await?;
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
