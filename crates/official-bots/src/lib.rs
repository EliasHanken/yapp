//! YAPP's official bots (docs/plans/2026-12-22-official-bots.md): bots like anyone's, on
//! the same SDK and the same API, that come with the server's program and run beside it
//! (`yapp-server bots`), so a bot that fails can't stop chat.
//!
//! - [`SHIPPED`] is what this program carries. The server registers each one's manifest at
//!   its start; a workspace's admin adds it.
//! - [`run`] is the process: it reads the key the server wrote for this start, follows
//!   which workspaces have an official bot, and runs one [`Bot`] for each on the bot
//!   gateway. It keeps nothing on disk and reaches nothing but the server on this
//!   machine; what a bot must remember goes in its storage on the server.

mod run;
mod server;

#[cfg(feature = "probe")]
pub mod probe;

pub use run::{Options, run};

use yapp_bot::{Bot, Client};

/// An official bot: its app's manifest, and the bot for one installation of it.
#[derive(Debug, Clone, Copy)]
pub struct OfficialBot {
    /// `yapp-app.toml`; its id starts `yapp.`. A changed manifest needs a higher version.
    pub manifest: &'static str,
    /// Its id, as the manifest says.
    pub id: &'static str,
    pub build: fn(Client) -> Bot,
}

/// The official bots this program carries. None yet: "Who's in?" is the first
/// (the plan's slice 6), and until then nothing is registered or offered.
pub const SHIPPED: &[OfficialBot] = &[];

#[cfg(test)]
mod tests {
    use yapp_app_manifest::Manifest;

    use super::*;

    #[test]
    fn every_bot_has_a_manifest_the_server_takes() {
        #[cfg(feature = "probe")]
        let bots = [SHIPPED, &[probe::PROBE]].concat();
        #[cfg(not(feature = "probe"))]
        let bots = SHIPPED.to_vec();
        for bot in &bots {
            let manifest = Manifest::from_toml(bot.manifest).unwrap();
            assert_eq!(manifest.id().as_str(), bot.id);
            assert!(bot.id.starts_with(yapp_protocol::official::ID_PREFIX));
        }
        let mut ids: Vec<&str> = bots.iter().map(|b| b.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), bots.len(), "one bot an id");
    }

    #[test]
    fn the_probe_is_never_shipped() {
        assert!(SHIPPED.iter().all(|b| b.id != "yapp.probe"));
    }
}
