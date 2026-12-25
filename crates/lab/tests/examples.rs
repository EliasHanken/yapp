//! The showcase's bots (examples/) on the real server, in the places they're made for: people
//! press what's on their panels, and the panels say what came of it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
use std::io::Write as _;
#[cfg(unix)]
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Method;
use sqlx::PgPool;
use time::macros::offset;
use yapp_bot::{Bot, BotToken, Client, Panel, PanelPage};
use yapp_domain::InstallationId;
use yapp_lab::api::{Api, Session};
use yapp_lab::bots::{add_panels, as_asked, ask_the_front_desk, command, installation};
use yapp_lab::making::{make_panel, show_panel};
use yapp_lab::seed::{channel_named, community, password, seed, words};
use yapp_lab::story::{Now, Story};
use yapp_protocol::apps::{InstallAppResponse, ManifestUpload, RegisterAppResponse};
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::making::{TradeCodeRequest, TradeCodeResponse};
use yapp_protocol::panels::{PanelAnswer, PanelRow, PanelState, PanelsResponse};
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

/// Northside's pretend machine, twenty times as fast and without Docker.
#[cfg(unix)]
struct Northside {
    first: std::process::Child,
    command: Vec<String>,
    _folder: tempfile::TempDir,
}

#[cfg(unix)]
impl Northside {
    async fn start() -> Northside {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path.display().to_string()
        };
        let program = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/showcase/machine/northside"
        );
        let command = vec![
            "env".to_owned(),
            format!("NORTHSIDE_HOME={}", at("home")),
            format!("NORTHSIDE_RUN={}", at("run")),
            "NORTHSIDE_TICK=0.05".to_owned(),
            program.to_owned(),
        ];
        let first = std::process::Command::new("env")
            .args(&command[1..])
            .arg("keep")
            .spawn()
            .unwrap();
        let northside = Northside {
            first,
            command,
            _folder: folder,
        };
        let machine = yapp_machine::Machine::new(&northside.command).unwrap();
        let runs = async {
            while machine.state().await.is_err() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(SOON, runs).await.unwrap();
        northside
    }

    /// `break memory`, say, until it's broken.
    async fn does(&self, words: &[&str]) {
        let mut ask = tokio::process::Command::new("env");
        let said = ask.args(&self.command[1..]).args(words).output().await;
        let said = said.unwrap();
        let why = String::from_utf8_lossy(&said.stderr);
        assert!(said.status.success(), "{words:?}: {why}");
    }

    /// As in a bot's own settings file, but for this machine and quicker.
    fn settings(&self, file: &str) -> yapp_machine::settings::Settings {
        let mut settings = yapp_machine::settings::Settings::from_toml(file).unwrap();
        settings.command.clone_from(&self.command);
        settings.every = 1;
        settings
    }
}

#[cfg(unix)]
impl Drop for Northside {
    fn drop(&mut self) {
        // It ends its programs when it's asked to, and not when it's killed.
        let pid = self.first.id().to_string();
        let _ = std::process::Command::new("kill").arg(pid).status();
        let _ = self.first.wait();
    }
}

#[cfg(unix)]
impl Shown<'_> {
    /// Wait until `what` is on the page.
    async fn has(&self, me: &Session, what: &str) {
        let app = self.app.to_string();
        let path = ["v1", "channels", &self.channel, "panels", &app, self.panel];
        let mut page = serde_json::Value::Null;
        let wait = async {
            loop {
                page = me.get(&path).await.unwrap();
                if page.to_string().contains(what) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let came = tokio::time::timeout(SOON, wait).await;
        assert!(came.is_ok(), "never {what:?}: {page:#}");
    }

    /// What the bot said in the chat so far, the oldest first.
    async fn said(&self, me: &Session) -> Vec<String> {
        let path = ["v1", "channels", &self.channel, "messages"];
        let page: yapp_protocol::http::HistoryResponse = me.get(&path).await.unwrap();
        let of_bot = page.messages.into_iter().filter(|m| m.author.bot);
        of_bot.map(|m| m.body).collect()
    }
}

/// Somebody's app looking at a live sheet of a panel.
#[cfg(unix)]
struct Looking {
    http: reqwest::Client,
    address: String,
    token: String,
    /// The run and the number of the last line it has.
    has: Option<(u64, u64)>,
    lines: Vec<yapp_protocol::lines::Line>,
}

#[cfg(unix)]
impl Shown<'_> {
    /// `me` turns to the live sheet `sheet`. The lab's own people don't follow live lines
    /// before the app does, so this one says by itself that it can.
    fn looks(&self, me: &Session, sheet: &str) -> Looking {
        #[allow(deprecated)] // as the server's own TLS does
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (_, hello) = me.hello(&[]).unwrap();
        let hello: serde_json::Value = serde_json::from_str(&hello).unwrap();
        let (address, channel, app) = (&self.place.address, &self.channel, self.app);
        let panel = self.panel;
        Looking {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            address: format!("{address}/v1/channels/{channel}/panels/{app}/{panel}/lines/{sheet}"),
            token: hello["d"]["token"].as_str().unwrap().to_owned(),
            has: None,
            lines: Vec::new(),
        }
    }
}

#[cfg(unix)]
impl Looking {
    /// Ask for what's new, as an app does.
    async fn asks(&mut self) -> yapp_protocol::live_lines::LinesAnswer {
        use yapp_protocol::live_lines::LinesAnswer;
        let mut ask = (self.http.get(&self.address))
            .bearer_auth(&self.token)
            .header(yapp_protocol::version::FEATURES_HEADER, "lines.live.v1");
        if let Some((run, after)) = self.has {
            ask = ask.query(&[("run", run), ("after", after)]);
        }
        let answer = ask.send().await.unwrap();
        assert!(answer.status().is_success(), "{}", answer.status());
        let answer: LinesAnswer = answer.json().await.unwrap();
        if let LinesAnswer::Live { run, parts, .. } = &answer {
            if self.has.is_some_and(|(has, _)| has != *run) {
                self.lines.clear();
            }
            let mut after = self
                .has
                .filter(|(has, _)| has == run)
                .map_or(0, |has| has.1);
            for part in parts {
                self.lines.extend(part.lines.iter().cloned());
                after = part.first + part.lines.len() as u64 - 1;
            }
            self.has = Some((*run, after));
        }
        answer
    }

    /// Wait for a line with `words` in it.
    async fn reads(&mut self, words: &str) -> yapp_protocol::lines::Line {
        let wait = async {
            loop {
                self.asks().await;
                let found = self.lines.iter().find(|line| line.words().contains(words));
                if let Some(line) = found {
                    return line.clone();
                }
                // Somebody may ask twice a second.
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        };
        let came = tokio::time::timeout(SOON, wait).await;
        let read: Vec<String> = self.lines.iter().map(|line| line.words()).collect();
        came.unwrap_or_else(|_| panic!("never {words:?}: {read:#?}"))
    }
}

#[cfg(unix)]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_games_log_comes_live_while_somebody_looks(pool: PgPool) {
    use yapp_protocol::lines::LineMark;
    use yapp_protocol::live_lines::LinesAnswer;
    let place = place(&pool, "northside").await;
    let northside = Northside::start().await;
    let manifest = include_str!("../../../examples/minecraft/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let settings = northside.settings(include_str!("../../../examples/minecraft/minecraft.toml"));
    let bot = yapp_minecraft::bot(client, settings).await.unwrap();
    let app = "dev.yapp.minecraft";
    let game = place.run(id, app, bot, "server-room", "server").await;
    let (mira, bo) = (place.person("mira").await, place.person("bo").await);
    game.has(&mira, r#""live":true"#).await;

    // Mira manages channels: the log is hers to read, and the bot begins when she looks.
    let mut log = game.looks(&mira, "log");
    let first = log.asks().await;
    let LinesAnswer::Live { watching, .. } = first else {
        panic!("{first:?}")
    };
    assert_eq!(watching, [mira.user]);
    log.reads("[Server/INFO]:").await;
    // Nobody opened it to the channel: Bo reads the room, and not the log.
    assert_eq!(game.looks(&bo, "log").asks().await, LinesAnswer::NotForYou);

    // What's written from now on comes too, and what went wrong is marked.
    northside.does(&["break", "memory"]).await;
    let fell = log.reads("Out of memory").await;
    assert_eq!(fell.mark, Some(LineMark::Bad));
    // None of it is on the page, which is kept, but the line the bot quotes there: why it fell.
    let page = [
        "v1",
        "channels",
        &game.channel,
        "panels",
        &id.to_string(),
        "server",
    ];
    let page: serde_json::Value = mira.get(&page).await.unwrap();
    assert!(!page.to_string().contains("[Server/INFO]"), "{page:#}");
}

#[cfg(unix)]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_game_runs_out_of_memory_and_only_an_admin_brings_it_back(pool: PgPool) {
    let place = place(&pool, "northside").await;
    let northside = Northside::start().await;
    let manifest = include_str!("../../../examples/minecraft/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let settings = northside.settings(include_str!("../../../examples/minecraft/minecraft.toml"));
    let bot = yapp_minecraft::bot(client, settings).await.unwrap();
    let app = "dev.yapp.minecraft";
    let game = place.run(id, app, bot, "server-room", "server").await;
    let (ada, bo) = (place.person("ada").await, place.person("bo").await);

    game.says(&ada, "game", "Running").await;
    northside.does(&["break", "memory"]).await;
    game.says(&ada, "game", "Down").await;
    game.has(&ada, "It used up its memory and stopped.").await;
    game.has(&ada, "Out of memory: it has 4096 MB").await;

    // Bo sees the button too, and nothing happens when Bo presses it.
    let more = "do:memory:minecraft:6";
    game.press(&bo, more, None).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    game.says(&bo, "game", "Down").await;
    // Neither does a button that was never on the page.
    let _ = game.try_press(&ada, "do:memory:minecraft:2", None).await;
    game.says(&ada, "game", "Down").await;

    game.press_twice(&ada, more, None).await;
    game.says(&ada, "game", "Running").await;
    game.has(&ada, "Well again").await;
    game.has(&ada, "Gave it 6 GB").await;
    let helped = game.rows(&ada).await;
    assert!(helped.iter().any(|row| row.person == Some(ada.user)));
    // Twice, in few words, and it called those who can do something.
    let said = async {
        while game.said(&ada).await.len() < 2 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(SOON, said).await.unwrap();
    let said = game.said(&ada).await;
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[0], "**Minecraft** is down. @ada @mira");
    assert!(
        said[1].starts_with("**Minecraft** is back after "),
        "{said:?}"
    );
}

#[cfg(unix)]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bad_version_goes_live_and_an_admin_goes_back(pool: PgPool) {
    let place = place(&pool, "northside").await;
    let northside = Northside::start().await;
    let manifest = include_str!("../../../examples/harbor/yapp-app.toml");
    let (id, client) = place.install(manifest).await;
    let settings = northside.settings(include_str!("../../../examples/harbor/harbor.toml"));
    let bot = yapp_harbor::bot(client, settings).await.unwrap();
    let app = "dev.yapp.harbor";
    let harbor = place.run(id, app, bot, "harbor", "machine").await;
    let (ada, tove) = (place.person("ada").await, place.person("tove").await);

    harbor.says(&ada, "shop", "Running").await;
    northside.does(&["break", "deploy"]).await;
    harbor.says(&ada, "shop", "Not well").await;
    harbor.has(&ada, "4 of 10 orders fail since version").await;
    harbor.has(&ada, "Go back to 1.8.1").await;
    harbor.press(&tove, "do:back:shop", Some("shop")).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    harbor.says(&tove, "shop", "Not well").await;
    harbor.press_twice(&ada, "do:back:shop", Some("shop")).await;
    harbor.says(&ada, "shop", "Running").await;
    harbor.has(&ada, "Went back to 1.8.1").await;
    harbor.has(&ada, "Well again").await;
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

/// The program of a panel in examples/panels, run as `yapp-panel` does, without a server.
#[cfg(unix)]
struct Program {
    folder: tempfile::TempDir,
}

#[cfg(unix)]
impl Program {
    fn of(name: &str) -> Program {
        let folder = tempfile::tempdir().unwrap();
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/panels");
        let program = from.join(name).join("panel.py");
        std::fs::copy(program, folder.path().join("panel.py")).unwrap();
        Program { folder }
    }

    fn page(&self, asked: &serde_json::Value) -> Vec<WidgetNode> {
        let mut program = std::process::Command::new("python3")
            .arg("panel.py")
            .current_dir(self.folder.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(program.stdin.take().unwrap(), "{asked}").unwrap();
        let done = program.wait_with_output().unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
        serde_json::from_value(answer["page"]["content"].clone()).unwrap()
    }
}

/// Everyone of the story finds the button they press, and then it's as in the drawing.
#[cfg(unix)]
#[test]
fn on_saturday_nine_come_and_one_car_is_full() {
    let story = Story::called("northside").unwrap();
    let football = Program::of("football");
    let asked = |why| serde_json::json!({ "why": why, "channel": "c", "maker": "m" });
    let mut page = football.page(&asked("time"));
    let rows = |page: &[WidgetNode]| -> Vec<PanelRow> {
        let rows = page.iter().filter_map(|block| match block {
            WidgetNode::Rows { rows } => Some(rows.clone()),
            _ => None,
        });
        rows.flatten().collect()
    };
    let presses = story.presses.iter().filter(|p| p.channel == "football");
    let mut ids = std::collections::HashMap::new();
    for press in presses.flat_map(|p| &p.who) {
        let there = match &press.row {
            Some(id) => rows(&page).iter().any(|row| {
                let button = row.button.as_ref();
                row.id == *id && button.is_some_and(|b| b.custom_id == press.button)
            }),
            None => page.iter().any(
                |block| matches!(block, WidgetNode::Button { custom_id, .. } if *custom_id == press.button),
            ),
        };
        assert!(there, "{press:?} finds no button");
        let id = ids
            .entry(&press.by)
            .or_insert_with(yapp_domain::UserId::new);
        let shown = story.people.iter().find(|p| p.name == press.by).unwrap();
        let mut asked = asked("press");
        asked["button"] = press.button.as_str().into();
        asked["by"] = serde_json::json!({ "id": id, "name": shown.shown });
        if let Some(row) = &press.row {
            asked["row"] = row.as_str().into();
        }
        page = football.page(&asked);
    }
    let headings: Vec<&str> = (page.iter())
        .filter_map(|block| match block {
            WidgetNode::Heading { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(headings[1], "Coming, 9 of 11");
    let values: Vec<_> = rows(&page)
        .into_iter()
        .map(|r| (r.value.unwrap(), r.note))
        .collect();
    let row = |value: &str, note: Option<&str>| (value.to_owned(), note.map(str::to_owned));
    assert_eq!(
        values,
        [
            row("2 seats free", Some("from the station, 12:15")),
            row("Full", Some("from the school, 12:20")),
            row("Bo", Some("third time in a row")),
            row("Nobody yet", None),
        ]
    );
}

/// Made, linked and shown as people do it, and then used.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_panel_is_made_as_people_make_their_own(pool: PgPool) {
    let mut place = place(&pool, "northside").await;
    let press = |by: &str| yapp_lab::story::Press {
        by: by.to_owned(),
        button: "coming".to_owned(),
        row: None,
    };
    place.story.presses[0].who = vec![press("ada"), press("bo")];
    let (server, story) = (&place.address, &place.story);
    let code = make_panel(server, story, "football", "Saturday")
        .await
        .unwrap();
    let mira = place.person("mira").await;
    let trade = TradeCodeRequest {
        code,
        computer: "in the shed".to_owned(),
    };
    let traded: TradeCodeResponse = mira.post(&["v1", "app-links"], &trade).await.unwrap();
    let client = Client::new(server, BotToken::new(traded.token).unwrap()).unwrap();

    let football = channel_named(&mira, story, "football").await.unwrap();
    let ada = place.person("ada").await;
    let path = ["v1", "channels", &football.to_string(), "panels"];
    let there: PanelsResponse = ada.get(&path).await.unwrap();
    assert_eq!(there.panels[0].state, PanelState::Trying);
    let pressed = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&pressed);
    let page = Panel::new("panel", async |_, _| {
        Ok(PanelPage::new().button("coming", "I'm coming"))
    });
    let bot = Bot::new(client)
        .panel(&page)
        .button("coming", move |press| {
            noted.lock().unwrap().push(press.user().username.clone());
            async { Ok(()) }
        });
    tokio::spawn(bot.run());
    let done = show_panel(server, story, "football", "Saturday").await;
    assert_eq!(done.unwrap(), 2);
    let there: PanelsResponse = ada.get(&path).await.unwrap();
    assert_eq!(there.panels[0].title, "Saturday");
    assert_eq!(there.panels[0].state, PanelState::Shown);
    let all = async {
        while pressed.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(SOON, all).await.unwrap();
    assert_eq!(*pressed.lock().unwrap(), ["ada", "bo"]);
}
