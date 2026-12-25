//! Run the game server's bot. The server and token come from the environment (`YAPP_SERVER`, and
//! `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`), never from a flag;
//! which machine from the file named by `MINECRAFT_CONFIG` (`minecraft.toml`).

use std::path::PathBuf;

use tracing_subscriber::EnvFilter;
use yapp_machine::settings::Settings;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it
    // logs frames' bytes, and the gateway's first frame holds the token.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let path = std::env::var_os("MINECRAFT_CONFIG");
    let path = path.map_or_else(|| PathBuf::from("minecraft.toml"), PathBuf::from);
    let settings = Settings::read(&path)?;
    let bot = yapp_minecraft::bot(yapp_bot::Client::from_env()?, settings).await?;
    tracing::info!("watching");
    Ok(bot.run().await?)
}
