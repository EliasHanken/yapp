//! Run Music. The server and token come from the environment (`YAPP_SERVER`, and
//! `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`), never from a flag; what it
//! plays from the file named by `MUSIC_FILE` (`music.toml`).

use std::path::PathBuf;

use tracing_subscriber::EnvFilter;
use yapp_bot_voice::Voice;
use yapp_music::settings::Settings;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it logs
    // what it sends, the bot's token and its pass for the room among it. The web library too,
    // for stations' addresses.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| {
            EnvFilter::new("info,livekit=warn,libwebrtc=off,symphonia_bundle_mp3=warn")
        })
        .add_directive("hyper=info".parse().unwrap_or_default())
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let path = std::env::var_os("MUSIC_FILE");
    let path = path.map_or_else(|| PathBuf::from("music.toml"), PathBuf::from);
    let client = yapp_bot::Client::from_env()?;
    let voice = Voice::new(&client);
    let (bot, jukebox) = yapp_music::bot(client, &voice, Settings::read(&path)?)?;
    let ended = tokio::select! {
        ran = bot.run() => ran.map_err(anyhow::Error::from),
        stopped = stopped() => stopped.map_err(anyhow::Error::from),
    };
    // Also after an error: the room hears a goodbye.
    jukebox.leave().await;
    ended
}

/// Ctrl-C, or being told to stop.
async fn stopped() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut told = signal(SignalKind::terminate())?;
        tokio::select! {
            pressed = tokio::signal::ctrl_c() => pressed,
            _ = told.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
