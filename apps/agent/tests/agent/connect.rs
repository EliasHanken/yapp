//! `yapp-agent connect` against a real server, with a made-up Claude Code. It keeps its secrets in
//! files here: no test touches a real keychain.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;
use sqlx::PgPool;
use yapp_agent::config::Config;
use yapp_agent::keep::{Keep, Place};
use yapp_agent::key::Fingerprint;
use yapp_agent::level;
use yapp_agent::own::Own;
use yapp_agent::tool::Pays;
use yapp_agent::trust::Trust;

use crate::made_up_console::{OURS, words};
use crate::setup::{Env, PW, typed, typed_after};

pub const KEY: &str = r#"{"loggedIn": true, "authMethod": "api_key"}"#;

impl Env {
    /// A new agent of Alice's: the code for it.
    pub async fn new_agent(&self, name: &str) -> String {
        let agents = format!("/v1/workspaces/{}/agents", self.ws);
        let made = json!({ "name": name, "password": PW,
            "scopes": ["docs:read", "docs:write", "messages:read", "messages:write"] });
        let made = self.ask(&agents, &made).await;
        made["link"]["code"].as_str().unwrap().to_owned()
    }

    /// As a careful one, where that's asked.
    pub async fn connect(&self, line: &str, folder: &Path, typed_in: &str) -> (bool, String) {
        let careful = if level::IS_HERE { "2\n" } else { "" };
        self.connect_as(line, folder, &format!("{careful}{typed_in}"))
            .await
    }

    pub async fn connect_as(&self, line: &str, folder: &Path, typed_in: &str) -> (bool, String) {
        let out = typed(self.to_connect(line, folder), typed_in.to_owned()).await;
        (out.status.success(), words(&out))
    }

    fn to_connect(&self, line: &str, folder: &Path) -> Command {
        let mut run = self.home.terminal(OURS);
        run.args(["connect", "--keep-in-a-file", "--channel", &self.general])
            .arg(format!("{}/{line}", self.at()))
            .current_dir(folder);
        run
    }

    pub fn own_of(&self, name: &str) -> Own {
        Own::named(&self.home.agents(), name).unwrap()
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_line_connects_an_agent(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let code = env.new_agent("Forge").await;
    let owner_key = Fingerprint::of("test", b"alice");
    let shop = env.home.shop();
    let (well, said) = env
        .connect(&format!("{code}-{owner_key}"), &shop, "m\ny\n")
        .await;
    assert!(well, "{said}");
    let (first, _) = said.split_once("Go on?").unwrap();
    assert!(first.lines().count() < 12, "{said}");
    // Its walls weren't tried yet.
    assert!(!first.contains("other files"), "{said}");
    // Elsewhere the system can have some of its own.
    let shut = "as they lie in your home folder: node, npm.";
    assert!(first.contains(shut) || !cfg!(target_os = "macos"), "{said}");
    let (shown, after) = said.rsplit_once("Go on?").unwrap();
    let key = owner_key.to_string();
    for part in [
        "Forge",
        "@alice",
        shop.to_str().unwrap(),
        "2.1.358",
        &env.general,
        &key,
    ] {
        assert!(shown.contains(part), "{part}: {said}");
    }
    // It doesn't say that it was compared.
    assert!(shown.contains("nothing was compared"), "{said}");

    // It isn't one of those that ask each other in their consoles.
    let mut run = env.home.terminal(OURS);
    run.args(["together", "forge", "forge"]);
    let together = typed(run, String::new()).await;
    assert!(words(&together).contains("an agent that you connected"));

    let own = env.own_of("forge-bot");
    let config = Config::read(&own).unwrap();
    assert_eq!(
        (config.owner.to_string(), &config.folder),
        (env.alice.clone(), &shop)
    );
    let ai = config.ai.unwrap();
    assert_eq!((&*ai.tool, ai.pays), ("claude", Pays::Key));
    assert_eq!(ai.program, env.home.path.join("bin/claude"));
    assert_eq!(ai.pause_without_server, 10);
    // Before the yes it says what's so today, and not more.
    assert!(shown.contains("For now it only reads"), "{said}");
    let keep = Keep::at(&own, Place::File).unwrap();
    let token = keep.token().unwrap();
    assert!(
        !said.contains(token.expose()) && !said.contains(&code),
        "{said}"
    );
    let its_key = keep.key().unwrap().fingerprint().to_string();
    assert!(after.contains(&its_key), "{said}");
    let trust = Trust::read(&own).unwrap();
    assert_eq!(
        (trust.owner_key, trust.wants_signatures),
        (Some(key), false)
    );
    // What it fetched was told before the yes, and npm got no more than it needs.
    assert!(shown.contains("claude-agent-acp 0.120.1"), "{said}");
    let npm = |what: &str| env.home.claude_saw(what).unwrap();
    let args = npm("npm-args");
    for arg in ["ci", "--ignore-scripts", "--omit=optional"] {
        assert!(args.lines().any(|one| one == arg), "{args}");
    }
    assert!(npm("npm-env").contains("npm_config_userconfig="));
    let left = fs::read_dir(env.home.agents()).unwrap();
    let left = left.map(|one| one.unwrap().file_name().into_string().unwrap());
    let mut left: Vec<_> = left.collect();
    left.sort();
    assert_eq!(left, [".bridge", "forge-bot"]);
    // Nothing of ours is in the project.
    assert_eq!(fs::read_dir(&shop).unwrap().count(), 0);

    // The code is good once.
    let (well, said) = env.connect(&code, &shop, "y\n").await;
    assert!(!well, "{said}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_agent_has_its_own_folder_and_things(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let shop = env.home.shop();
    let (well, said) = env
        .connect(&env.new_agent("Forge").await, &shop, "y\n")
        .await;
    assert!(well, "{said}");
    for (name, taken) in [("Nova", shop.clone()), ("Luna", shop.join("inside"))] {
        fs::create_dir_all(&taken).unwrap();
        let (well, said) = env.connect(&env.new_agent(name).await, &taken, "y\n").await;
        assert!(!well && said.contains("Another of your agents"), "{said}");
    }
    let other = env.home.path.join("agents/other");
    fs::create_dir(&other).unwrap();
    let (well, said) = env
        .connect(&env.new_agent("Vega").await, &other, "y\n")
        .await;
    assert!(well, "{said}");
    let key = |name: &str| {
        let keep = Keep::at(&env.own_of(name), Place::File).unwrap();
        keep.key().unwrap().fingerprint()
    };
    assert_ne!(key("forge-bot"), key("vega-bot"));
    assert_eq!(Config::read(&env.own_of("vega-bot")).unwrap().folder, other);
}

/// What's wrong here is said before the code is spent, and a no leaves nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_connect_refuses_leaves_nothing_behind(pool: PgPool) {
    let env = Env::new(&pool).await;
    let shop = env.home.shop();
    let code = env.new_agent("Forge").await;
    let refused = async |folder: &Path, typed: &str, why: &str| {
        let (well, said) = env.connect(&code, folder, typed).await;
        assert!(!well && said.contains(why), "{why}: {said}");
        assert!(!env.own_of("forge-bot").path().exists(), "{why}");
    };
    env.home
        .claude_is_signed_in(r#"{"loggedIn": false, "authMethod": "none"}"#);
    refused(&shop, "y\n", "isn't signed in").await;
    env.home.claude_is_signed_in("something new");
    refused(&shop, "what?\n", "neither of the two").await;
    env.home.claude_is_signed_in(KEY);
    refused(&env.home.path, "y\n", "your home folder").await;
    fs::create_dir(shop.join(".claude")).unwrap();
    fs::write(shop.join(".claude/settings.local.json"), "{}").unwrap();
    refused(&shop, "y\n", "settings of its own").await;
    fs::remove_dir_all(shop.join(".claude")).unwrap();
    env.home.claude_is("2.1.340 (Claude Code)");
    refused(&shop, "y\n", "2.1.341").await;
    env.home.claude_is("2.1.358 (Claude Code)");
    let node = |version: &str| fs::write(env.home.path.join("bin/node-version"), version);
    node("v20.9.0\n").unwrap();
    refused(&shop, "y\n", "Node.js 22").await;
    node("v22.0.0\n").unwrap();
    // The code was still good after all these, and now it isn't.
    let tokens = async || {
        let all = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bot_tokens");
        all.fetch_one(&pool).await.unwrap()
    };
    let before = tokens().await;
    refused(&shop, "no\n", "Nothing was set up").await;
    // What the server gave for it is no good either.
    assert_eq!(tokens().await, before);
    refused(&shop, "y\n", "").await;
}

/// Ctrl+C at the question is a no too.
#[cfg(unix)]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_token_ends_with_connect_when_that_is_ended(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let tokens = async || {
        let all = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bot_tokens");
        all.fetch_one(&pool).await.unwrap()
    };
    let before = tokens().await;
    let mut run = env.to_connect(&env.new_agent("Forge").await, &env.home.shop());
    run.stdin(Stdio::piped()).stdout(Stdio::piped());
    let asked = tokio::task::spawn_blocking(move || {
        let mut run = run.spawn().unwrap();
        // As a careful one, where that's asked first.
        if level::IS_HERE {
            run.stdin.as_mut().unwrap().write_all(b"2\n").unwrap();
        }
        let (mut said, mut byte) = (Vec::new(), [0]);
        while !said.ends_with(b"for more] ") {
            let read = run.stdout.as_mut().unwrap().read(&mut byte).unwrap();
            assert_eq!(read, 1, "{}", String::from_utf8_lossy(&said));
            said.extend(byte);
        }
        run
    });
    let mut run = asked.await.unwrap();
    assert_eq!(tokens().await, before + 1);
    let mut kill = Command::new("kill");
    let killed = kill.args(["-INT", &run.id().to_string()]).status();
    assert!(killed.unwrap().success());
    // `wait` would close the keyboard, which is another no.
    let _keyboard = run.stdin.take();
    let ended = tokio::task::spawn_blocking(move || run.wait().unwrap());
    let ended = tokio::time::timeout(Duration::from_secs(30), ended).await;
    assert_eq!(ended.unwrap().unwrap().code(), Some(130));
    assert_eq!(tokens().await, before);
    assert!(!env.own_of("forge-bot").path().exists());
}

/// Other bytes than those we know are no bridge, and nothing of it stays.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bridge_that_isnt_the_one_we_know_is_none(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let fails = env.home.path.join("bin/npm-fails");
    fs::write(&fails, "").unwrap();
    let shop = env.home.shop();
    let line = env.new_agent("Forge").await;
    let (well, said) = env.connect(&line, &shop, "y\n").await;
    assert!(!well && said.contains("EINTEGRITY"), "{said}");
    let works = "SELECT count(*) FROM bot_tokens t JOIN app_installations i \
        ON i.id = t.installation_id JOIN users u ON u.id = i.bot_id WHERE u.username = 'forge-bot'";
    let works: i64 = sqlx::query_scalar(works).fetch_one(&pool).await.unwrap();
    assert_eq!(works, 0, "its token outlived the failure");
    assert_eq!(fs::read_dir(env.home.agents()).unwrap().count(), 0);
    fs::remove_file(&fails).unwrap();
    let line = env.new_agent("Vega").await;
    let (well, said) = env.connect(&line, &shop, "y\n").await;
    assert!(well, "{said}");
}

/// Whoever makes the lines can't talk an agent out of what its person decided here.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn connected_anew_it_trusts_no_more_than_before(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let shop = env.home.shop();
    let one = Fingerprint::of("test", b"one");
    let two = Fingerprint::of("test", b"two");
    let own = env.own_of("atlas-bot");
    let (well, said) = env
        .connect(&format!("{}-{one}", env.code().await), &shop, "y\n")
        .await;
    assert!(well && !said.contains("another key"), "{said}");
    let mut trust = Trust::read(&own).unwrap();
    trust.wants_signatures = true;
    trust.keep(&own).unwrap();
    // A line without a key takes none away.
    let (well, said) = env.connect(&env.code().await, &shop, "y\n").await;
    assert!(well && said.contains("This replaces"), "{said}");
    assert_eq!(Trust::read(&own).unwrap(), trust);
    let (_, said) = env
        .connect(&format!("{}-{two}", env.code().await), &shop, "n\n")
        .await;
    assert!(
        said.contains("another key of yours than the last time"),
        "{said}"
    );
    assert_eq!(Trust::read(&own).unwrap(), trust);
    // Its old token ended with the line, which it says before the question and after the no.
    let (asked, after) = said.rsplit_once("Go on?").unwrap();
    assert!(
        asked.contains("without a yes it needs a new line too"),
        "{said}"
    );
    assert!(
        after.contains("The agent that was here has no token any more"),
        "{said}"
    );
}

/// Something in the way while it's written.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_agent_thats_written_in_part_says_so_and_has_no_token(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let shop = env.home.shop();
    let own = env.own_of("forge-bot");
    let line = env.new_agent("Forge").await;
    fs::create_dir_all(own.start().join("in-the-way")).unwrap();
    let (well, said) = env.connect(&line, &shop, "y\n").await;
    assert!(
        !well && said.contains("isn't set up, or not all of it"),
        "{said}"
    );
    let works = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM bot_tokens t JOIN app_installations i ON i.id = t.installation_id \
         JOIN users u ON u.id = i.bot_id WHERE u.username = 'forge-bot'",
    );
    assert_eq!(works.fetch_one(&pool).await.unwrap(), 0);
}

/// Its owner turned its tabs off. Set up and connected anew it says so, and they stay off. Settings that
/// can't be read are no yes either: nothing starts with them, and nothing is written over them.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn set_up_or_connected_anew_its_tabs_stay_off(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let (shop, own) = (env.home.shop(), env.own_of("atlas-bot"));
    let first = env.setup(&shop, "yes\n").await;
    assert!(first.status.success(), "{}", words(&first));
    assert!(Config::read(&own).unwrap().tabs);
    let mut off = env.home.terminal(OURS);
    let off = off.args(["tabs", "atlas-bot", "--off"]).output().unwrap();
    assert!(off.status.success(), "{}", words(&off));

    let says = "Its jobs have no tabs in the channel, as before";
    let anew = env.setup(&shop, "yes\n").await;
    assert!(anew.status.success() && words(&anew).contains(says));
    assert!(!Config::read(&own).unwrap().tabs);
    // Nor does it go on longer without its server than its owner wants.
    for pause in [10, 3] {
        let (well, said) = env.connect(&env.code().await, &shop, "y\n").await;
        assert!(well && said.contains(says), "{said}");
        let mut config = Config::read(&own).unwrap();
        assert!(!config.tabs);
        let ai = config.ai.as_mut().unwrap();
        assert_eq!(ai.pause_without_server, pause);
        ai.pause_without_server = 3;
        config.keep(&own).unwrap();
    }

    let broken = "tabs = maybe\n";
    std::fs::write(own.config(), broken).unwrap();
    let anew = env.setup(&shop, "yes\n").await;
    let (well, said) = env.connect(&env.code().await, &shop, "y\n").await;
    assert!(!anew.status.success() && !well);
    let run = env.home.terminal(OURS).arg("run").output().unwrap();
    assert!(!run.status.success());
    for said in [words(&anew), said, words(&run)] {
        assert!(said.contains("doesn't read right"), "{said}");
    }
    assert_eq!(std::fs::read_to_string(own.config()).unwrap(), broken);
}

/// Its owner says no in another window, while this one waits for a yes to everything else.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_no_to_its_tabs_counts_while_it_asks(pool: PgPool) {
    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    let (shop, own) = (env.home.shop(), env.own_of("atlas-bot"));
    let first = env.setup(&shop, "yes\n").await;
    assert!(first.status.success(), "{}", words(&first));
    let connects = env.to_connect(&env.code().await, &shop);
    for (run, question, yes) in [
        (env.to_set_up(&shop), "Type yes to set it up:", "yes\n"),
        match level::IS_HERE {
            true => (connects, "1 or 2? [2]", "2\ny\n"),
            false => (connects, "Go on? [y/N, m for more]", "y\n"),
        },
    ] {
        let mut config = Config::read(&own).unwrap();
        config.tabs = true;
        config.keep(&own).unwrap();
        let mut off = env.home.terminal(OURS);
        off.args(["tabs", "atlas-bot", "--off"]);
        let says_no = move || {
            let off = off.output().unwrap();
            assert!(off.status.success(), "{}", words(&off));
        };
        let said = typed_after(run, question, says_no, yes).await;
        assert!(said.status.success(), "{}", words(&said));
        assert!(!Config::read(&own).unwrap().tabs, "{question}");
    }
}

/// Enter alone gives a careful one, and its person hears before that what the other can cost.
#[cfg(target_os = "macos")]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_agent_is_what_its_person_chose(pool: PgPool) {
    use yapp_agent::level::Level;

    let env = Env::new(&pool).await;
    env.home.claude_is_signed_in(KEY);
    for (name, typed, level) in [
        ("Forge", "\ny\n", Level::Careful),
        ("Vega", "1\ny\n", Level::Builder),
        ("Rigel", "2\ny\n", Level::Careful),
    ] {
        let shop = env.home.path.join("agents").join(name);
        std::fs::create_dir_all(&shop).unwrap();
        let (well, said) = env
            .connect_as(&env.new_agent(name).await, &shop, typed)
            .await;
        assert!(well, "{said}");
        let own = env.own_of(&format!("{}-bot", name.to_lowercase()));
        let ai = Config::read(&own).unwrap().ai.unwrap();
        assert_eq!(ai.level, Some(level), "{said}");
        let (asked, _) = said.split_once("1 or 2?").unwrap();
        for part in [
            "asks before it does anything outside",
            "others may ask it",
            ".env",
        ] {
            assert!(asked.contains(part), "{said}");
        }
        // Nothing was tried here yet, so that's what it is for now.
        let builder = said.contains("yapp-agent check --builder");
        assert_eq!(builder, level == Level::Builder, "{said}");
    }
    let shop = env.home.path.join("agents/Lyra");
    std::fs::create_dir_all(&shop).unwrap();
    let (well, said) = env
        .connect_as(&env.new_agent("Lyra").await, &shop, "yes\ny\n")
        .await;
    assert!(!well && said.contains("neither of the two"), "{said}");
    assert!(!env.own_of("lyra-bot").config().exists());
}
