//! Made-up panels for a throwaway server (`scripts/sandbox.sh panels`), to look at them in
//! the app: a channel with good pages, one with lines on them, one with a log that comes live, one with a panel in each state
//! that has none, and a private one to add some to, whose bots can't see it yet.
//! [`bot`] answers the presses on Game night's; nothing runs behind the others.

pub mod bot;
mod lines;
mod live;
mod moving;

use anyhow::{Context as _, Result, ensure};
use reqwest::Method;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime, Weekday};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, InstallationId, UserId};
use yapp_protocol::apps::{
    InstallAppRequest, InstallAppResponse, ManifestUpload, RegisterAppResponse,
};
use yapp_protocol::http::{
    CreateChannelRequest, CreateChannelResponse, ListMembersResponse, ListWorkspacesResponse,
    WorkspaceDto,
};
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::panels::{
    AddPanelRequest, PanelDto, PanelRow, PanelState, PanelsResponse, RowButton, RowIcon, RowTone,
    SetPanelRequest,
};
use yapp_protocol::widgets::WidgetNode;

use crate::api::{Api, Session};
use crate::bots::as_asked;
use crate::seed::password;

pub use lines::LINES;
pub use live::LIVE;

/// The channel with pages to look at.
pub const GOOD: &str = "panels";
/// The channel whose panels have none.
pub const STATES: &str = "panels-without-a-page";
/// The channel with pages where something goes on by itself.
pub const MOVING: &str = "panels-that-move";
/// The private channel no bot is in.
pub const PRIVATE: &str = "panels-to-add";

/// A page's id in its app's manifest, and its name.
type Panel = (&'static str, &'static str);

const GAME: [Panel; 4] = [
    ("scores", "Scores"),
    ("thursday", "Thursday"),
    ("ladder", "Ladder"),
    (live::PANEL, "Server"),
];
const GAME_ID: &str = "game-night";
/// What else Game night's manifest has: a command.
const GAME_ASK: &str = "[[commands]]\nname = \"referee\"\ndescription = \"Ask the referee\"\n";
const MILL: [Panel; 3] = [
    ("machines", "Machines"),
    ("printers", "Printers"),
    ("greenhouse", "Greenhouse"),
];
const EMPTY: [Panel; 4] = [
    ("nothing", "Nothing sent"),
    ("empty", "Empty"),
    ("newer", "From a newer YAPP"),
    ("broken", "Can't load"),
];
const STOPPED: [Panel; 1] = [("stopped", "Stopped")];

/// `owner`, signed in, and their workspace called `place`.
async fn sign_in(api: &Api, owner: &str, place: &str) -> Result<(Session, WorkspaceDto)> {
    let owner = api.login(owner, &password(owner)).await?;
    let all: ListWorkspacesResponse = owner.get(&["v1", "workspaces"]).await?;
    let mut all = all.workspaces.into_iter();
    let place = all
        .find(|w| w.name == place)
        .with_context(|| format!("no workspace {place:?}"))?;
    Ok((owner, place))
}

/// The people in `place`: its `owner` first.
async fn people(owner: &Session, place: &WorkspaceDto) -> Result<Vec<UserId>> {
    let path = ["v1", "workspaces", &place.id.to_string(), "members"];
    let all: ListMembersResponse = owner.get(&path).await?;
    let others = all.members.into_iter().map(|m| m.user);
    let others = others.filter(|u| !u.bot && u.id != owner.user);
    Ok(std::iter::once(owner.user)
        .chain(others.map(|u| u.id))
        .collect())
}

/// Fill the workspace called `place`, whose owner is `owner`. False when it's done already.
pub async fn seed(server: &str, db: &PgPool, owner: &str, place: &str) -> Result<bool> {
    let api = Api::new(server)?;
    let name = owner.to_owned();
    let (owner, place) = sign_in(&api, owner, place).await?;
    if place.channels.iter().any(|c| c.name == STATES) {
        return Ok(false);
    }
    let fill = Fill {
        api,
        owner,
        name,
        place,
    };
    fill.channel(PRIVATE, ChannelKind::Private).await?;
    fill.good_ones().await?;
    fill.with_lines().await?;
    fill.those_without(db).await?;
    Ok(true)
}

/// Take the panel called `title` out of the channel of good ones, as someone with the app
/// open sees it go.
pub async fn take_out(server: &str, owner: &str, place: &str, title: &str) -> Result<()> {
    let (owner, place) = sign_in(&Api::new(server)?, owner, place).await?;
    let channel = place.channels.iter().find(|c| c.name == GOOD);
    let channel = channel.context("no panels here yet")?.id.to_string();
    let path = ["v1", "channels", &channel, "panels"];
    let there: PanelsResponse = owner.get(&path).await?;
    let panel = there.panels.iter().find(|p| p.title == title);
    let panel = panel.with_context(|| format!("no panel {title:?} in #{GOOD}"))?;
    let app = panel.installation_id.to_string();
    let path = ["v1", "channels", &channel, "panels", &app, &panel.panel_id];
    owner.send(Method::DELETE, &path, None::<&()>).await?;
    Ok(())
}

struct Fill {
    api: Api,
    owner: Session,
    /// Whose session that is.
    name: String,
    place: WorkspaceDto,
}

/// An app in the workspace, and its bot.
struct App {
    id: InstallationId,
    bot: Session,
}

impl Fill {
    async fn good_ones(&self) -> Result<()> {
        let now = OffsetDateTime::now_utc();
        let people = people(&self.owner, &self.place).await?;
        let channel = self.channel(GOOD, ChannelKind::Public).await?;
        let game = self.app(GAME_ID, "Game night", &GAME).await?;
        let mill = self.app("old-mill", "Old mill", &MILL).await?;
        self.add(channel, &game, "scores", Some(scores(&people)))
            .await?;
        self.add(
            channel,
            &game,
            "thursday",
            Some(Thursday::new(&people, now).page()),
        )
        .await?;
        self.add(channel, &mill, "machines", Some(machines(now)))
            .await?;
        self.add(channel, &game, "ladder", Some(Ladder::new(&people).page()))
            .await?;
        let live = self.channel(LIVE, ChannelKind::Public).await?;
        self.add(live, &game, live::PANEL, Some(live::page()))
            .await?;
        let moving = self.channel(MOVING, ChannelKind::Public).await?;
        self.add(moving, &mill, "printers", Some(moving::printers(now)))
            .await?;
        self.add(moving, &mill, "greenhouse", Some(moving::greenhouse(now)))
            .await
    }

    async fn those_without(&self, db: &PgPool) -> Result<()> {
        let channel = self.channel(STATES, ChannelKind::Public).await?;
        let app = self.app("team-sheet", "Team sheet", &EMPTY).await?;
        self.add(channel, &app, "nothing", None).await?;
        self.add(channel, &app, "empty", Some(vec![])).await?;
        let page = vec![text("This part any YAPP can show.")];
        self.add(channel, &app, "newer", Some(page.clone())).await?;
        self.add(channel, &app, "broken", Some(page.clone()))
            .await?;
        // What the API rightly refuses: a part nobody knows, and a page that is none.
        let newer = r#"[{"type":"text","text":"This part any YAPP can show."},
            {"type":"hologram"},{"type":"hologram"},
            {"type":"text","text":"And this one."}]"#;
        for (panel, content) in [("newer", newer), ("broken", r#"{"no":"page"}"#)] {
            let done = sqlx::query(
                "UPDATE app_panels SET content = $3::jsonb \
                 WHERE installation_id = $1 AND panel_id = $2",
            )
            .bind(app.id.as_uuid())
            .bind(panel)
            .bind(content)
            .execute(db)
            .await?;
            ensure!(
                done.rows_affected() == 1,
                "no panel {panel} in this database"
            );
        }
        let stopped = self.app("old-lamp", "Old lamp", &STOPPED).await?;
        self.add(channel, &stopped, "stopped", Some(page)).await?;
        let path = ["v1", "installations", &stopped.id.to_string(), "disable"];
        self.owner
            .send(Method::POST, &path, None::<&()>)
            .await
            .map(drop)
    }

    async fn channel(&self, name: &str, kind: ChannelKind) -> Result<ChannelId> {
        let req = CreateChannelRequest {
            name: name.to_owned(),
            kind,
            medium: ChannelMedium::Text,
        };
        let path = ["v1", "workspaces", &self.place.id.to_string(), "channels"];
        let made: CreateChannelResponse = self.owner.post(&path, &req).await?;
        Ok(made.channel.id)
    }

    /// Register the app `id` with these panels, and add it.
    async fn app(&self, id: &str, name: &str, panels: &[Panel]) -> Result<App> {
        let panels = panels.iter().map(|(id, title)| {
            format!("[[widgets]]\nid = {id:?}\nslot = \"channel.panel\"\ntitle = {title:?}\n")
        });
        let (scope, commands) = match id {
            GAME_ID => (", \"commands\"", GAME_ASK),
            _ => ("", ""),
        };
        let manifest = format!(
            "manifest = 1\nid = \"com.example.{id}\"\nname = {name:?}\nversion = \"1.0.0\"\n\
             host_api = \"^1\"\nscopes = [\"widgets\", \"messages:write\"{scope}]\n{commands}{}",
            panels.collect::<String>()
        );
        let upload = ManifestUpload { manifest };
        let made: RegisterAppResponse = self.owner.post(&["v1", "apps"], &upload).await?;
        let path = ["v1", "workspaces", &self.place.id.to_string(), "apps"];
        let ask: InstallAppRequest = as_asked(&made.app, &self.name)?;
        let added: InstallAppResponse = self.owner.post(&path, &ask).await?;
        Ok(App {
            id: added.installation.id,
            bot: self.api.as_bot(added.installation.bot.id, added.token),
        })
    }

    /// Put `panel` of `app` in `channel` for everyone, showing `page` if there's one.
    async fn add(
        &self,
        channel: ChannelId,
        app: &App,
        panel: &str,
        page: Option<Vec<WidgetNode>>,
    ) -> Result<()> {
        let channel = channel.to_string();
        let ask = AddPanelRequest {
            installation_id: app.id,
            panel_id: panel.to_owned(),
            state: PanelState::Shown,
        };
        let path = ["v1", "channels", &channel, "panels"];
        let _: PanelDto = (self.owner.post(&path, &ask).await)
            .with_context(|| format!("adding the panel {panel}"))?;
        match page {
            Some(page) => set_page(&app.bot, &channel, panel, page).await,
            None => Ok(()),
        }
    }
}

/// `bot`'s `panel` in `channel` shows `content` now.
async fn set_page(
    bot: &Session,
    channel: &str,
    panel: &str,
    content: Vec<WidgetNode>,
) -> Result<()> {
    let page = SetPanelRequest {
        content,
        fresh_for: None,
    };
    let path = ["v1", "bot", "channels", channel, "panels", panel];
    bot.put(&path, &page).await
}

fn text(text: &str) -> WidgetNode {
    WidgetNode::text(text)
}

fn heading(text: &str) -> WidgetNode {
    WidgetNode::Heading { text: text.into() }
}

fn button(custom_id: &str, label: &str, style: ButtonStyle) -> WidgetNode {
    WidgetNode::Button {
        custom_id: custom_id.into(),
        label: label.into(),
        style,
    }
}

fn scores(people: &[UserId]) -> Vec<WidgetNode> {
    let mut rows = Vec::new();
    for (i, (person, won)) in people.iter().zip([14, 11, 9, 6, 2]).enumerate() {
        rows.push(PanelRow {
            lead: Some((i + 1).to_string()),
            person: Some(*person),
            value: Some(won.to_string()),
            value_note: Some("won".into()),
            bar: Some(won * 7),
            ..PanelRow::new(format!("p{i}"))
        });
    }
    rows.push(PanelRow {
        lead: Some((rows.len() + 1).to_string()),
        icon: Some(RowIcon::People),
        title: Some("The visitors".into()),
        note: Some("They come on Thursdays".into()),
        value: Some("1".into()),
        value_note: Some("won".into()),
        bar: Some(7),
        ..PanelRow::new("visitors")
    });
    vec![
        heading("This month"),
        WidgetNode::Rows { rows },
        text("Whoever has the most on the last day chooses the next game."),
        button("again", "Play again", ButtonStyle::Primary),
        button("rules", "The rules", ButtonStyle::Secondary),
        button("referee", "Ask the referee", ButtonStyle::Secondary),
    ]
}

/// Who comes on Thursday, and what they bring.
struct Thursday {
    start: OffsetDateTime,
    coming: Vec<UserId>,
    /// By row.
    bringing: [Vec<UserId>; 2],
}

impl Thursday {
    /// What there is to bring: a row's id, picture, title and note.
    const NEEDS: [(&str, RowIcon, &str, &str); 2] = [
        ("snacks", RowIcon::Food, "Snacks", "For six"),
        (
            "speaker",
            RowIcon::Music,
            "A speaker",
            "The small one is fine",
        ),
    ];

    /// Everyone comes, and the first brings the speaker.
    fn new(people: &[UserId], now: OffsetDateTime) -> Self {
        let speaker = people.first().copied().into_iter().collect();
        Thursday {
            start: next_thursday(now),
            coming: people.to_vec(),
            bringing: [vec![], speaker],
        }
    }

    fn page(&self) -> Vec<WidgetNode> {
        let needs = Self::NEEDS.iter().zip(&self.bringing);
        let rows = needs.map(|((id, icon, title, note), on)| PanelRow {
            icon: Some(*icon),
            title: Some((*title).into()),
            note: Some((*note).into()),
            button: Some(RowButton {
                on: on.clone(),
                ..RowButton::new("bring", "I'll bring it")
            }),
            ..PanelRow::new(*id)
        });
        vec![
            WidgetNode::Time {
                label: Some("We start".into()),
                at: self.start,
            },
            WidgetNode::People {
                label: Some("Who's in".into()),
                ids: self.coming.clone(),
            },
            // On a row, so that whoever comes sees theirs checked.
            WidgetNode::Rows {
                rows: vec![PanelRow {
                    icon: Some(RowIcon::Calendar),
                    title: Some("Are you coming?".into()),
                    button: Some(RowButton {
                        on: self.coming.clone(),
                        ..RowButton::new("in", "I'm in")
                    }),
                    ..PanelRow::new("coming")
                }],
            },
            heading("What we need"),
            WidgetNode::Rows {
                rows: rows.collect(),
            },
        ]
    }

    /// `who` pressed "I'm in": they come, or not any more.
    fn comes(&mut self, who: UserId) {
        turn(&mut self.coming, who);
    }

    /// `who` pressed the button on `row`: it's theirs, or not any more.
    fn brings(&mut self, who: UserId, row: &str) {
        if let Some(at) = Self::NEEDS.iter().position(|(id, ..)| *id == row) {
            turn(&mut self.bringing[at], who);
        }
    }
}

/// `who` is among `them`, or not any more.
fn turn(them: &mut Vec<UserId>, who: UserId) {
    match them.iter().position(|id| *id == who) {
        Some(at) => drop(them.remove(at)),
        None => them.push(who),
    }
}

/// At seven in the evening.
fn next_thursday(now: OffsetDateTime) -> OffsetDateTime {
    let at_seven = |day: OffsetDateTime| day.replace_time(time::macros::time!(19:00));
    let days = (0..=7).map(|days| at_seven(now + Duration::days(days)));
    let mut thursdays = days.filter(|day| day.weekday() == Weekday::Thursday && *day > now);
    thursdays.next().expect("one within a week")
}

/// Fifty places that change, some of them with names as long as a row takes.
struct Ladder {
    /// First to last: a row's id, which stays its own, and who it's about, if it's a person.
    places: Vec<(usize, Option<UserId>)>,
    /// How often it was mixed.
    mixed: usize,
}

impl Ladder {
    const PLACES: usize = 50;
    const NAMES: [&str; 5] = [
        "The otters",
        "Two left feet",
        "Everyone who came by train and stayed for the whole evening, rain or not",
        "North side",
        "Bo's cousins",
    ];

    /// The `people` are spread over it.
    fn new(people: &[UserId]) -> Self {
        let person = |i: usize| (i % 7 == 2).then(|| people.get(i / 7).copied()).flatten();
        Ladder {
            places: (0..Self::PLACES).map(|i| (i, person(i))).collect(),
            mixed: 0,
        }
    }

    fn page(&self) -> Vec<WidgetNode> {
        let rows = self.places.iter().enumerate().map(|(at, (id, person))| {
            let name = Self::NAMES[id % Self::NAMES.len()];
            let left = Self::PLACES - at;
            PanelRow {
                lead: Some((at + 1).to_string()),
                person: *person,
                icon: (id % 3 == 0).then_some(RowIcon::Trophy),
                title: person.is_none().then(|| format!("{name} {id}")),
                note: (id % 5 == 2).then(|| {
                    "They won the last three in a row, and say it has nothing to do with the new shoes"
                        .to_owned()
                }),
                value: Some((left * 137).to_string()),
                bar: Some((left * 2) as u8),
                button: Some(RowButton::new("up", "Up one")),
                ..PanelRow::new(id.to_string())
            }
        });
        vec![
            text(
                "Fifty places. They move when you mix them, and by themselves for a while after Play.",
            ),
            button("mix", "Mix them", ButtonStyle::Secondary),
            button("play", "Play", ButtonStyle::Primary),
            WidgetNode::Rows {
                rows: rows.collect(),
            },
        ]
    }

    /// A handful change places, near and far.
    fn mix(&mut self) {
        self.mixed += 1;
        for i in 0..5 {
            let from = (self.mixed * 17 + i * 11) % Self::PLACES;
            let to = (self.mixed * 5 + i * 3) % Self::PLACES;
            let place = self.places.remove(from);
            self.places.insert(to, place);
        }
    }

    /// The one with this row goes past the one above it.
    fn up(&mut self, row: &str) {
        let at = self.places.iter().position(|(id, _)| id.to_string() == row);
        if let Some(at) = at.filter(|at| *at > 0) {
            self.places.swap(at, at - 1);
        }
    }
}

fn machines(now: OffsetDateTime) -> Vec<WidgetNode> {
    let row = |id: &str, title: &str, tone, value: &str| PanelRow {
        icon: Some(RowIcon::Computer),
        title: Some(title.into()),
        tone: Some(tone),
        value: Some(value.into()),
        ..PanelRow::new(id)
    };
    let restart = || Some(RowButton::new("restart", "Restart"));
    let rows = vec![
        PanelRow {
            note: Some("3.6 of 4 GB memory".into()),
            bar: Some(90),
            button: restart(),
            ..row("web", "Website", RowTone::Good, "Up")
        },
        PanelRow {
            note: Some("Stopped answering".into()),
            at: Some(now - Duration::minutes(25)),
            button: restart(),
            ..row("game", "Game server", RowTone::Bad, "Down")
        },
        PanelRow {
            note: Some("Almost full".into()),
            bar: Some(96),
            ..row("files", "File store", RowTone::Warning, "96 %")
        },
        row("backup", "Backup", RowTone::Busy, "Running"),
        row("old", "The old one", RowTone::Off, "Off"),
        row("lab", "In the shed", RowTone::Unsure, "No answer"),
    ];
    vec![
        text("Two of six need a look."),
        WidgetNode::Rows { rows },
        WidgetNode::Divider,
        button("check", "Check all now", ButtonStyle::Secondary),
        button("stop", "Stop everything", ButtonStyle::Danger),
    ]
}
