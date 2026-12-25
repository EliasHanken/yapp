//! A community's bots, added and used the way its owner would.

use std::time::Duration;

use anyhow::{Context as _, Result};
use reqwest::Method;
use yapp_domain::MessageId;
use yapp_protocol::apps::{
    AppDto, Approval, InstallAppRequest, InstallAppResponse, InstallationDto,
    ListInstallationsResponse,
};
use yapp_protocol::http::HistoryResponse;
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::official::OfficialAppsResponse;
use yapp_protocol::panels::{AddPanelRequest, PanelDto, PanelState};

use crate::api::{Api, Session};
use crate::seed::{channel_named, community, password};
use crate::story::Story;

/// How long the bots' process has to say it's there.
const PATIENCE: u32 = 40;

/// Add every official bot this server carries, unless one is there already. Returns their
/// names.
pub async fn add_official(server: &str, story: &Story) -> Result<Vec<String>> {
    let (owner, community) = at_home(server, story).await?;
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
    let (owner, community) = at_home(server, story).await?;
    let installed = installation(&owner, &community, app).await?;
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

/// Put every panel of the installed app `app` in `channel`, for everyone. Returns their names.
pub async fn add_panels(
    server: &str,
    story: &Story,
    app: &str,
    channel: &str,
) -> Result<Vec<String>> {
    let (owner, community) = at_home(server, story).await?;
    let installed = installation(&owner, &community, app).await?;
    let channel = channel_named(&owner, story, channel).await?.to_string();
    let widgets = installed.manifest["widgets"].as_array();
    let panels = widgets.into_iter().flatten();
    let mut names = Vec::new();
    for panel in panels.filter(|w| w["slot"] == "channel.panel") {
        let id = panel["id"].as_str().context("a panel without an id")?;
        let ask = AddPanelRequest {
            installation_id: installed.id,
            panel_id: id.to_owned(),
            state: PanelState::Shown,
        };
        let path = ["v1", "channels", &channel, "panels"];
        let made: PanelDto =
            (owner.post(&path, &ask).await).with_context(|| format!("adding the panel {id}"))?;
        names.push(made.title);
    }
    anyhow::ensure!(!names.is_empty(), "{app} has no panels");
    Ok(names)
}

/// What some of the workplace's people need, the oldest first.
const REQUESTS: [(&str, &str); 4] = [
    ("wilma", "The lamp over my desk blinks when I count"),
    ("caspian", "A key for the shed, please"),
    ("yusuf", "Somewhere dry for twelve rolls of yellow cloth"),
    ("greta", "Whoever has the small hammer: the workshop"),
];

/// Have them ask the front desk (examples/front-desk) for it. Its bot may still be connecting,
/// so each is asked again until it's on the panel. Returns how many are.
pub async fn ask_the_front_desk(server: &str, story: &Story) -> Result<usize> {
    let api = Api::new(server)?;
    let (owner, community) = at_home(server, story).await?;
    let desk = installation(&owner, &community, "dev.yapp.front-desk").await?;
    let channel = channel_named(&owner, story, "front-desk").await?;
    let (app, channel) = (desk.id.to_string(), channel.to_string());
    let page = ["v1", "channels", &channel, "panels", &app, "requests"];
    for (who, what) in REQUESTS {
        let me = api.login(who, &password(who)).await?;
        let ask = InteractRequest::Command {
            installation_id: desk.id,
            name: "request".to_owned(),
            text: what.to_owned(),
            options: Vec::new(),
            utc_offset_minutes: 0,
        };
        let path = ["v1", "channels", &channel, "interactions"];
        let mut there = false;
        for wait in 0..PATIENCE {
            if wait % 20 == 0 {
                me.send(Method::POST, &path, Some(&ask)).await?;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            let shown = owner.send(Method::GET, &page, None::<&()>).await?;
            there = shown.text().await?.contains(what);
            if there {
                break;
            }
        }
        anyhow::ensure!(there, "the front desk didn't write down {what:?}");
    }
    Ok(REQUESTS.len())
}

/// The story's owner, signed in, and its community's id.
pub(crate) async fn at_home(server: &str, story: &Story) -> Result<(Session, String)> {
    let owner = &story.owner().name;
    let owner = Api::new(server)?.login(owner, &password(owner)).await?;
    let community = community(&owner, story).await?;
    let community = community.with_context(|| format!("{} isn't there", story.community.name))?;
    Ok((owner, community.id.to_string()))
}

pub(crate) async fn installation(
    owner: &Session,
    community: &str,
    app: &str,
) -> Result<InstallationDto> {
    let path = ["v1", "workspaces", community, "apps"];
    let installed: ListInstallationsResponse = owner.get(&path).await?;
    let mut installed = installed.installations.into_iter();
    let installed = installed.find(|i| i.manifest["id"] == app);
    installed.with_context(|| format!("{app} isn't installed"))
}

/// Install `app` with what its latest version asks for.
pub fn as_asked(app: &AppDto) -> Result<InstallAppRequest> {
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
