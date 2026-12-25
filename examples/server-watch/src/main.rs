//! Run Server watch. The server and token come from the environment (`YAPP_SERVER`, and
//! `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`), never from a flag;
//! what to watch from the file named by `SERVER_WATCH_CONFIG` (`server-watch.toml`).

use std::path::PathBuf;

use tracing_subscriber::EnvFilter;
use yapp_server_watch::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it
    // logs frames' bytes, and the gateway's first frame holds the token.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let path = std::env::var_os("SERVER_WATCH_CONFIG");
    let path = path.map_or_else(|| PathBuf::from("server-watch.toml"), PathBuf::from);
    let config = Config::read(&path)?;
    let bot = yapp_server_watch::bot(yapp_bot::Client::from_env()?, config).await?;
    tracing::info!("watching");
    Ok(bot.run().await?)
}
