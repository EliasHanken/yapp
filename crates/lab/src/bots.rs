//! The lab's bots, added to its community and used the way its owner would.

use std::time::Duration;

use anyhow::{Context as _, Result};
use reqwest::Method;
use yapp_domain::MessageId;
use yapp_protocol::apps::{
    AppDto, Approval, InstallAppRequest, InstallAppResponse, ListInstallationsResponse,
};
use yapp_protocol::http::HistoryResponse;
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::official::OfficialAppsResponse;

use crate::api::Api;
use crate::seed::{channel_named, community, password};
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

/// Let the installed app `app` into `channel`, use its `command` there as the owner, and
/// return what it posted. The bot may still be connecting, and what it doesn't hear is
/// lost, so it's asked a few times.
pub async fn use_command(
    server: &str,
    story: &Story,
    app: &str,
    channel: &str,
    command: &str,
    text: &str,
) -> Result<String> {
    let owner = &story.owner().name;
    let owner = Api::new(server)?.login(owner, &password(owner)).await?;
    let community = community(&owner, story).await?;
    let community = community.context("the lab isn't seeded")?.id.to_string();
    let path = ["v1", "workspaces", &community, "apps"];
    let installed: ListInstallationsResponse = owner.get(&path).await?;
    let mut installed = installed.installations.into_iter();
    let installed = installed.find(|i| i.manifest["id"] == app);
    let installed = installed.with_context(|| format!("{app} isn't installed"))?;

    let channel = channel_named(&owner, story, channel).await?.to_string();
    let bot = installed.bot.id;
    let path = ["v1", "channels", &channel, "members", &bot.to_string()];
    owner.set(&path).await?;
    let ask = InteractRequest::Command {
        installation_id: installed.id,
        name: command.to_owned(),
        text: text.to_owned(),
        options: Vec::new(),
        utc_offset_minutes: 0,
    };
    let newest = async || -> Result<Option<(MessageId, String)>> {
        let path = ["v1", "channels", &channel, "messages"];
        let page: HistoryResponse = owner.get(&path).await?;
        let mut messages = page.messages.into_iter().rev();
        let said = messages.find(|m| m.author.id == bot);
        Ok(said.map(|m| (m.id, m.body)))
    };
    let before = newest().await?.map(|(id, _)| id);
    let path = ["v1", "channels", &channel, "interactions"];
    for _ in 0..5 {
        owner.send(Method::POST, &path, Some(&ask)).await?;
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Some((id, body)) = newest().await?
                && Some(id) != before
            {
                return Ok(body);
            }
        }
    }
    anyhow::bail!("{app} said nothing to /{command} {text}")
}

/// Install `app` with what its latest version asks for.
pub(crate) fn as_asked(app: &AppDto) -> Result<InstallAppRequest> {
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
