//! The token that a line was traded for, until the agent is set up with it. The server gives it
//! before its person could say yes, so on a no it has to end.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Result;
use url::Url;
use yapp_bot::{BotToken, Client};

/// A server that doesn't answer keeps nobody longer.
const PATIENCE: Duration = Duration::from_secs(10);
const STAYS: &str = "The token that YAPP gave for the line couldn't be taken back. Nobody has it, and \
    it ends once you connect this agent with a new line, or remove the agent.";

/// A token that nobody uses yet.
pub struct Unused {
    client: Client,
    /// It's in use. Held while the program is ended and gives it up.
    used: Arc<Mutex<bool>>,
}

impl Unused {
    /// `token`, which `client` has. From here on it's given up too when this program is ended,
    /// as by Ctrl+C at a question: that's a no.
    pub fn watch(client: Client, server: &Url, token: &BotToken) -> Result<Unused> {
        let used = Arc::default();
        on_end(
            Client::new(server.as_str(), token.clone())?,
            Arc::clone(&used),
        )?;
        Ok(Unused { client, used })
    }

    /// It's set up, and stays.
    pub fn is_used(self) {
        *self.used.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// End it on the server. What its person has to know if that didn't work.
    pub async fn give_up(self) -> Option<&'static str> {
        give_up(&self.client).await
    }
}

async fn give_up(client: &Client) -> Option<&'static str> {
    match tokio::time::timeout(PATIENCE, client.give_up_token()).await {
        Ok(Ok(())) => None,
        // It ended some other way.
        Ok(Err(yapp_bot::Error::Api { status: 401, .. })) => None,
        _ => Some(STAYS),
    }
}

/// On a thread of its own, as this one waits for the keyboard. `client` is its own too: one
/// that was used already has a connection that only this thread could go on with.
#[cfg(unix)]
fn on_end(client: Client, used: Arc<Mutex<bool>>) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut ends = {
        let _here = runtime.enter();
        crate::ends::Ends::new()?
    };
    std::thread::Builder::new()
        .name("ends".into())
        .spawn(move || {
            runtime.block_on(ends.asked());
            let used = used.lock().unwrap_or_else(PoisonError::into_inner);
            if !*used && let Some(word) = runtime.block_on(give_up(&client)) {
                eprintln!("\n{word}");
            }
            // As a shell has it for Ctrl+C.
            std::process::exit(130);
        })?;
    Ok(())
}

/// An agent isn't started on Windows yet, and being ended isn't heard there.
#[cfg(not(unix))]
fn on_end(_: Client, _: Arc<Mutex<bool>>) -> Result<()> {
    Ok(())
}
