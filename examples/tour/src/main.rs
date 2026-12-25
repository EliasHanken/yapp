//! Run Tour. The server and token come from the environment (`YAPP_SERVER`, and
//! `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`), never from a flag; the
//! list from the file named by `TOUR_FILE` (`tour.toml`).

use std::path::PathBuf;

use tracing_subscriber::EnvFilter;
use yapp_tour::list::List;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it
    // logs frames' bytes, and the gateway's first frame holds the token.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let path = std::env::var_os("TOUR_FILE");
    let path = path.map_or_else(|| PathBuf::from("tour.toml"), PathBuf::from);
    let bot = yapp_tour::bot(yapp_bot::Client::from_env()?, List::read(&path)?).await?;
    tracing::info!("showing people around");
    Ok(bot.run().await?)
}
