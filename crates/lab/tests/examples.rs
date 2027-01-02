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
        .with_env_filter("yapp_bot=debug,yapp_server=warn,yapp_machine=debug")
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
        let ask = as_asked(&made.app, &self.story.owner().name).unwrap();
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
    async fn said(&self, me: &Session) -> Vec<MessageDto> {
        let path = ["v1", "channels", &self.channel, "messages"];
        let page: yapp_protocol::http::HistoryResponse = me.get(&path).await.unwrap();
        let of_bot = page.messages.into_iter().filter(|m| m.author.bot);
        of_bot.collect()
    }

    /// Wait until the first of them is as `it` says.
    async fn first_is(&self, me: &Session, what: &str, it: impl Fn(&str) -> bool) {
        let mut parts = String::new();
        let wait = async {
            loop {
                if let Some(first) = self.said(me).await.first() {
                    parts = serde_json::to_string(&first.components).unwrap();
                    if it(&parts) {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let came = tokio::time::timeout(SOON, wait).await;
        assert!(came.is_ok(), "never {what}: {parts}");
    }
}

/// Somebody's app looking at a live sheet of a panel.
#[cfg(unix)]
struct Looking<'a> {
    me: &'a Session,
    path: Vec<String>,
    lines: Vec<yapp_protocol::lines::Line>,
}

#[cfg(unix)]
impl Shown<'_> {
    /// `me` turns to the live sheet `sheet`.
    fn looks<'a>(&self, me: &'a Session, sheet: &str) -> Looking<'a> {
        let app = self.app.to_string();
        let path = [
            "v1",
            "channels",
            &self.channel,
            "panels",
            &app,
            self.panel,
            "lines",
            sheet,
        ];
        Looking {
            me,
            path: path.map(str::to_owned).to_vec(),
            lines: Vec::new(),
        }
    }
}

#[cfg(unix)]
impl Looking<'_> {
    /// Ask for what's there, as an app does that has nothing.
    async fn asks(&mut self) -> yapp_protocol::live_lines::LinesAnswer {
        use yapp_protocol::live_lines::LinesAnswer;
        let path: Vec<&str> = self.path.iter().map(String::as_str).collect();
        let answer: LinesAnswer = self.me.get(&path).await.unwrap();
        if let LinesAnswer::Live { parts, .. } = &answer {
            let lines = parts.iter().flat_map(|part| part.lines.iter().cloned());
            self.lines = lines.collect();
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
    let mut log = game.looks(&mira, "minecraft");
    let first = log.asks().await;
    let LinesAnswer::Live { watching, .. } = first else {
        panic!("{first:?}")
    };
    assert_eq!(watching, [mira.user]);
    log.reads(" INFO ").await;
    // Nobody opened it to the channel: Bo reads the room, and not the log.
    assert_eq!(
        game.looks(&bo, "minecraft").asks().await,
        LinesAnswer::NotForYou
    );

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
    assert!(!page.to_string().contains("INFO"), "{page:#}");

    // As the showcase does once, for everyone who reads the room.
    let address = &game.place.address;
    for _ in 0..2 {
        let opened =
            yapp_lab::bots::open_logs(address, &game.place.story, app, "server-room").await;
        assert_eq!(opened.unwrap(), ["Game log"]);
    }
    let mut bos = game.looks(&bo, "minecraft");
    let answer = bos.asks().await;
    let LinesAnswer::Live { watching, .. } = answer else {
        panic!("{answer:?}")
    };
    assert!(watching.contains(&bo.user) && watching.contains(&mira.user));
    // What came before that isn't for Bo, and what's written from now on is.
    northside.does(&["mend"]).await;
    bos.reads(" INFO ").await;
    assert!(
        !bos.lines
            .iter()
            .any(|line| line.words().contains("Out of memory"))
    );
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

    // The chat has why, what else the bot looked at, and a button to say who's on it. That one
    // is for anyone.
    let asks = |parts: &str| parts.contains("Out of memory") && parts.contains("I'm on it");
    game.first_is(&bo, "why, and who's on it?", asks).await;
    let fine = |parts: &str| parts.contains("Everything else on it is fine");
    game.first_is(&bo, "the rest", fine).await;
    let ask = InteractRequest::Button {
        message_id: game.said(&bo).await[0].id,
        custom_id: "on-it:minecraft".to_owned(),
    };
    let path = ["v1", "channels", &game.channel, "interactions"];
    bo.send(Method::POST, &path, Some(&ask)).await.unwrap();
    let bos = bo.user.to_string();
    let taken = |parts: &str| parts.contains(&bos) && !parts.contains("I'm on it");
    game.first_is(&ada, "Bo is on it", taken).await;
    game.has(&ada, "On it").await;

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
    assert_eq!(said[0].body, "**Minecraft** is down. @ada @mira");
    let back = &said[1].body;
    assert!(back.starts_with("**Minecraft** is back after "), "{back}");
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
    let opened =
        yapp_lab::bots::open_logs(&harbor.place.address, &harbor.place.story, app, "harbor").await;
    let logs = ["shop", "database", "letters", "nightly-backup", "Deploy"];
    assert_eq!(opened.unwrap(), logs);
    let mut deploys = harbor.looks(&tove, "deploy");
    northside.does(&["break", "deploy"]).await;
    deploys.reads("1.8.2").await;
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
        self.answer(asked).1
    }

    /// What it says to whoever pressed, and its page.
    fn answer(&self, asked: &serde_json::Value) -> (Option<String>, Vec<WidgetNode>) {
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
        let says = answer["say"].as_str().map(str::to_owned);
        let page = serde_json::from_value(answer["page"]["content"].clone()).unwrap();
        (says, page)
    }

    /// Leave it these notes, as if it had run before.
    fn remembers(&self, notes: &serde_json::Value) {
        std::fs::write(self.folder.path().join("notes.json"), notes.to_string()).unwrap();
    }
}

/// The rows of a page, from the top.
#[cfg(unix)]
fn rows_of(page: &[WidgetNode]) -> Vec<PanelRow> {
    let rows = page.iter().filter_map(|block| match block {
        WidgetNode::Rows { rows } => Some(rows.clone()),
        _ => None,
    });
    rows.flatten().collect()
}

/// What a program is asked, with no more than every run has.
#[cfg(unix)]
fn asked(why: &str) -> serde_json::Value {
    serde_json::json!({ "why": why, "channel": "c", "maker": "m" })
}

/// The page after everyone of the story pressed what they press in `channel`, in its order, and
/// who each of them was to the program. Everyone finds the button they press.
#[cfg(unix)]
fn pressed_as_in_the_story(
    program: &Program,
    channel: &str,
) -> (
    Vec<WidgetNode>,
    std::collections::HashMap<String, yapp_domain::UserId>,
) {
    let story = Story::called("northside").unwrap();
    let mut page = program.page(&asked("time"));
    let presses = story.presses.iter().filter(|p| p.channel == channel);
    let mut ids = std::collections::HashMap::new();
    for press in presses.flat_map(|p| &p.who) {
        let there = match &press.row {
            Some(id) => rows_of(&page).iter().any(|row| {
                let button = row.button.as_ref();
                row.id == *id && button.is_some_and(|b| b.custom_id == press.button)
            }),
            None => page.iter().any(
                |block| matches!(block, WidgetNode::Button { custom_id, .. } if *custom_id == press.button),
            ),
        };
        assert!(there, "{press:?} finds no button");
        let id = *ids
            .entry(press.by.clone())
            .or_insert_with(yapp_domain::UserId::new);
        let shown = story.people.iter().find(|p| p.name == press.by).unwrap();
        let mut asked = asked("press");
        asked["button"] = press.button.as_str().into();
        asked["by"] = serde_json::json!({ "id": id, "name": shown.shown });
        if let Some(row) = &press.row {
            asked["row"] = row.as_str().into();
        }
        page = program.page(&asked);
    }
    (page, ids)
}

/// Everyone of the story finds the button they press, and then it's as in the drawing.
#[cfg(unix)]
#[test]
fn on_saturday_nine_come_and_one_car_is_full() {
    let (page, _) = pressed_as_in_the_story(&Program::of("football"), "football");
    let rows = rows_of;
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

/// The sheets of a page, from the left.
#[cfg(unix)]
fn sheets_of(page: &[WidgetNode]) -> Vec<yapp_protocol::lines::Sheet> {
    let sheets = page.iter().filter_map(|block| match block {
        WidgetNode::Lines { sheets } => Some(sheets.clone()),
        _ => None,
    });
    sheets.flatten().collect()
}

/// A line as it's read, whatever its colours.
#[cfg(unix)]
fn written(line: &yapp_protocol::lines::Line) -> String {
    line.text.iter().map(|run| run.text.as_str()).collect()
}

/// As in the drawing: two of the band's four heard the new mix, and see their button pressed in.
#[cfg(unix)]
#[test]
fn two_of_the_band_heard_the_mix_and_the_songs_have_a_sheet_each() {
    let (page, ids) = pressed_as_in_the_story(&Program::of("night-bus"), "night-bus");
    let rows = rows_of(&page);
    let mix = rows.iter().find(|row| row.id == "night-bus-4").unwrap();
    assert_eq!(mix.value.as_deref(), Some("2 of 4 heard it"));
    let on = &mix.button.as_ref().unwrap().on;
    assert_eq!(on.len(), 2);
    assert!(ids.values().all(|id| on.contains(id)), "{on:?}");
    let titles: Vec<_> = sheets_of(&page).into_iter().map(|s| s.title).collect();
    assert_eq!(titles, ["Night Bus", "Harbour Lights", "Friday's plan"]);
}

/// A second press takes it back, and it's only ever one's own.
#[cfg(unix)]
#[test]
fn hearing_a_mix_is_taken_back_by_pressing_again() {
    let band = Program::of("night-bus");
    let (_, ids) = pressed_as_in_the_story(&band, "night-bus");
    let (name, id) = ids.iter().next().unwrap();
    let mut again = asked("press");
    again["button"] = "heard".into();
    again["row"] = "night-bus-4".into();
    again["by"] = serde_json::json!({ "id": id, "name": name });
    let rows = rows_of(&band.page(&again));
    let mix = rows.iter().find(|row| row.id == "night-bus-4").unwrap();
    assert_eq!(mix.value.as_deref(), Some("1 of 4 heard it"));
    assert!(!mix.button.as_ref().unwrap().on.contains(id));
}

/// The page says that letters of one width keep each chord over its word: so each chord begins
/// where a word of the line under it does.
#[cfg(unix)]
#[test]
fn each_chord_stands_over_the_beginning_of_a_word() {
    let page = Program::of("night-bus").page(&asked("time"));
    let mut chords = 0;
    for sheet in sheets_of(&page).iter().filter(|s| s.id != "friday") {
        for pair in sheet.lines.windows(2) {
            let is_chords = |line: &yapp_protocol::lines::Line| {
                let inked = line.text.iter().all(|run| run.ink.is_some());
                inked && written(line).contains("  ")
            };
            if !is_chords(&pair[0]) {
                continue;
            }
            let (over, words) = (written(&pair[0]), written(&pair[1]));
            let words: Vec<char> = words.chars().collect();
            let over: Vec<char> = over.chars().collect();
            for at in
                (0..over.len()).filter(|&at| over[at] != ' ' && (at == 0 || over[at - 1] == ' '))
            {
                let begins =
                    at < words.len() && words[at] != ' ' && (at == 0 || words[at - 1] == ' ');
                assert!(begins, "{}: a chord at {at} over {words:?}", sheet.title);
                chords += 1;
            }
        }
    }
    assert!(chords >= 8, "{chords} chords were found");
}

/// As in the drawing nobody looks at the change yet. Whoever says so first is shown by their
/// picture, a second one changes nothing, and the tests run for a while when they're asked to.
#[cfg(unix)]
#[test]
fn a_change_waits_for_one_who_looks_and_its_tests_run_again() {
    let code = Program::of("code");
    let page = code.page(&asked("time"));
    let looks = |page: &[WidgetNode]| rows_of(page).into_iter().find(|r| r.id == "looks").unwrap();
    assert_eq!(looks(&page).value.as_deref(), Some("Nobody yet"));
    let titles: Vec<_> = sheets_of(&page).into_iter().map(|s| s.title).collect();
    assert_eq!(titles, ["server.rs", "compose.yml", "What broke"]);
    let numbered = &sheets_of(&page)[0].lines;
    assert!(
        numbered.iter().all(|line| line.n.is_some()),
        "a file's lines have numbers"
    );
    assert!(
        numbered.iter().any(|line| line.mark.is_some()),
        "and some are new or gone"
    );

    let (ada, mira) = (yapp_domain::UserId::new(), yapp_domain::UserId::new());
    let press = |button: &str, row: Option<&str>, by: yapp_domain::UserId, name: &str| {
        let mut asked = asked("press");
        asked["button"] = button.into();
        asked["by"] = serde_json::json!({ "id": by, "name": name });
        if let Some(row) = row {
            asked["row"] = row.into();
        }
        code.page(&asked)
    };
    let page = press("look", Some("looks"), ada, "Ada");
    assert_eq!(looks(&page).person, Some(ada));
    assert_eq!(looks(&page).button.unwrap().custom_id, "leave");
    // Mira still has the first page, where the button says "I'll look".
    let page = press("look", Some("looks"), mira, "Mira");
    assert_eq!(looks(&page).person, Some(ada), "Ada was quicker");
    let page = press("leave", Some("looks"), mira, "Mira");
    assert_eq!(looks(&page).person, Some(ada), "only Ada gives it back");

    let change = |page: &[WidgetNode]| {
        rows_of(page)
            .into_iter()
            .find(|r| r.id == "change")
            .unwrap()
    };
    let again = |page: &[WidgetNode]| {
        (page.iter())
            .any(|b| matches!(b, WidgetNode::Button { custom_id, .. } if custom_id == "again"))
    };
    assert!(again(&page) && change(&page).runs.is_none());
    let page = press("again", None, mira, "Mira");
    assert_eq!(change(&page).value.as_deref(), Some("Its tests run"));
    assert!(change(&page).runs.is_some(), "the bar moves by itself");
    assert!(!again(&page), "nobody starts them twice");
}

/// The page's one chart, and its first series' numbers.
#[cfg(unix)]
fn chart_of(page: &[WidgetNode]) -> (yapp_protocol::chart::Chart, Vec<f64>) {
    let mut charts = page.iter().filter_map(|block| match block {
        WidgetNode::Chart(chart) => Some(chart.clone()),
        _ => None,
    });
    let chart = charts.next().expect("a chart");
    assert!(charts.next().is_none(), "one chart");
    let numbers = chart.series[0].values.iter();
    let numbers = numbers.map(|n| n.as_ref().unwrap().as_f64().unwrap());
    let numbers = numbers.collect();
    (chart, numbers)
}

#[cfg(unix)]
fn lowest_and_highest(numbers: &[f64]) -> (f64, f64) {
    let lowest = numbers.iter().copied().fold(f64::INFINITY, f64::min);
    (
        lowest,
        numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    )
}

/// Seconds since 1970, as the programs count.
#[cfg(unix)]
fn seconds_now() -> f64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_secs_f64()
}

/// Somebody presses `button`.
#[cfg(unix)]
fn pressing(button: &str, row: Option<&str>, name: &str) -> serde_json::Value {
    let mut asked = asked("press");
    asked["button"] = button.into();
    asked["by"] = serde_json::json!({ "id": yapp_domain::UserId::new(), "name": name });
    if let Some(row) = row {
        asked["row"] = row.into();
    }
    asked
}

/// As in the drawing: Tove watered yesterday, and the soil dried from 62 to 36 since.
#[cfg(unix)]
#[test]
fn the_soil_dried_for_a_day_since_tove_watered() {
    let page = Program::of("greenhouse").page(&asked("time"));
    let (chart, wet) = chart_of(&page);
    assert_eq!(wet.len(), 120);
    assert_eq!((wet[119], lowest_and_highest(&wet)), (36.0, (36.0, 62.0)));
    assert_eq!(chart.unit.as_deref(), Some("%"));
    let limit = chart.limit.unwrap();
    assert_eq!(
        (limit.at.as_f64(), limit.label.as_str()),
        (Some(30.0), "Too dry below 30 %")
    );
    let rows = rows_of(&page);
    let warmth = rows.iter().find(|row| row.id == "warmth").unwrap();
    assert_eq!(
        (warmth.value.as_deref(), warmth.tone),
        (Some("21 °C"), Some(yapp_protocol::panels::RowTone::Good))
    );
    let watered = rows.iter().find(|row| row.id == "watered").unwrap();
    assert_eq!(watered.note.as_deref(), Some("for 8 minutes, by Tove"));
    assert!(watered.at.is_some(), "and when, in each reader's own zone");
}

/// The button waters for five minutes, with a bar that moves, and not while it's being watered.
#[cfg(unix)]
#[test]
fn watering_takes_five_minutes_and_twice_a_day_is_all() {
    let greenhouse = Program::of("greenhouse");
    let watered = |page: &[WidgetNode]| {
        let mut rows = rows_of(page).into_iter();
        rows.find(|row| row.id == "watered").unwrap()
    };
    let (says, page) = greenhouse.answer(&pressing("water", None, "Ada"));
    assert_eq!(
        says.unwrap(),
        "Watering for five minutes. The tomatoes thank you."
    );
    let row = watered(&page);
    assert_eq!(row.title.as_deref(), Some("Watering"));
    assert_eq!(row.note.as_deref(), Some("for 5 minutes, by Ada"));
    let runs = row.runs.unwrap();
    assert_eq!((runs.until - runs.from).whole_seconds(), 300);
    let (says, page) = greenhouse.answer(&pressing("water", None, "Bo"));
    assert_eq!(says.unwrap(), "It's being watered right now.");
    assert_eq!(
        watered(&page).note.as_deref(),
        Some("for 5 minutes, by Ada")
    );

    // Two in a day, and both through: a third has to wait.
    let now = seconds_now();
    let hours = |ago: f64| now - ago * 3600.0;
    greenhouse.remembers(&serde_json::json!({ "c": {
        "soil": { "at": hours(30.0), "wet": 40 },
        "watered": [
            { "at": hours(20.0), "seconds": 300, "by": "Kim" },
            { "at": hours(2.0), "seconds": 300, "by": "Sam" },
        ],
        "window": false,
    }}));
    let (says, page) = greenhouse.answer(&pressing("water", None, "Ada"));
    assert_eq!(
        says.unwrap(),
        "That's twice in a day already. More would drown them."
    );
    assert_eq!(
        watered(&page).note.as_deref(),
        Some("for 5 minutes, by Sam")
    );
}

/// What's older than the chart becomes one number in the notes, and the soil is as wet after
/// that as before: 30, an hour's sun, eight minutes of water, and so on, by hand.
#[cfg(unix)]
#[test]
fn old_waterings_are_one_number_in_the_notes_and_count_once() {
    let greenhouse = Program::of("greenhouse");
    let now = seconds_now();
    let hours = |ago: f64| now - ago * 3600.0;
    greenhouse.remembers(&serde_json::json!({ "c": {
        "soil": { "at": hours(61.0), "wet": 30 },
        "watered": [
            { "at": hours(60.0), "seconds": 480, "by": "Tove" },
            { "at": hours(50.0), "seconds": 300, "by": "Kim" },
            { "at": hours(30.0), "seconds": 300, "by": "Sam" },
        ],
        "window": false,
    }}));
    let (sun, water) = (1.13_f64, 3.25);
    let mut wet = 30.0 - sun + 8.0 * water;
    wet += -sun * (10.0 - 8.0 / 60.0) + 5.0 * water;
    wet += -sun * (20.0 - 5.0 / 60.0) + 5.0 * water;
    wet -= sun * (30.0 - 5.0 / 60.0);
    for time in [
        "with all three in its notes",
        "with two of them as one number",
    ] {
        let (_, numbers) = chart_of(&greenhouse.page(&asked("time")));
        assert_eq!(numbers[119], wet.round(), "{time}");
    }
    let rows = rows_of(&greenhouse.page(&asked("time")));
    let watered = rows.iter().find(|row| row.id == "watered").unwrap();
    assert_eq!(watered.note.as_deref(), Some("for 5 minutes, by Sam"));
}

/// The wind of half a day with the line where the flag comes down, a countdown to the space
/// station, and the radio's newest lines ten seconds apart, one of them a balloon.
#[cfg(unix)]
#[test]
fn the_roof_tells_the_wind_the_next_pass_and_what_the_radio_hears() {
    let page = Program::of("roof").page(&asked("time"));
    let (chart, wind) = chart_of(&page);
    assert_eq!((wind.len(), chart.every_seconds), (120, 360));
    let (lowest, highest) = lowest_and_highest(&wind);
    assert!(0.0 <= lowest && highest <= 15.0, "{lowest} to {highest}");
    assert_eq!(chart.limit.unwrap().at.as_f64(), Some(12.0));

    let rows = rows_of(&page);
    let station = rows.iter().find(|row| row.id == "station").unwrap();
    let runs = station.runs.as_ref().unwrap();
    let now = time::OffsetDateTime::now_utc();
    assert!(runs.from <= now && now < runs.until + time::Duration::seconds(5));
    assert_eq!((runs.until - runs.from).whole_minutes(), 92);

    let radio = &sheets_of(&page)[0];
    let lines: Vec<String> = radio.lines.iter().map(written).collect();
    assert_eq!(lines.len(), 6);
    let seconds = |line: &String| {
        let part = |at: usize| line[at..at + 2].parse::<i64>().unwrap();
        part(0) * 3600 + part(3) * 60 + part(6)
    };
    for pair in lines.windows(2) {
        let apart = (seconds(&pair[1]) - seconds(&pair[0])).rem_euclid(86_400);
        assert_eq!(apart, 10, "{pair:?}");
    }
    let marked: Vec<_> = (radio.lines.iter().zip(&lines))
        .filter(|(line, _)| line.mark.is_some())
        .collect();
    assert_eq!(marked.len(), 1);
    assert!(marked[0].1.contains("balloon R21 heard"), "{}", marked[0].1);
    // The wind stands out in each line, the warmth has its colour, and the balloon another.
    let inks = |line: &yapp_protocol::lines::Line| -> Vec<_> {
        line.text.iter().filter_map(|run| run.ink).collect()
    };
    use yapp_protocol::lines::Ink;
    for line in &radio.lines {
        let expected = match line.mark {
            Some(_) => vec![Ink::Soft, Ink::Purple],
            None => vec![Ink::Soft, Ink::Strong, Ink::Teal],
        };
        assert_eq!(inks(line), expected, "{}", written(line));
    }
}

/// As in the drawing, Tove and Sam looked up, and the button is the last thing on the page.
#[cfg(unix)]
#[test]
fn those_who_saw_the_station_are_counted() {
    let (page, ids) = pressed_as_in_the_story(&Program::of("roof"), "roof");
    assert_eq!(ids.len(), 2);
    let rows = rows_of(&page);
    let last = rows.iter().find(|row| row.id == "last").unwrap();
    assert_eq!(last.value.as_deref(), Some("2 saw it"));
    let buttons: Vec<_> = (page.iter())
        .filter_map(|block| match block {
            WidgetNode::Button { custom_id, .. } => Some(custom_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(buttons, ["saw"]);
    assert!(rows.iter().all(|row| row.button.is_none()));
}

/// As in the drawing: what's left of each thing, how it's doing, and what sold today.
#[cfg(unix)]
#[test]
fn the_shelf_says_whats_left_and_what_sold() {
    use yapp_protocol::panels::RowTone;
    let page = Program::of("shop").page(&asked("time"));
    let rows = rows_of(&page);
    let told: Vec<_> = (rows.iter())
        .map(|row| {
            let title = row.title.as_deref().unwrap();
            (title, row.value.as_deref().unwrap(), row.tone, row.bar)
        })
        .collect();
    assert_eq!(
        told,
        [
            ("Blue mugs", "6 left", Some(RowTone::Bad), Some(8)),
            ("Tea towels", "41 left", Some(RowTone::Good), Some(62)),
            (
                "Lantern posters",
                "18 left",
                Some(RowTone::Warning),
                Some(30)
            ),
            ("Sold today", "14", None, None),
        ]
    );
    let notes: Vec<_> = rows.iter().map(|row| row.note.as_deref()).collect();
    assert_eq!(notes[..3], [Some("About 3 days, at this pace"), None, None]);
    let more = notes[3].unwrap();
    assert!(more.starts_with("412 kr more than last "), "{more}");
    // Sending an order is a promise to somebody outside: it needs a person's yes, which no
    // plain button is.
    let presses = |block: &WidgetNode| matches!(block, WidgetNode::Button { .. });
    assert!(!page.iter().any(presses) && rows.iter().all(|row| row.button.is_none()));
}

/// Things sell while nobody looks, and a shelf that's empty is filled again: also after a week
/// in which the program didn't run.
#[cfg(unix)]
#[test]
fn the_shelf_empties_and_is_filled_again() {
    let shop = Program::of("shop");
    let left = |page: &[WidgetNode]| -> Vec<String> {
        let rows = rows_of(page).into_iter().take(3);
        rows.map(|row| row.value.unwrap()).collect()
    };
    let notes = |ago: f64, mugs: i32| {
        serde_json::json!({
            "sold_until": seconds_now() - ago, "next": 0, "day": "2020-01-01",
            "left": { "mugs": mugs, "towels": 41, "posters": 18 },
            "sold": 0, "money": 0, "days": {},
        })
    };
    // A towel, a poster, a towel and a mug went.
    let step = 24.0 * 3600.0 / 14.0;
    shop.remembers(&notes(4.5 * step, 1));
    let page = shop.page(&asked("time"));
    assert_eq!(left(&page), ["Sold out", "39 left", "17 left"]);
    // Asked again a moment later nothing sold twice.
    assert_eq!(left(&shop.page(&asked("time"))), left(&page));

    shop.remembers(&notes(7.0 * 24.0 * 3600.0, 6));
    let page = shop.page(&asked("time"));
    let sold: u32 = rows_of(&page)[3].value.as_ref().unwrap().parse().unwrap();
    assert!(sold <= 14, "{sold} today");
    assert!(left(&page).iter().all(|left| left != "0 left"));
}

/// Making one can stop halfway, and the next try makes a second of the name. Whichever is
/// listed first, the one whose program runs is shown, and the other stays as it was.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn of_two_panels_with_a_name_the_one_that_runs_is_shown(pool: PgPool) {
    let mut place = place(&pool, "northside").await;
    place.story.presses.clear();
    let (server, story) = (&place.address, &place.story);
    let mira = place.person("mira").await;
    let mut linked = Vec::new();
    for computer in ["gave up", "in the shed"] {
        let code = make_panel(server, story, "football", "Saturday", None)
            .await
            .unwrap();
        let computer = computer.to_owned();
        let trade = TradeCodeRequest { code, computer };
        let traded: TradeCodeResponse = mira.post(&["v1", "app-links"], &trade).await.unwrap();
        linked.push(traded);
    }
    let football = channel_named(&mira, story, "football").await.unwrap();
    let path = ["v1", "channels", &football.to_string(), "panels"];
    let there: PanelsResponse = mira.get(&path).await.unwrap();
    let last = there.panels.last().unwrap().installation_id;
    let runs = linked.iter().find(|l| l.installation_id == last).unwrap();

    let page = Panel::new("panel", async |_, _| Ok(PanelPage::new().text("Here")));
    let token = BotToken::new(runs.token.clone()).unwrap();
    let bot = Bot::new(Client::new(server, token).unwrap()).panel(&page);
    tokio::spawn(bot.run());
    let done = show_panel(server, story, "football", "Saturday").await;
    assert_eq!(done.unwrap(), 0);
    let there: PanelsResponse = mira.get(&path).await.unwrap();
    let states: Vec<_> = (there.panels.iter())
        .map(|p| (p.installation_id == last, p.state))
        .collect();
    assert_eq!(
        states,
        [(false, PanelState::Trying), (true, PanelState::Shown)]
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
    let code = make_panel(
        server,
        story,
        "football",
        "Saturday",
        Some("Team sheet".to_owned()),
    )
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
    // Tried again, as when something after it didn't work: what's pressed stays as it is.
    let again = show_panel(server, story, "football", "Saturday").await;
    assert_eq!(again.unwrap(), 0);
    let there: PanelsResponse = ada.get(&path).await.unwrap();
    assert_eq!(there.panels[0].title, "Saturday");
    assert_eq!(there.panels[0].bot.display_name, "Team sheet");
    assert_eq!(there.panels[0].state, PanelState::Shown);
    let all = async {
        while pressed.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(SOON, all).await.unwrap();
    assert_eq!(*pressed.lock().unwrap(), ["ada", "bo"]);
}
