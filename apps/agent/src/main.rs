use std::io::{stdin, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use panel_helper::terminal_safe;
use yapp_agent::folder::Around;
use yapp_agent::own::Own;
use yapp_agent::{mcp, setup, start};

/// Joins your own Claude Code to YAPP, as your agent.
#[derive(Parser)]
#[command(name = "yapp-agent", version)]
struct Cli {
    #[command(subcommand)]
    todo: Todo,
}

#[derive(Subcommand)]
enum Todo {
    /// Set an agent up on this computer: which folder it works in, and what it may do there.
    /// Asks for what isn't given here.
    Setup {
        /// The one folder it works in. Best a clone of its own.
        #[arg(long)]
        folder: Option<PathBuf>,
        /// The address of the YAPP server.
        #[arg(long)]
        server: Option<String>,
        /// The file with the bot's token, that only you can read.
        #[arg(long, value_name = "FILE")]
        token_file: Option<PathBuf>,
        /// The channel it listens and speaks in: its link, from a right click in YAPP.
        #[arg(long)]
        channel: Option<String>,
        /// A command it may run without asking, such as "cargo test *". Can be given again.
        #[arg(long, value_name = "COMMAND")]
        runs: Vec<String>,
    },
    /// For the script `start`: look around, and write the settings anew.
    #[command(hide = true)]
    Prepare {
        #[arg(long)]
        agent: PathBuf,
        /// The Claude Code that starts after it.
        #[arg(long)]
        claude: PathBuf,
    },
    /// For Claude Code: the MCP server it starts.
    #[command(hide = true)]
    Mcp {
        #[arg(long)]
        agent: PathBuf,
    },
}

async fn run(todo: Todo) -> Result<ExitCode> {
    match todo {
        Todo::Setup {
            folder,
            server,
            token_file,
            channel,
            runs,
        } => {
            let said = setup::Said {
                folder,
                server,
                token_file,
                channel,
                runs,
            };
            let mut talk = setup::Talk {
                input: stdin().lock(),
                out: stdout(),
            };
            setup::run(said, &Own::of_all()?, &mut talk).await?;
        }
        Todo::Prepare { agent, claude } => {
            let own = Own::at(agent);
            let path = std::env::var_os("PATH");
            let programs = start::Programs {
                ours: &start::ours()?,
                claude: &claude,
                path: path.as_deref(),
            };
            start::prepare(&own, &Around::here(own.all())?, &programs)?;
            if let Some(word) = mcp::word_at_the_start(&own).await {
                eprintln!("{}", terminal_safe(&word));
            }
        }
        Todo::Mcp { agent } => return mcp::run(agent).await,
    }
    Ok(ExitCode::SUCCESS)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let done = run(Cli::parse().todo).await;
    done.unwrap_or_else(|e| {
        // It can hold words of a server or of a file.
        eprintln!("{}", terminal_safe(&format!("{e:#}")));
        ExitCode::FAILURE
    })
}
