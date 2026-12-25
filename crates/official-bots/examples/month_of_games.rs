//! Fills a throwaway server with a made-up month of Game night, to look at its scores.
//! Prints SQL for the bot's storage in one channel:
//!
//! ```sh
//! cargo run -q -p yapp-official-bots --example month_of_games -- INSTALLATION CHANNEL PERSON... \
//!     | docker exec -i yapp-dev-postgres-1 psql -q -U yapp yapp_sandbox
//! ```
//!
//! The ids are in the tables `app_installations`, `channels` and `users`. An open panel
//! shows it within half an hour, or at once after the server starts again.

use anyhow::{Context as _, Result};
use yapp_bot::types::{ChannelId, InstallationId, UserId};

fn main() -> Result<()> {
    let mut ids = std::env::args().skip(1);
    let mut next = || ids.next().context("INSTALLATION CHANNEL PERSON...");
    let installation: InstallationId = next()?.parse()?;
    let channel: ChannelId = next()?.parse()?;
    let people = ids
        .map(|id| Ok(id.parse()?))
        .collect::<Result<Vec<UserId>>>()?;
    let now = time::OffsetDateTime::now_utc();
    for (key, value) in yapp_official_bots::a_month_of_games(channel, &people, now) {
        let value = value.to_string().replace('\'', "''");
        println!(
            "INSERT INTO bot_storage (installation_id, key, value) \
             VALUES ('{installation}', '{key}', '{value}') \
             ON CONFLICT (installation_id, key) DO UPDATE SET value = excluded.value;"
        );
    }
    Ok(())
}
