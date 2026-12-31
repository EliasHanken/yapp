//! A bot that answers, against a real server: somebody uses its command, and a program that only
//! knows lines of JSON answers. Most of these register the app by hand; the last has YAPP make it.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use yapp_client_core::ClientHandle;
use yapp_protocol::making::MadeBotResponse;

use super::computer::Computer;
use super::e2e::{Env, PW, ask, eventually, origin, sign_in, told};
use super::link::Folder;

const COMMAND: &str = "[[commands]]\nname = \"plants\"\ndescription = \"Who needs water\"\n";
const EXAMPLE: [(&str, &str); 2] = [
    (
        "bot.toml",
        include_str!("../../../examples/bots/plants/bot.toml"),
    ),
    (
        "bot.py",
        include_str!("../../../examples/bots/plants/bot.py"),
    ),
];
/// Puts down all it was given: how it was started, what's in its environment and its input.
const NOSY: [(&str, &str); 2] = [
    (
        "bot.toml",
        "run = [\"sh\", \"bot.sh\", \"one part $(echo x > trap)\"]\n",
    ),
    (
        "bot.sh",
        "printf '%s\\n' \"$0\" \"$@\" > args; ps -o command= -p $$ >> args; env > env; cat > input\n\
         echo '{\"say\": \"Hi\"}'\n",
    ),
];

/// Bob writes `text` after its name.
async fn write(env: &Env, text: &str) {
    let channel = env.s.a_general;
    let commands = env.bob.commands(channel).await.unwrap();
    let command = commands.iter().find(|c| c.name == "plants").unwrap();
    let used = env.bob.use_command(channel, command, text, Vec::new(), 0);
    used.await.unwrap();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_example_answers_its_command(pool: PgPool) {
    let env = Env::with(pool, &["commands", "messages:write"], COMMAND, &EXAMPLE).await;
    let running = env.run().await;
    let answers = "It answers in YAPP.";
    eventually(answers, async || env.said().contains(answers)).await;
    write(&env, "add Basil every 3 days").await;
    env.told("I'll remember the basil").await;
    write(&env, "who needs water?").await;
    env.told("Nobody is thirsty today.").await;
    write(&env, "watered the basil").await;
    let thanks = "watered the basil. Thank you!";
    eventually(thanks, async || {
        env.chat().await.iter().any(|said| said.contains(thanks))
    })
    .await;
    // The maker's window is no place to read what people write.
    assert!(
        !env.said().to_lowercase().contains("basil"),
        "{}",
        env.said()
    );
    running.abort();
}

/// Its box isn't ticked: whoever asked gets the answer all the same.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_for_everyone_isnt_lost(pool: PgPool) {
    let env = Env::with(pool, &["commands"], COMMAND, &EXAMPLE).await;
    let running = env.run().await;
    write(&env, "add basil every 3 days").await;
    env.told("I'll remember the basil").await;
    write(&env, "watered basil").await;
    env.told("watered the basil. Thank you!").await;
    assert_eq!(env.chat().await, Vec::<String>::new());
    assert!(env.said().contains("only whoever asked gets it"));
    running.abort();
}

/// Never where a shell or a careless program would take it for something else.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_people_write_is_only_in_the_input(pool: PgPool) {
    let env = Env::with(pool, &["commands"], COMMAND, &NOSY).await;
    let running = env.run().await;
    let harm = "$(echo x > trap) `echo x > trap`; echo x > trap \"' & ZEBRA";
    write(&env, harm).await;
    env.told("Hi").await;
    let input = env.wrote("input");
    assert_eq!(input.lines().count(), 1, "{input}");
    let asked: serde_json::Value = serde_json::from_str(&input).unwrap();
    assert_eq!(asked["text"], harm);
    let args = env.wrote("args");
    assert!(args.contains("one part $(echo x > trap)"), "{args}");
    for given in [args, env.wrote("env")] {
        assert!(!given.is_empty() && !given.contains("ZEBRA"), "{given}");
    }
    assert!(!env.folder.path().join("trap").exists(), "a shell had it");
    running.abort();
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_bots_token_never_reaches_the_program(pool: PgPool) {
    let env = Env::with(pool, &["commands"], COMMAND, &NOSY).await;
    let running = env.run().await;
    write(&env, "hello").await;
    env.told("Hi").await;
    let token = env.app.token.trim();
    assert!(token.starts_with("yapp_b_"));
    for file in ["args", "env", "input"] {
        let given = env.wrote(file);
        assert!(!given.is_empty() && !given.contains(token), "{file}");
    }
    running.abort();
}

/// Its folder has a code for a panel: it says why nobody can write to it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bot_without_a_command_says_so(pool: PgPool) {
    let env = Env::with(pool, &["messages:write"], "", &EXAMPLE).await;
    let running = env.run().await;
    let why = "It has no command in YAPP";
    eventually(why, async || env.said().contains(why)).await;
    running.abort();
}

/// All of it: Alice makes the bot, links the folder with the code and tries it. Bob gets nothing
/// of it until she lets everyone use it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bot_yapp_made_is_its_makers_until_its_open(pool: PgPool) {
    let env = Env::with(pool, &["messages:write"], "", &EXAMPLE).await;
    let (channel, at) = (env.s.a_general, origin(&env.srv));
    let path = format!("/v1/channels/{channel}/bots/make");
    let plants = json!({ "name": "Plants", "writes": true, "proof": { "password": PW } });
    let made = ask(&env.http, &at, "POST", &env.alice, &path, plants).await;
    let made: MadeBotResponse = serde_json::from_value(made).unwrap();
    assert_eq!(made.command, "plants");
    let held = Folder::hold(env.folder.path(), Computer::somewhere()).unwrap();
    let link = held.link_to(&at, &made.link.code).await.unwrap();
    let running = env.start(held.client(&link).unwrap(), link).await;
    let answers = "It answers in YAPP.";
    eventually(answers, async || env.said().contains(answers)).await;

    let data = tempfile::tempdir().unwrap();
    let alice = sign_in(&at, data.path(), "alice").await;
    let write = async |who: &ClientHandle, text: &str| {
        let used = who.commands(channel).await.unwrap();
        let used = used.iter().find(|c| c.name == "plants").unwrap();
        let used = who.use_command(channel, used, text, Vec::new(), 0);
        used.await.unwrap();
    };
    write(&alice, "add Basil every 3 days").await;
    let remembers = "I'll remember the basil";
    let hears = async || told(&alice, channel).contains(remembers);
    eventually(remembers, hears).await;
    // This one is for everyone, and nobody but her has the bot yet.
    write(&alice, "watered the basil").await;
    let thanks = "watered the basil. Thank you!";
    let hears = async || told(&alice, channel).contains(thanks);
    eventually(thanks, hears).await;

    // Bob is offered nothing, and with everything Alice knows about it is refused.
    assert!(env.bob.commands(channel).await.unwrap().is_empty());
    let known = alice.commands(channel).await.unwrap();
    let guess = env
        .bob
        .use_command(channel, &known[0], "hello", Vec::new(), 0);
    assert!(guess.await.is_err());
    assert_eq!(told(&env.bob, channel), "");
    assert_eq!(env.chat().await, Vec::<String>::new());

    let path = format!("/v1/installations/{}/open", made.installation_id);
    ask(&env.http, &at, "POST", &env.alice, &path, Value::Null).await;
    let offered = async || !env.bob.commands(channel).await.unwrap().is_empty();
    eventually("Bob is offered it", offered).await;
    write(&env.bob, "watered the basil").await;
    let all = async || env.chat().await.iter().any(|said| said.contains(thanks));
    eventually(thanks, all).await;
    running.abort();
}

/// Answers at once, unless it's asked to hang.
const HANGS: [(&str, &str); 2] = [
    ("bot.toml", "run = [\"sh\", \"bot.sh\"]\n"),
    (
        "bot.sh",
        "read -r asked\ncase \"$asked\" in *hang*) sleep 200 ;; esac\necho '{\"say\": \"Hi\"}'\n",
    ),
];

/// One person writes as fast as the server lets them, for longer than the bot may answer in a
/// minute: whoever comes next still gets an answer.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_person_cant_use_up_the_bot(pool: PgPool) {
    let env = Env::with(pool.clone(), &["commands"], COMMAND, &HANGS).await;
    let running = env.run().await;
    let channel = env.s.a_general;
    let commands = env.bob.commands(channel).await.unwrap();
    let mut wrote = 0;
    let started = std::time::Instant::now();
    while wrote < 40 {
        let used = (env.bob).use_command(channel, &commands[0], "hello", Vec::new(), 0);
        match used.await {
            Ok(_) => wrote += 1,
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
        assert!(started.elapsed() < Duration::from_secs(50), "{wrote}");
    }
    let data = tempfile::tempdir().unwrap();
    let alice = sign_in(&origin(&env.srv), data.path(), "alice").await;
    let used = alice.use_command(channel, &commands[0], "hello", Vec::new(), 0);
    used.await.unwrap();
    eventually("Alice hears", async || told(&alice, channel) == "Hi").await;
    // Bob is told each at most once: that two of his wait, which may be early with answers after it,
    // and that it's enough for a minute.
    let waits = "SELECT count(*) FROM app_interactions WHERE answered_at IS NULL";
    eventually("all are answered", async || {
        let waiting: i64 = sqlx::query_scalar(waits).fetch_one(&pool).await.unwrap();
        waiting == 0
    })
    .await;
    let mut all: Vec<String> = Vec::new();
    let says = |all: &[String], words| all.iter().filter(|said| said.contains(words)).count();
    let told = |all: &[String]| (says(all, "Two of yours"), says(all, "in a minute"));
    let started = std::time::Instant::now();
    while told(&all) == (0, 0) || !env.bob.answer_cards(channel, true).is_empty() {
        // Only the newest few show: those before them once these are gone.
        let cards = env.bob.answer_cards(channel, true);
        for card in &cards {
            env.bob.dismiss_ephemeral(card.interaction_id);
        }
        all.splice(0..0, cards.into_iter().map(|card| card.message.body));
        assert!(started.elapsed() < Duration::from_secs(20), "{all:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (waiting, enough) = told(&all);
    assert!(waiting <= 1 && enough <= 1, "{all:?}");
    running.abort();
}

/// Only its maker can do something about it, and has the window that says why.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn when_it_breaks_its_maker_hears_where_to_look(pool: PgPool) {
    let broken = [HANGS[0], ("bot.sh", "exit 3\n")];
    let env = Env::with(pool, &["commands"], COMMAND, &broken).await;
    let running = env.run().await;
    let channel = env.s.a_general;
    let data = tempfile::tempdir().unwrap();
    let alice = sign_in(&origin(&env.srv), data.path(), "alice").await;
    let commands = alice.commands(channel).await.unwrap();
    let used = alice.use_command(channel, &commands[0], "hello", Vec::new(), 0);
    used.await.unwrap();
    eventually("Alice hears", async || {
        told(&alice, channel).contains("runs says why")
    })
    .await;
    write(&env, "hello").await;
    env.told(yapp_bot::WENT_WRONG).await;
    running.abort();
}

/// Everyone waits while it runs, so it's stopped after as long as `check` gives it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_program_that_hangs_doesnt_keep_the_rest_waiting(pool: PgPool) {
    let env = Env::with(pool, &["commands"], COMMAND, &HANGS).await;
    let running = env.run().await;
    write(&env, "hang").await;
    write(&env, "hello").await;
    tokio::time::sleep(Duration::from_secs(25)).await;
    env.told("Hi").await;
    running.abort();
}
