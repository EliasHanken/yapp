//! A bot that answers, against a real server: somebody uses its command, and a program that only
//! knows lines of JSON answers. The app is registered by hand here: YAPP makes none of these yet.

use sqlx::PgPool;

use super::e2e::{Env, eventually};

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
