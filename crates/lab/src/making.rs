//! Panels as people make their own: YAPP makes the bot, a code links the folder whose program
//! `yapp-panel` runs (examples/panels), and whoever made it shows it to everyone. Then the
//! made-up people use it.

use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use reqwest::Method;
use yapp_domain::ChannelId;
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::making::{AppLinkDto, MadePanelResponse, MakePanelRequest};
use yapp_protocol::panels::{ChangePanelRequest, PanelDto, PanelState, PanelsResponse};

use crate::api::{Api, Session};
use crate::bots::at_home;
use crate::seed::{channel_named, password, proof};
use crate::story::{Press, Story};

/// How long a program has for its first page, and for each press before the next one.
const PATIENCE: Duration = Duration::from_secs(20);
const LOOK_AGAIN: Duration = Duration::from_millis(200);

/// The story's owner makes the panel `name` in `channel`, kept by a bot called `bot` or else as
/// the panel is. Returns the code for `yapp-panel run --link`, which is good for ten minutes.
pub async fn make_panel(
    server: &str,
    story: &Story,
    channel: &str,
    name: &str,
    bot: Option<String>,
) -> Result<String> {
    let (owner, _) = at_home(server, story).await?;
    let id = channel_named(&owner, story, channel).await?.to_string();
    let ask = MakePanelRequest {
        name: name.to_owned(),
        bot,
        writes: false,
        proof: Some(proof(&story.owner().name)),
    };
    let path = ["v1", "channels", &id, "panels", "make"];
    let made: MadePanelResponse = owner.post(&path, &ask).await?;
    Ok(made.link.code)
}

/// Once its program sent a page, show the panel `name` in `channel` to everyone, and have those
/// of the story press what they pressed on it. Returns how often that was: one that's shown
/// already was pressed then, and its buttons may have gone with that.
pub async fn show_panel(server: &str, story: &Story, channel: &str, name: &str) -> Result<usize> {
    let (owner, _) = at_home(server, story).await?;
    let id = channel_named(&owner, story, channel).await?;
    let path = ["v1", "channels", &id.to_string(), "panels"];
    let there: PanelsResponse = owner.get(&path).await?;
    let named = there.panels.into_iter().filter(|p| p.title == name);
    let named: Vec<PanelDto> = named.collect();
    ensure!(!named.is_empty(), "no panel {name} in #{channel}");

    // Two have the name when making one stopped halfway: the one whose program runs.
    let page = async {
        loop {
            for panel in &named {
                let path = [
                    "v1",
                    "installations",
                    &panel.installation_id.to_string(),
                    "link",
                ];
                let link: AppLinkDto = owner.get(&path).await?;
                if link.computer.is_some_and(|computer| computer.sent_a_page) {
                    return anyhow::Ok(panel.clone());
                }
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    };
    let page = tokio::time::timeout(PATIENCE, page).await;
    let panel = page.with_context(|| format!("{name} never sent a page"))??;
    if panel.state == PanelState::Shown {
        return Ok(0);
    }
    let app = panel.installation_id.to_string();
    let path = [
        "v1",
        "channels",
        &id.to_string(),
        "panels",
        &app,
        &panel.panel_id,
    ];
    let show = ChangePanelRequest {
        state: PanelState::Shown,
    };
    owner.send(Method::PATCH, &path, Some(&show)).await?;

    let api = Api::new(server)?;
    let mut pressed = 0;
    let about = story.presses.iter().filter(|p| p.channel == channel);
    for press in about.flat_map(|p| &p.who) {
        let who = api.login(&press.by, &password(&press.by)).await?;
        // Somebody left since: the others go on.
        if channel_named(&who, story, channel).await.is_ok() {
            use_button(&who, id, &panel, press).await?;
            pressed += 1;
        }
    }
    Ok(pressed)
}

/// Press it once it's there: a button may only come with the one before.
async fn use_button(
    who: &Session,
    channel: ChannelId,
    panel: &PanelDto,
    press: &Press,
) -> Result<()> {
    let ask = InteractRequest::WidgetButton {
        installation_id: panel.installation_id,
        widget_id: panel.panel_id.clone(),
        custom_id: press.button.clone(),
        row: press.row.clone(),
    };
    let path = ["v1", "channels", &channel.to_string(), "interactions"];
    let mut tries = PATIENCE.as_millis() / LOOK_AGAIN.as_millis();
    while let Err(why) = who.send(Method::POST, &path, Some(&ask)).await {
        tries -= 1;
        ensure!(tries > 0, "{}'s {:?}: {why:#}", press.by, press.button);
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    Ok(())
}
