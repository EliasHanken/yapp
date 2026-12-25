//! `yapp-cli app …`: making and running bots (M3 slice 7, ADR-0016).
//!
//! - `app new <name>` scaffolds a bot project in Rust, TypeScript or Python
//!   ([`scaffold`]).
//! - `app install <workspace>` registers and installs it, keeping its token in a file
//!   only you can read ([`install`]).
//! - `app dev` runs it against the server, whatever its language, with a line for each
//!   API call and a prompt to replay events ([`dev`]).
//! - `app check` and `app run` are for a panel that someone made with their own AI
//!   ([`maker`]).
//!
//! No command takes a token or secret as an argument, and none prints one. The code for `app
//! run --link` works once.

pub mod dev;
pub mod install;
pub mod maker;
mod process;
pub mod scaffold;
pub mod secrets;

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};
use url::Url;
use yapp_client_core::server_address::read_with_path;

/// The language of a new bot project (`app new --template`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Language {
    /// On the `yapp-bot` SDK, through the bot gateway; `app dev` runs it.
    Rust,
    /// A webhook handler for Node 22.18 or newer, with no dependencies.
    Typescript,
    /// A webhook handler on Python's standard library alone.
    Python,
}

#[derive(Subcommand)]
pub enum AppCmd {
    /// Make a new bot project in a new folder <name> (or --dir).
    New {
        name: String,
        /// The language it's in.
        #[arg(long, value_enum, default_value_t = Language::Rust)]
        template: Language,
        /// Its manifest id (default: <your username>.<name>, from the account you're
        /// logged in as).
        #[arg(long)]
        id: Option<String>,
        /// Where to make it (default: ./<name>).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// For a Rust bot: a checkout's crates/yapp-bot to build on (default: this CLI's
        /// own checkout, else the YAPP repository).
        #[arg(long)]
        sdk: Option<PathBuf>,
    },
    /// Register this folder's bot and install it into <workspace> (log in first).
    Install {
        workspace: String,
        /// The bot project (default: this folder).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Run this folder's bot (Rust, TypeScript or Python) against the server, printing a
    /// line for each API call; type `?` at its prompt to replay events. Its token comes
    /// from YAPP_BOT_TOKEN or a file only you can read (.yapp/bot-token, or
    /// YAPP_BOT_TOKEN_FILE), never a flag.
    Dev {
        /// The bot project (default: this folder).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Run the panel in this folder once, without a server, and say what's wrong with its
    /// page and what to do. Presses no button.
    Check {
        /// The folder with panel.toml (default: this one).
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// The same as JSON, for an AI that runs commands.
        #[arg(long)]
        json: bool,
    },
    /// Keep the panel in this folder going, for as long as this runs. The first time with
    /// the line from YAPP, which has the server and a code.
    Run {
        /// The folder with panel.toml (default: this one).
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// The server's address, the first time: the folder remembers it.
        #[arg(long = "server", requires = "link", value_parser = read_with_path)]
        at: Option<Url>,
        /// The code from YAPP that links this folder to your panel. It works once, for ten
        /// minutes.
        #[arg(long, value_name = "CODE")]
        link: Option<String>,
    },
}
