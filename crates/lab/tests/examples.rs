//! The showcase's bots (examples/) on the real server, in the places they're made for: people
//! press what's on their panels, and the panels say what came of it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use reqwest::Method;
use sqlx::PgPool;
use time::macros::offset;
use yapp_bot::{Bot, BotToken, Client};
use yapp_domain::InstallationId;
use yapp_lab::api::{Api, Session};
use yapp_lab::bots::{add_panels, as_asked, ask_the_front_desk, command, installation};
use yapp_lab::seed::{channel_named, community, password, seed, words};
use yapp_lab::story::{Now, Story};
use yapp_protocol::apps::{InstallAppResponse, ManifestUpload, RegisterAppResponse};
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::panels::{PanelAnswer, PanelRow};
use yapp_protocol::widgets::WidgetNode;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::testing::server_pool;

/// A bot's page comes at most every two seconds, and a busy machine is slower.
const SOON: Duration = Duration::from_secs(30);

struct Place {
    _server: RunningServer,
    address: String,
    api: Api,
    story: Story,
}

/// One of the showcase's places, seeded.
async fn place(pool: &PgPool, story: &str) -> Place {
    // Shown only when a test fails.
    let _ = tracing_subscriber::fmt()
        .with_env_filter("yapp_bot=debug,yapp_server=warn")
        .with_test_writer()
        .try_init();
    let story = Story::called(story).unwrap();
    let owner = &story.owner().name;
    let hash = yapp_server::auth::hash_password(&password(owner)).unwrap();
    yapp_server::seed::insert_user(pool, owner, owner, &hash)
        .await
        .unwrap();
    let name = yapp_domain::Username::parse(owner).unwrap();
    let made = yapp_server::invites::set_instance_admin(pool, &name, true).await;
    assert!(made.unwrap());
    let config = Config {
        sends_per_user: (10_000, Duration::from_secs(10)),
        ..Config::default()
    };
    let state = AppState::with_config(server_pool(pool), config);
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let address = format!("http://{}", server.addr);
    seed(&address, pool, &story, Now::at(offset!(+1)))
        .await
        .unwrap();
    Place {
        _server: server,
        api: Api::new(&address).unwrap(),
        address,
        story,
    }
}

/// A bot's panel in a channel, as people meet it.
struct Shown<'a> {
    place: &'a Place,
    app: InstallationId,
    panel: &'static str,
    channel: String,
}

impl Place {
    async fn person(&self, name: &str) -> Session {
        self.api.login(name, &password(name)).await.unwrap()
    }

    /// Install the bot with this manifest, and answer its client.
    async fn install(&self, manifest: &str) -> (InstallationId, Client) {
        let owner = self.person(&self.story.owner().name).await;
        let upload = ManifestUpload {
            manifest: manifest.to_owned(),
        };
        let made: RegisterAppResponse = owner.post(&["v1", "apps"], &upload).await.unwrap();
        let place = community(&owner, &self.story).await.unwrap().unwrap();
        let path = ["v1", "workspaces", &place.id.to_string(), "apps"];
        let ask = as_asked(&made.app).unwrap();
        let added: InstallAppResponse = owner.post(&path, &ask).await.unwrap();
        let token = BotToken::new(added.token).unwrap();
        let client = Client::new(&self.address, token).unwrap();
        (added.installation.id, client)
    }

    /// Run `bot`, with its panel `panel` in `channel`.
    async fn run(
        &self,
        id: InstallationId,
        app: &str,
        bot: Bot,
        channel: &str,
        panel: &'static str,
    ) -> Shown<'_> {
        tokio::spawn(bot.run());
        let added = add_panels(&self.address, &self.story, app, channel).await;
        assert_eq!(added.unwrap().len(), 1);
        let owner = self.person(&self.story.owner().name).await;
        let channel = channel_named(&owner, &self.story, channel).await.unwrap();
        Shown {
            place: self,
            app: id,
            panel,
            channel: channel.to_string(),
        }
    }
}

impl Shown<'_> {
    async fn rows(&self, me: &Session) -> Vec<PanelRow> {
        let app = self.app.to_string();
        let path = ["v1", "channels", &self.channel, "panels", &app, self.panel];
        let page: serde_json::Value = me.get(&path).await.unwrap();
        // Before the bot sent the first one there's none.
        let Ok(PanelAnswer::Page { content, .. }) = serde_json::from_value(page) else {
            return Vec::new();
        };
        let rows = content.into_iter().filter_map(|block| match block {
            WidgetNode::Rows { rows } => Some(rows),
            _ => None,
        });
        rows.flatten().collect()
    }

    /// Wait until row `id` has this value.
    async fn says(&self, me: &Session, id: &str, value: &str) -> PanelRow {
        let wait = async {
            loop {
                let rows = self.rows(me).await;
                let row = rows.into_iter().find(|r| r.id == id);
                if let Some(row) = row.filter(|r| r.value.as_deref() == Some(value)) {
                    return row;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        match tokio::time::timeout(SOON, wait).await {
            Ok(row) => row,
            Err(_) => panic!("{id} isn't {value:?}: {:#?}", self.rows(me).await),
        }
    }

    async fn press(&self, me: &Session, button: &str, row: Option<&str>) {
        self.try_press(me, button, row).await.unwrap();
    }

    /// As people do. The second comes too late if the page has changed by then, and that's fine.
    async fn press_twice(&self, me: &Session, button: &str, row: Option<&str>) {
        self.press(me, button, row).await;
        let _ = self.try_press(me, button, row).await;
    }

    async fn try_press(&self, me: &Session, button: &str, row: Option<&str>) -> anyhow::Result<()> {
        let ask = InteractRequest::WidgetButton {
            installation_id: self.app,
            widget_id: self.panel.to_owned(),
            custom_id: button.to_owned(),
            row: row.map(str::to_owned),
        };
        let path = ["v1", "channels", &self.channel, "interactions"];
        me.send(Method::POST, &path, Some(&ask)).await.map(drop)
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn mission_control_counts_when_the_whole_crew_says_go(pool: PgPool) {
    let place = place(&pool, "dev").await;
    let manifest = include_str!("../../../examples/mission-control/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let bot = yapp_mission_control::bot(client);
    let app = "dev.yapp.mission-control";
    let mission = place.run(id, app, bot, "launch-pad", "mission").await;
    let (juno, emeka) = (place.person("juno").await, place.person("emeka").await);

    mission.says(&juno, "engines", "Nobody yet").await;
    mission.press(&emeka, "go", Some("engines")).await;
    let engines = mission.says(&juno, "engines", "Go").await;
    assert_eq!(engines.person, Some(emeka.user));
    // Juno can't speak for Emeka, and has the others.
    mission.press(&juno, "no-go", Some("engines")).await;
    for station in ["guidance", "weather", "parachute"] {
        mission.press(&juno, "go", Some(station)).await;
        mission.says(&juno, station, "Go").await;
    }
    let engines = mission.says(&juno, "engines", "Go").await;
    assert_eq!(engines.person, Some(emeka.user));

    mission.press(&juno, "start", None).await;
    mission.says(&juno, "parachute", "Packed").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_workshop_switches_and_the_build_line_ships(pool: PgPool) {
    let place = place(&pool, "dev").await;
    let manifest = include_str!("../../../examples/workshop/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let bot = yapp_workshop::bot(client).await.unwrap();
    let app = "dev.yapp.workshop";
    let workshop = place.run(id, app, bot, "workshop", "workshop").await;
    let hana = place.person("hana").await;

    workshop.says(&hana, "work-light", "Off").await;
    let light = Some("work-light");
    workshop.press_twice(&hana, "on", light).await;
    workshop.says(&hana, "work-light", "On").await;
    workshop.press(&hana, "print", Some("printer")).await;
    workshop.says(&hana, "signal", "Blue").await;

    let manifest = include_str!("../../../examples/build-line/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let bot = yapp_build_line::bot(client);
    let line = place
        .run(id, "dev.yapp.build-line", bot, "builds", "builds")
        .await;
    let rows = async || line.rows(&hana).await;
    while rows().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    line.press(&hana, "push", Some("now")).await;
    // A whole build takes longer than a test should: that it's tested is enough.
    let tested = async {
        while !rows().await.iter().any(|r| r.bar.is_some()) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(SOON, tested).await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_front_desk_keeps_what_people_need(pool: PgPool) {
    let place = place(&pool, "workplace").await;
    let manifest = include_str!("../../../examples/front-desk/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let bot = yapp_front_desk::bot(client);
    let app = "dev.yapp.front-desk";
    let desk = place.run(id, app, bot, "front-desk", "requests").await;
    // Where the list isn't, nothing is written down that nobody would see.
    let owner = place.person(&place.story.owner().name).await;
    let home = community(&owner, &place.story).await.unwrap().unwrap();
    let installed = installation(&owner, &home.id.to_string(), app).await;
    let installed = installed.unwrap();
    let elsewhere = channel_named(&owner, &place.story, "design").await.unwrap();
    let elsewhere = elsewhere.to_string();
    command(&owner, &installed, &elsewhere, "request", "A lost wish")
        .await
        .unwrap();
    let asked = ask_the_front_desk(&desk.place.address, &place.story).await;
    assert_eq!(asked.unwrap(), 4);
    let noor = place.person("noor").await;
    desk.says(&noor, "done", "0").await;
    let waiting = desk.rows(&noor).await;
    let asked: Vec<&str> = waiting.iter().filter_map(|r| r.title.as_deref()).collect();
    assert!(
        asked.contains(&"The lamp over my desk blinks when I count"),
        "{asked:?}"
    );

    // Theirs, and not done.
    desk.press_twice(&noor, "take", Some("1")).await;
    // Theirs now, and theirs to end.
    let taken = async {
        while !(desk.rows(&noor).await.iter()).any(|r| r.id == "1" && r.person == Some(noor.user)) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(SOON, taken).await.unwrap();
    desk.press(&noor, "done", Some("1")).await;
    desk.says(&noor, "done", "1").await;

    add_panels(&place.address, &place.story, app, "design")
        .await
        .unwrap();
    let design = Shown {
        channel: elsewhere,
        ..desk
    };
    design.says(&owner, "oldest", "Nobody").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_tour_sees_what_it_can_and_believes_the_rest(pool: PgPool) {
    let place = place(&pool, "club").await;
    let manifest = include_str!("../../../examples/tour/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let list = include_str!("../../../scripts/showcase/tour.toml");
    let list = yapp_tour::list::List::from_toml(list).unwrap();
    let things = list.things.len();
    let bot = yapp_tour::bot(client, list).await.unwrap();
    let tour = place
        .run(id, "dev.yapp.tour", bot, "general", "start")
        .await;
    let (mira, wren) = (place.person("mira").await, place.person("wren").await);
    let so_far = |done: usize| format!("{done} of {things}");

    tour.says(&mira, "so-far", &so_far(0)).await;
    let path = ["v1", "channels", &tour.channel, "messages"];
    // Wren only lives there.
    let _: MessageDto = wren.post(&path, &words("Tea?")).await.unwrap();
    tour.press(&wren, "did", Some("launch")).await;
    tour.says(&mira, "launch", "Done").await;
    tour.says(&mira, "so-far", &so_far(1)).await;
    let said: MessageDto = mira.post(&path, &words("Hello!")).await.unwrap();
    let hello = tour.says(&mira, "hello", "Done").await;
    assert_eq!(hello.person, Some(mira.user));
    let said = said.id.to_string();
    mira.set(&[&path[..], &[&said, "reactions", "🎉"]].concat())
        .await
        .unwrap();
    tour.says(&mira, "react", "Done").await;
    tour.press(&mira, "again", None).await;
    tour.says(&mira, "so-far", &so_far(0)).await;
}
