//! Run Mission control. The server and token come from the environment (`YAPP_SERVER`, and
//! `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`), never from a flag.

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> yapp_bot::Result<()> {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it
    // logs frames' bytes, and the gateway's first frame holds the token.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let bot = yapp_mission_control::bot(yapp_bot::Client::from_env()?);
    tracing::info!("ready for a crew");
    bot.run().await
}
