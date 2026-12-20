//! {{title}}: a YAPP bot. `yapp-cli app dev` runs it against your server, with the token
//! in the environment (never on the command line).

use std::process::ExitCode;

use tracing_subscriber::EnvFilter;
use yapp_bot::{Bot, Client, Message};

#[tokio::main]
async fn main() -> ExitCode {
    // The WebSocket library logs frames' bytes at `trace`, and the first one holds the
    // bot's token: keep it at `info` whatever RUST_LOG says.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("tungstenite=info".parse().unwrap_or_default());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let client = match Client::from_env() {
        Ok(client) => client,
        Err(e) => {
            eprintln!("{{name}}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let bot = Bot::new(client)
        // `/hello`: answer in the channel, with a button.
        .command("hello", |i| async move {
            let name = i.user().display_name.clone();
            let message = Message::text(format!("Hello, {name}!")).button("wave", "Wave back");
            i.reply(message).await?;
            Ok(())
        })
        // The button: answer only to whoever pressed it.
        .button("wave", |i| async move { i.reply_private("👋").await });

    println!("{{name}} is running: type /hello in a channel. Ctrl-C stops it.");
    match bot.run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{{name}}: {e}");
            ExitCode::FAILURE
        }
    }
}
