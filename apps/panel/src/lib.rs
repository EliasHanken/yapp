//! `yapp-panel`, also `yapp-cli app check` and `app run`: a panel made by someone who doesn't
//! code, with their own AI (docs/plans/2026-12-23-app-panels.md, section 7). Their program gets
//! a line of JSON and gives one back ([`contract`]); everything else is done here.
//!
//! It's the maker's own program on the maker's own computer, with all they may do there. So
//! it isn't kept in a box; it's kept from the bot's token as far as that goes.

pub mod check;
mod check_bot;
pub mod computer;
pub mod contract;
mod crowd;
pub mod folder;
pub mod for_app;
mod game;
pub mod http;
pub mod link;
mod newer;
#[cfg(any(windows, test))]
mod path;
pub mod process;
pub mod program;
pub mod run;
pub mod secrets;
pub mod stand_in;
mod tokens;
mod turns;
mod words;

pub use words::{Output, shown, terminal_safe};

#[cfg(test)]
#[cfg(unix)]
mod e2e;
#[cfg(test)]
#[cfg(unix)]
mod e2e_bot;
