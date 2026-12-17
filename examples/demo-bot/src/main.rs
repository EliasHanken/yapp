//! Run the demo bot on the bot gateway. The server and token come from the environment
//! (`YAPP_SERVER`, and `YAPP_BOT_TOKEN` or a `0600` file named by `YAPP_BOT_TOKEN_FILE`),
//! which is how `yapp-cli app dev` starts it; never from a flag.

use std::process::ExitCode;

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    // `RUST_LOG` as asked, but the WebSocket library never below `info`: at `trace` it
    // logs frames' bytes, and the gateway's first frame holds the token.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default())
        .add_directive("tokio_tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let client = match yapp_bot::Client::from_env() {
        Ok(client) => client,
        Err(e) => {
            eprintln!("yapp-demo-bot: {e}");
            return ExitCode::FAILURE;
        }
    };
    match client.me().await {
        Ok(me) => {
            tracing::info!(bot = %me.user.username, "connected; waiting for /roll, /remind and /standup")
        }
        Err(e) => {
            eprintln!("yapp-demo-bot: {e}");
            return ExitCode::FAILURE;
        }
    }
    match yapp_demo_bot::bot(client).run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yapp-demo-bot: {e}");
            ExitCode::FAILURE
        }
    }
}
