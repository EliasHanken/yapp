//! A community's bots, added and used the way its owner would.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, Result};
use reqwest::Method;
use time::Date;
use time::macros::date;
use yapp_domain::MessageId;
use yapp_protocol::apps::{
    AppDto, Approval, InstallAppRequest, InstallAppResponse, InstallationDto,
    ListInstallationsResponse,
};
use yapp_protocol::http::{HistoryResponse, MessageDto};
use yapp_protocol::interactions::{ComponentDto, InteractRequest};
use yapp_protocol::lines::Sheet;
use yapp_protocol::live_lines::OpenLinesRequest;
use yapp_protocol::official::OfficialAppsResponse;
use yapp_protocol::panels::{AddPanelRequest, PanelAnswer, PanelDto, PanelState, PanelsResponse};
use yapp_protocol::widgets::WidgetNode;

use crate::api::{Api, Session};
use crate::seed::{channel_named, community, password, proof};
use crate::story::Story;

/// How long the bots' process has to say it's there.
const PATIENCE: u32 = 40;

/// Add every official bot this server carries, or those whose ids are in `only` if it names
/// any, unless one is there already. Returns their names.
pub async fn add_official(server: &str, story: &Story, only: &[String]) -> Result<Vec<String>> {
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
    let wanted =
        |app: &&AppDto| only.is_empty() || only.iter().any(|id| app.manifest["id"] == **id);
    for app in official.apps.iter().filter(wanted) {
        let path = ["v1", "workspaces", &community, "apps"];
        let _: InstallAppResponse = (owner
            .post(&path, &as_asked(app, &story.owner().name)?)
            .await)
            .with_context(|| format!("adding {}", app.manifest["name"]))?;
        names.push(app.manifest["name"].as_str().unwrap_or_default().to_owned());
    }
    anyhow::ensure!(!names.is_empty(), "the server carries none of {only:?}");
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
    let newest = async || -> Result<Option<(MessageId, String)>> {
        let path = ["v1", "channels", &channel, "messages"];
        let page: HistoryResponse = owner.get(&path).await?;
        let mut messages = page.messages.into_iter().rev();
        let said = messages.find(|m| m.author.id == bot);
        Ok(said.map(|m| (m.id, m.body)))
    };
    let before = newest().await?.map(|(id, _)| id);
    for _ in 0..5 {
        self::command(&owner, &installed, &channel, command, text).await?;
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
/// Into a private channel the app is let in first.
pub async fn add_panels(
    server: &str,
    story: &Story,
    app: &str,
    channel: &str,
) -> Result<Vec<String>> {
    let (owner, community) = at_home(server, story).await?;
    let installed = installation(&owner, &community, app).await?;
    let private = story.channel(channel).is_some_and(|c| c.only.is_some());
    let channel = channel_named(&owner, story, channel).await?.to_string();
    if private {
        let bot = installed.bot.id.to_string();
        owner
            .set(&["v1", "channels", &channel, "members", &bot])
            .await?;
    }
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

/// As the owner, let everyone who reads `channel` follow the logs on the panels that the
/// installed app `app` has there: those whose lines come live. Returns their names. The bot may
/// still be starting, so its first page is waited for.
pub async fn open_logs(
    server: &str,
    story: &Story,
    app: &str,
    channel: &str,
) -> Result<Vec<String>> {
    let (owner, community) = at_home(server, story).await?;
    let installed = installation(&owner, &community, app).await?;
    let channel = channel_named(&owner, story, channel).await?.to_string();
    let path = ["v1", "channels", &channel, "panels"];
    let there: PanelsResponse = owner.get(&path).await?;
    let its = there.panels.into_iter();
    let its = its.filter(|panel| panel.installation_id == installed.id);
    let id = installed.id.to_string();
    let mut names = Vec::new();
    for panel in its {
        let at = [&path[..], &[&id, &panel.panel_id]].concat();
        for sheet in live_sheets(&owner, &at).await? {
            if !panel.open_sheets.contains(&sheet.id) {
                let path = [&at[..], &["lines", &sheet.id]].concat();
                let everyone = OpenLinesRequest { everyone: true };
                (owner.put(&path, &everyone).await)
                    .with_context(|| format!("opening {}", sheet.title))?;
            }
            names.push(sheet.title);
        }
    }
    anyhow::ensure!(!names.is_empty(), "{app} has no logs to follow there");
    Ok(names)
}

/// Those on the page at `path`, once the bot sent one with some.
async fn live_sheets(reader: &Session, path: &[&str]) -> Result<Vec<Sheet>> {
    for _ in 0..PATIENCE {
        let page: serde_json::Value = reader.get(path).await?;
        // Before the first one there's none.
        if let Ok(PanelAnswer::Page { content, .. }) = serde_json::from_value(page) {
            let sheets = content.into_iter().filter_map(|block| match block {
                WidgetNode::Lines { sheets } => Some(sheets),
                _ => None,
            });
            let live: Vec<Sheet> = sheets.flatten().filter(|sheet| sheet.live).collect();
            if !live.is_empty() {
                return Ok(live);
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(Vec::new())
}

/// The day before Lantern's first word (examples/lantern/rules.js).
const LANTERN_STARTS: Date = date!(2026 - 12 - 24);
/// Who asked for a duel, who took it, and the columns they played. Whoever takes it begins, and
/// wins each of these.
type Duel = (&'static str, &'static str, &'static [usize]);

/// What some people of a place play before anybody looks.
#[derive(Debug)]
pub struct Evening {
    /// The name of their story.
    story: &'static str,
    /// Where, which is also where Scores is.
    pub channel: &'static str,
    /// Two at a time.
    duels: &'static [[Duel; 2]],
    /// How today's Lantern went, best last.
    results: &'static [(&'static str, &'static str)],
}

static EVENINGS: [Evening; 2] = [
    Evening {
        story: "club",
        channel: "mossgate",
        duels: &[
            [
                ("pavel", "rosa", &[2, 3, 2, 3, 2, 4, 2]),
                ("wren", "tamsin", &[4, 1, 4, 1, 4, 2, 4]),
            ],
            [
                ("silas", "kofi", &[0, 1, 0, 1, 0, 3, 0]),
                ("kofi", "rosa", &[3, 3, 2, 2, 1, 1, 0]),
            ],
        ],
        results: &[("pavel", "5/6"), ("kofi", "4/6"), ("rosa", "3/6")],
    },
    Evening {
        story: "arcade",
        channel: "games",
        duels: &[
            [
                ("nell", "yuki", &[3, 0, 3, 0, 3, 1, 3]),
                ("imran", "dario", &[2, 4, 2, 4, 2, 0, 2]),
            ],
            [
                ("otis", "nell", &[0, 2, 0, 2, 0, 3, 0]),
                ("dario", "yuki", &[1, 1, 2, 2, 3, 3, 4]),
            ],
        ],
        results: &[
            ("imran", "X/6"),
            ("otis", "5/6"),
            ("yuki", "4/6"),
            ("dario", "2/6"),
        ],
    },
];

impl Evening {
    /// The one in the story of this name.
    pub fn of(story: &str) -> Result<&'static Evening> {
        let evening = EVENINGS.iter().find(|evening| evening.story == story);
        evening.with_context(|| format!("nobody plays in {story}"))
    }
}

/// Have some of the place's people play in `evening`'s channel, so Scores has a ladder at the
/// first look: a few duels, and today's Lantern. Returns how many games that was.
pub async fn play_games(
    server: &str,
    story: &Story,
    evening: &Evening,
    today: Date,
) -> Result<usize> {
    let (owner, community) = at_home(server, story).await?;
    let night = installation(&owner, &community, "yapp.game-night").await?;
    let channel = channel_named(&owner, story, evening.channel)
        .await?
        .to_string();
    // What a bot doesn't hear is lost: once Scores has a page, it listens.
    let app = night.id.to_string();
    let scores = ["v1", "channels", &channel, "panels", &app, "scores"];
    let mut listens = false;
    for _ in 0..PATIENCE {
        let page = owner.send(Method::GET, &scores, None::<&()>).await?;
        listens = page.text().await?.contains("\"heading\"");
        if listens {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    anyhow::ensure!(listens, "Game night has no Scores to show");

    let api = Api::new(server)?;
    let mut players = HashMap::new();
    let names = evening
        .duels
        .iter()
        .flatten()
        .flat_map(|(host, winner, _)| [*host, *winner]);
    for name in names.chain(evening.results.iter().map(|(who, _)| *who)) {
        if !players.contains_key(name) {
            players.insert(name, api.login(name, &password(name)).await?);
        }
    }
    let table = Table { night, channel };
    for [one, two] in evening.duels {
        let first = table.open(&players[one.0], None).await?;
        let second = table.open(&players[two.0], Some(first)).await?;
        tokio::try_join!(
            table.play(first, [&players[one.1], &players[one.0]], one.2),
            table.play(second, [&players[two.1], &players[two.0]], two.2),
        )?;
    }
    let number = (today - LANTERN_STARTS).whole_days();
    for (who, score) in evening.results {
        let line = format!("Lantern {number} {score}");
        command(&players[who], &table.night, &table.channel, "daily", &line).await?;
        // One post a second is a bot's limit in a channel.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(evening.duels.as_flattened().len() + evening.results.len())
}

/// Where duels are played.
struct Table {
    night: InstallationDto,
    channel: String,
}

impl Table {
    async fn messages(&self, reader: &Session) -> Result<Vec<MessageDto>> {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let path = ["v1", "channels", &self.channel, "messages"];
        let page: HistoryResponse = reader.get(&path).await?;
        Ok(page.messages)
    }

    /// `host` asks for a duel: the message that asks somebody to take it, which isn't `other`.
    async fn open(&self, host: &Session, other: Option<MessageId>) -> Result<MessageId> {
        command(host, &self.night, &self.channel, "duel", "").await?;
        for _ in 0..PATIENCE {
            let open =
                |m: &MessageDto| Some(m.id) != other && buttons(m).any(|b| b.starts_with("join"));
            let messages = self.messages(host).await?;
            if let Some(asks) = messages.iter().rev().find(|m| open(m)) {
                return Ok(asks.id);
            }
        }
        anyhow::bail!("nobody was asked for a duel")
    }

    /// The first of `players` takes the duel, and they play `columns` in turn. A button can
    /// be pressed once the message has it, so each waits for the board to show their turn.
    async fn play(&self, duel: MessageId, players: [&Session; 2], columns: &[usize]) -> Result<()> {
        let taken = std::iter::once((0, "join".to_owned()));
        let moves = columns.iter().enumerate();
        let moves = moves.map(|(turn, column)| (turn % 2, format!("drop:{turn}-{column}")));
        for (who, custom_id) in taken.chain(moves) {
            self.press(duel, players[who], custom_id).await?;
        }
        Ok(())
    }

    /// The bot may only change its messages so many times a minute, so a turn can take long.
    async fn press(&self, duel: MessageId, who: &Session, custom_id: String) -> Result<()> {
        for _ in 0..PATIENCE * 6 {
            let messages = self.messages(who).await?;
            let board = messages.iter().find(|m| m.id == duel);
            if board.is_some_and(|m| buttons(m).any(|b| b == custom_id)) {
                let press = InteractRequest::Button {
                    message_id: duel,
                    custom_id,
                };
                let path = ["v1", "channels", &self.channel, "interactions"];
                return who.send(Method::POST, &path, Some(&press)).await.map(drop);
            }
        }
        anyhow::bail!("the duel has no button {custom_id}")
    }
}

/// What the message's buttons are called.
fn buttons(message: &MessageDto) -> impl Iterator<Item = &str> {
    message.components.iter().filter_map(|c| match c {
        ComponentDto::Button(button) => Some(button.custom_id.as_str()),
        _ => None,
    })
}

/// `who` uses a command of an app in a channel.
pub async fn command(
    who: &Session,
    app: &InstallationDto,
    channel: &str,
    name: &str,
    text: &str,
) -> Result<()> {
    let ask = InteractRequest::Command {
        installation_id: app.id,
        name: name.to_owned(),
        text: text.to_owned(),
        options: Vec::new(),
        utc_offset_minutes: 0,
    };
    let path = ["v1", "channels", channel, "interactions"];
    who.send(Method::POST, &path, Some(&ask)).await.map(drop)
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
        let mut there = false;
        for wait in 0..PATIENCE {
            if wait % 20 == 0 {
                command(&me, &desk, &channel, "request", what).await?;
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

pub async fn installation(owner: &Session, community: &str, app: &str) -> Result<InstallationDto> {
    let path = ["v1", "workspaces", community, "apps"];
    let installed: ListInstallationsResponse = owner.get(&path).await?;
    let mut installed = installed.installations.into_iter();
    let installed = installed.find(|i| i.manifest["id"] == app);
    installed.with_context(|| format!("{app} isn't installed"))
}

/// Install `app` with what its latest version asks for, as `who`.
pub fn as_asked(app: &AppDto, who: &str) -> Result<InstallAppRequest> {
    let version = app.manifest["version"].as_str();
    let scopes = app.manifest["scopes"].as_array();
    Ok(InstallAppRequest {
        app_id: app.id,
        approval: Approval {
            version: version.context("a manifest without a version")?.to_owned(),
            scopes: (scopes.context("a manifest without scopes")?.iter())
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect(),
            actions: match &app.manifest["actions"] {
                serde_json::Value::Null => Vec::new(),
                actions => serde_json::from_value(actions.clone())?,
            },
        },
        proof: Some(proof(who)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_plays_lives_there() {
        for evening in &EVENINGS {
            let story = Story::called(evening.story).unwrap();
            let channel = story.channel(evening.channel).unwrap();
            let lives = |who: &str| {
                let there = story.people.iter().any(|p| p.name == who);
                assert!(there && story.reads(who, channel), "{who}");
                assert_ne!(who, story.owner().name, "that's who looks");
            };
            for [one, two] in evening.duels {
                [one.0, one.1, two.0, two.1].into_iter().for_each(lives);
            }
            evening.results.iter().for_each(|(who, _)| lives(who));
        }
        assert!(Evening::of("workplace").is_err());
    }
}
