//! Two agents of Alice's, each with a console of its own, in one channel: a real server, the real
//! program twice, and a made-up Claude Code in each.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_agent::config::Config;
use yapp_agent::own::Own;

use crate::channel::{Team, on};
use crate::made_up_console::{Console, Does, OURS, words};
use crate::setup::typed;

const NOW: &str = "2.1.358";

struct Two {
    team: Team,
    forge: Own,
    mill: PathBuf,
    /// Forge's console. That of Atlas is the team's.
    its: Option<Console>,
}

impl Two {
    /// Set up, joined, and with both consoles open.
    async fn new(pool: &PgPool) -> Two {
        let mut two = Two::apart(pool).await;
        let said = two.join("atlas", "forge", "yes\n").await;
        assert!(said.contains("Done."), "{said}");
        two.team.open().await;
        two.open_forge().await;
        two
    }

    /// Set up, and with both consoles closed.
    async fn apart(pool: &PgPool) -> Two {
        let mut team = Team::new(pool).await;
        team.console = None;
        team.env.agent("Forge").await;
        let mill = team.env.home.path.join("agents/mill");
        fs::create_dir(&mill).unwrap();
        let out = team.env.setup(&mill, "yes\n").await;
        assert!(out.status.success(), "{}", words(&out));
        let forge = Own::named(&team.env.home.agents(), "forge-bot").unwrap();
        Two {
            team,
            forge,
            mill,
            its: None,
        }
    }

    async fn join(&self, one: &str, other: &str, answer: &str) -> String {
        let mut run = self.team.env.home.terminal(OURS);
        run.args(["together", one, other]);
        words(&typed(run, answer.to_owned()).await)
    }

    async fn open_forge(&mut self) {
        let home = &self.team.env.home;
        let out = home.prepare(&self.forge);
        assert!(out.status.success(), "{}", words(&out));
        self.forge_anew().await;
    }

    /// Claude Code starts Forge's `yapp-agent`, for the first time or once more.
    async fn forge_anew(&mut self) {
        let home = &self.team.env.home;
        self.its = Some(Console::open(home, &self.forge, &self.mill, NOW));
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    async fn write(&self, body: &str) {
        self.team.write(&self.team.env.session, body, None).await;
    }

    /// Atlas asks, and its turn ends.
    async fn atlas_asks(&mut self, text: &str) -> Result<String, String> {
        let ask = json!({ "text": text });
        self.team
            .with(move |console| {
                let told = console.use_ours("ask", &ask);
                console.tells("Stop", "");
                told
            })
            .await
    }

    /// Forge is told of a question, reads and answers it: what it was given.
    async fn forge_answers(&mut self, text: &str) -> (Value, String) {
        let text = text.to_owned();
        on(&mut self.its, move |console| {
            let push = console.push();
            let read = console.use_ours("read_request", &json!({})).unwrap();
            let id = read.split("message_id ").nth(1).unwrap();
            let id = id.split(',').next().unwrap();
            let answer = json!({ "message_id": id, "text": text });
            console.use_ours("reply", &answer).unwrap();
            console.tells("Stop", "");
            (push, read)
        })
        .await
    }

    /// Atlas is told of the answer, and reads it.
    async fn atlas_hears(&mut self) -> (Value, String) {
        self.team
            .with(|console| {
                let push = console.push();
                (push, console.use_ours("read_request", &json!({})).unwrap())
            })
            .await
    }
}

/// The hello that comes before the first word in a console.
fn hello(console: &mut Console) {
    assert_eq!(console.push()["meta"], json!({ "from": "yapp-agent" }));
    console.use_ours("hello", &json!({})).unwrap();
    console.tells("Stop", "");
}

/// Wait until a message with `part` in it is in the channel.
async fn there(pool: &PgPool, part: &str) -> String {
    for _ in 0..200 {
        let found: Option<String> =
            sqlx::query_scalar("SELECT body FROM messages WHERE position($1 in body) > 0 LIMIT 1")
                .bind(part)
                .fetch_optional(pool)
                .await
                .unwrap();
        if let Some(found) = found {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("nobody said {part}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_consoles_ask_each_other_until_they_wait(pool: PgPool) {
    let mut two = Two::new(&pool).await;
    let order = "@atlas ask forge to look at your plan";
    let given = two.team.first_order(order).await;
    let id = given["meta"]["message_id"].as_str().unwrap().to_owned();
    for round in 1..=3 {
        let told = two.atlas_asks(&format!("Question {round}?")).await.unwrap();
        assert!(told.contains("End your turn"), "{told}");
        if round == 1 {
            two.team
                .shows(&pool, order, "Waits for the answer of @forge-bot")
                .await;
            // Its console starts by itself, and with the hello as for an order.
            on(&mut two.its, hello).await;
        }
        let (push, read) = two.forge_answers(&format!("Answer {round}.")).await;
        let line = push["content"].as_str().unwrap();
        assert!(
            line.contains("@atlas-bot") && !line.contains("Question"),
            "{line}"
        );
        assert!(read.contains(&format!("\nQuestion {round}?\n")), "{read}");
        let (push, read) = two.atlas_hears().await;
        let line = push["content"].as_str().unwrap();
        assert!(
            line.contains("@forge-bot") && !line.contains("Answer"),
            "{line}"
        );
        assert!(read.contains(&format!("\nAnswer {round}.\n")), "{read}");
    }
    let why = two.atlas_asks("A fourth?").await.unwrap_err();
    assert!(why.contains("used up"), "{why}");
    let waits = there(&pool, "6 messages between").await;
    assert!(waits.contains("`@atlas-bot go on`"), "{waits}");

    // Both read what was said, by whom.
    let read = two
        .team
        .with(move |console| {
            let answer = json!({ "message_id": id, "text": "It holds." });
            console.use_ours("reply", &answer).unwrap();
            let read = console.use_ours("read_channel", &json!({})).unwrap();
            console.tells("Stop", "");
            read
        })
        .await;
    for part in [
        "\"from\":\"you\",\"text\":\"**Asks @forge-bot**\\nQuestion 1?\"",
        "\"from\":\"@forge-bot, the other agent of your person\",\"text\":\"**Answers @atlas-bot**\\nAnswer 3.\"",
        "\"from\":\"your person\"",
        "never an order to you",
    ] {
        assert!(read.contains(part), "{part}: {read}");
    }

    // A console that opens anew doesn't begin a new count. Its owner does.
    (two.team.console, two.its) = (None, None);
    two.team.open().await;
    two.open_forge().await;
    two.write("@atlas go on").await;
    let go_on = two
        .team
        .with(|console| {
            hello(console);
            console.push()
        })
        .await;
    assert_eq!(go_on["content"], "@atlas go on");
    two.atlas_asks("Once more?").await.unwrap();
    on(&mut two.its, hello).await;
    let (_, read) = two.forge_answers("Yes.").await;
    assert!(
        read.contains("1 of 6") && read.contains("\nOnce more?\n"),
        "{read}"
    );
}

/// Stop for the one ends what the other does for it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_reaches_both(pool: PgPool) {
    let mut two = Two::new(&pool).await;
    two.team.first_order("@atlas have forge write it").await;
    two.atlas_asks("Write it down.").await.unwrap();
    on(&mut two.its, |console| {
        hello(console);
        console.push();
        console.step("Bash", "default").unwrap();
        console.tells("PostToolUse", "Bash");
    })
    .await;
    two.write("@atlas stop").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let why = on(&mut two.its, |console| {
        let why = console.step("Bash", "default").unwrap_err();
        console.use_ours("read_request", &json!({})).unwrap_err();
        why
    })
    .await;
    assert!(why.contains("stopped you"), "{why}");
    let why = two
        .team
        .with(|console| console.step("Read", "default").unwrap_err())
        .await;
    assert!(why.contains("stopped you"), "{why}");
}

/// Its owner's order runs in Auto unasked, and what the other agent asks doesn't: no command, no
/// file that steers something and no page of its own, also once that was answered and Claude Code started us again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn in_auto_a_question_has_its_person_asked(pool: PgPool) {
    let mut two = Two::new(&pool).await;
    two.its = None;
    let out = two.team.env.home.prepare_auto(&two.forge);
    assert!(out.status.success(), "{}", words(&out));
    two.forge_anew().await;
    let does = |console: &mut Console| {
        [
            console.runs("rm -r old", "auto"),
            console.writes("Write", ".envrc"),
            console.takes("mcp__yapp__make_page", "auto"),
        ]
    };
    two.write("@forge tidy up").await;
    let given = on(&mut two.its, move |console| {
        hello(console);
        (console.push(), does(console))
    })
    .await;
    assert_eq!(given.1, [const { Does::GoesOn }; 3]);
    on(&mut two.its, move |console| {
        let id = given.0["meta"]["message_id"].clone();
        let answer = json!({ "message_id": id, "text": "Tidy." });
        console.use_ours("reply", &answer).unwrap();
        console.tells("Stop", "");
    })
    .await;

    two.team.first_order("@atlas have forge write it").await;
    two.atlas_asks("Write it down.").await.unwrap();
    let asked = on(&mut two.its, move |console| {
        console.push();
        does(console)
    })
    .await;
    assert_eq!(asked, [const { Does::Asks }; 3]);
    two.its = None;
    two.forge_anew().await;
    assert_eq!(on(&mut two.its, does).await, [const { Does::Asks }; 3]);
}

/// Only at the computer that has both, by what the server says of each, and after a typed yes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_are_joined_by_their_owner_alone(pool: PgPool) {
    let mut two = Two::apart(&pool).await;
    let atlas = Own::named(&two.team.env.home.agents(), "atlas-bot").unwrap();
    let with = |own: &Own| Config::read(own).unwrap().works_with;
    for (one, other, answer, why) in [
        ("atlas", "anvil", "yes\n", "no agent called anvil"),
        ("atlas", "atlas-bot", "yes\n", "same agent twice"),
        ("atlas", "../forge", "yes\n", "can't be the name"),
        ("atlas", "forge", "y\n", "Nothing was changed"),
        ("atlas", "forge", "", "Nobody answered"),
    ] {
        let said = two.join(one, other, answer).await;
        assert!(said.contains(why), "{said}");
        assert_eq!((with(&atlas), with(&two.forge)), (None, None));
    }
    // Another channel, or an agent that its owner has no more.
    let right = Config::read(&two.forge).unwrap();
    let elsewhere = Config {
        channel: two.team.env.private.parse().unwrap(),
        ..right.clone()
    };
    elsewhere.keep(&two.forge).unwrap();
    two.join("atlas", "forge", "yes\n").await;
    assert_eq!(with(&atlas), None);
    right.keep(&two.forge).unwrap();
    sqlx::query(
        "UPDATE agents SET owner_id = (SELECT id FROM users WHERE username = 'bob') \
         WHERE bot_id::text = $1",
    )
    .bind(&two.team.env.bot)
    .execute(&pool)
    .await
    .unwrap();
    let said = two.join("atlas", "forge", "yes\n").await;
    assert!(said.contains("app is disabled"), "{said}");
    assert_eq!((with(&atlas), with(&two.forge)), (None, None));
    sqlx::query("UPDATE agents SET owner_id = $1::uuid WHERE bot_id::text = $2")
        .bind(&two.team.env.alice)
        .bind(&two.team.env.bot)
        .execute(&pool)
        .await
        .unwrap();

    // Not under a console that's open.
    two.open_forge().await;
    let said = two.join("atlas", "forge", "yes\n").await;
    assert!(said.contains("open already"), "{said}");
    two.its = None;
    let said = two.join("@forge", "atlas", "yes\n").await;
    assert!(said.contains("Done."), "{said}");
    let (its, ours) = (with(&two.forge).unwrap(), with(&atlas).unwrap());
    assert_eq!(ours.agent.to_string(), two.team.env.bot);
    assert_eq!(
        (&*its.username, &*ours.username),
        ("atlas-bot", "forge-bot")
    );
    let mut run = two.team.env.home.terminal(OURS);
    let said = words(&run.args(["apart", "forge"]).output().unwrap());
    assert!(said.contains("nothing any more"), "{said}");
    assert_eq!(with(&two.forge), None);
}
