//! `yapp-panel`, the small helper that comes with the app. The app puts a copy of it in its
//! data folder and names that in the line that people paste
//! (docs/plans/2026-12-23-app-panels.md, section 7).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use panel_helper::{check, for_app, run, terminal_safe};
use url::Url;
use yapp_helper_program::talk;
use yapp_server_address::read_with_path;

/// Keeps your panel or bot in YAPP going, from the folder its program is in.
#[derive(Parser)]
#[command(name = "yapp-panel", version)]
struct Cli {
    #[command(subcommand)]
    todo: Todo,
}

#[derive(Subcommand)]
enum Todo {
    /// Keep the panel or bot in this folder going, for as long as this runs. The first time with
    /// the line from YAPP, which has the server and a code.
    Run {
        /// The folder with panel.toml or bot.toml (default: this one).
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// The server's address, the first time: the folder remembers it.
        #[arg(long, requires = "link", value_parser = read_with_path)]
        server: Option<Url>,
        /// The code from YAPP that links this folder to your panel or bot. It works once, for ten
        /// minutes.
        #[arg(long, value_name = "CODE", requires = "server")]
        link: Option<String>,
    },
    /// Run the panel in this folder once, without a server, and say what's wrong with its
    /// page and what to do. Presses no button. A bot gets a few messages instead.
    Check {
        /// The folder with panel.toml or bot.toml (default: this one).
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Something to write to a bot, to see what it answers. Can be there several times.
        #[arg(long, value_name = "WORDS")]
        say: Vec<String>,
        /// The same as JSON, for an AI that runs commands.
        #[arg(long)]
        json: bool,
    },
    /// For YAPP itself: read this folder, start nothing, and say what's in it.
    #[command(name = talk::LOOK, hide = true)]
    AppLook { folder: PathBuf },
    /// For YAPP itself: keep what's in this folder going until the input closes.
    #[command(name = talk::RUN, hide = true)]
    AppRun { folder: PathBuf },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let done = match Cli::parse().todo {
        Todo::Run {
            folder,
            server,
            link,
        } => run::run(&folder, server.as_ref().zip(link.as_deref())).await,
        Todo::Check { folder, say, json } => check::run(&folder, &say, json).await,
        Todo::AppLook { folder } => return for_app::look(&folder),
        Todo::AppRun { folder } => return for_app::run(&folder).await,
    };
    done.unwrap_or_else(|e| {
        // It can hold words of a server or of a file.
        eprintln!("{}", terminal_safe(&format!("{e:#}")));
        ExitCode::FAILURE
    })
}
