//! YAPP's own bots, added to the lab's community the way its owner would.

use std::time::Duration;

use anyhow::{Context as _, Result};
use yapp_protocol::apps::{AppDto, Approval, InstallAppRequest, InstallAppResponse};
use yapp_protocol::official::OfficialAppsResponse;

use crate::api::Api;
use crate::seed::{community, password};
use crate::story::Story;

/// How long the bots' process has to say it's there.
const PATIENCE: u32 = 40;

/// Add every official bot this server carries, unless one is there already. Returns their
/// names.
pub async fn add_official(server: &str, story: &Story) -> Result<Vec<String>> {
    let owner = &story.owner().name;
    let owner = Api::new(server)?.login(owner, &password(owner)).await?;
    let community = community(&owner, story).await?;
    let community = community.context("the lab isn't seeded")?.id.to_string();
    let mut official: OfficialAppsResponse = owner.get(&["v1", "apps", "official"]).await?;
    for _ in 0..PATIENCE {
        if official.running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        official = owner.get(&["v1", "apps", "official"]).await?;
    }
    anyhow::ensure!(official.running, "the official bots' process isn't running");
    let mut names = Vec::new();
    for app in &official.apps {
        let path = ["v1", "workspaces", &community, "apps"];
        let _: InstallAppResponse = (owner.post(&path, &as_asked(app)?).await)
            .with_context(|| format!("adding {}", app.manifest["name"]))?;
        names.push(app.manifest["name"].as_str().unwrap_or_default().to_owned());
    }
    Ok(names)
}

/// Install `app` with what its latest version asks for.
fn as_asked(app: &AppDto) -> Result<InstallAppRequest> {
    let version = app.manifest["version"].as_str();
    let scopes = app.manifest["scopes"].as_array();
    Ok(InstallAppRequest {
        app_id: app.id,
        approval: Approval {
            version: version.context("a manifest without a version")?.to_owned(),
            scopes: (scopes.context("a manifest without scopes")?.iter())
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect(),
        },
    })
}
