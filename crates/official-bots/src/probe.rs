//! A bot for tests, and for measuring what the process takes: `/probe` counts how often
//! it was used, in its storage, so a test sees it survive a restart. Never in a release.

use yapp_bot::{Bot, Client};

use crate::OfficialBot;

pub const PROBE: OfficialBot = OfficialBot {
    manifest: r#"
manifest = 1
id = "yapp.probe"
name = "Probe"
version = "1.0.0"
host_api = "^1"
description = "Counts how often it was used."
scopes = ["commands", "messages:write"]

[[commands]]
name = "probe"
description = "Count one more"
"#,
    id: "yapp.probe",
    build: bot,
    page: None,
};

fn bot(client: Client) -> Bot {
    let storage = client.clone();
    Bot::new(client).command("probe", move |i| {
        let storage = storage.clone();
        async move {
            let count = storage.stored::<u32>("count").await?.unwrap_or(0) + 1;
            storage.store("count", &count).await?;
            i.reply(format!("Used {count} times")).await.map(drop)
        }
    })
}
