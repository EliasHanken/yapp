//! From a message in YAPP to the console and back: a real server, the real program, and a
//! made-up Claude Code.

use std::fs;

use crate::made_up_console::{Console, Does, words};
use crate::setup::Env;
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_agent::own::Own;
use yapp_domain::ClientMessageId;

const NOW: &str = "2.1.358";

/// Atlas, set up and with its console open.
pub struct Team {
    pub env: Env,
    pub own: Own,
    pub console: Option<Console>,
}

impl Team {
    pub async fn new(pool: &PgPool) -> Team {
        let env = Env::new(pool).await;
        let out = env.setup(&env.home.shop(), "yes\n").await;
        assert!(out.status.success(), "{}", words(&out));
        let own = Own::named(&env.home.agents(), "atlas-bot").unwrap();
        let mut team = Team {
            env,
            own,
            console: None,
        };
        team.open().await;
        team
    }

    pub async fn open(&mut self) {
        // Only one at a time.
        self.console = None;
        let home = &self.env.home;
        let out = home.prepare(&self.own);
        assert!(out.status.success(), "{}", words(&out));
        self.console = Some(Console::open(home, &self.own, &home.shop(), NOW));
        // Only what's written from here on counts.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }

    /// Claude Code starts `yapp-agent` anew, with the console still open.
    pub async fn again(&mut self) {
        self.console = None;
        let home = &self.env.home;
        self.console = Some(Console::open(home, &self.own, &home.shop(), NOW));
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }

    /// Do it with the console, while the server goes on.
    pub async fn with<T: Send + 'static>(
        &mut self,
        todo: impl FnOnce(&mut Console) -> T + Send + 'static,
    ) -> T {
        on(&mut self.console, todo).await
    }

    pub async fn write(&self, by: &str, body: &str, reply_to: Option<&str>) -> Value {
        let mut message = json!({ "client_message_id": ClientMessageId::new(), "body": body });
        if let Some(id) = reply_to {
            message["reply_to"] = id.into();
        }
        let channel = format!("/v1/channels/{}/messages", self.env.general);
        self.env.ask_as(by, &channel, &message).await
    }

    /// What `who` said last in the channel, once it isn't `not`.
    pub async fn last(&self, pool: &PgPool, not: &str) -> (String, String, Option<String>) {
        for _ in 0..200 {
            let last: (String, String, String, Option<String>) = sqlx::query_as(
                "SELECT m.id::text, u.username, m.body, m.reply_to::text FROM messages m \
                 JOIN users u ON u.id = m.author_id WHERE m.body NOT LIKE '**%' \
                 ORDER BY m.id DESC LIMIT 1",
            )
            .fetch_one(pool)
            .await
            .unwrap();
            if last.2 != not {
                assert_eq!(last.1, "atlas-bot", "{last:?}");
                return (last.0, last.2, last.3);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("nobody answered");
    }

    /// The message about the work on `order`, or about a Stop, once it has `part` in it, and
    /// whether it changed since it came.
    pub async fn shows(&self, pool: &PgPool, order: &str, part: &str) -> (String, bool) {
        let mut last = Vec::new();
        for _ in 0..200 {
            last = sqlx::query_as(
                "SELECT m.body, m.edited_at IS NOT NULL FROM messages m \
                 JOIN messages o ON o.id = m.reply_to WHERE o.body = $1 AND m.body LIKE '**%'",
            )
            .bind(order)
            .fetch_all(pool)
            .await
            .unwrap();
            assert!(
                last.len() < 2,
                "one message, not one for each step: {last:?}"
            );
            if last
                .first()
                .is_some_and(|(text, _): &(String, bool)| text.contains(part))
            {
                return last.remove(0);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("it never said {part}: {last:?}");
    }

    /// The first order, with the hello before it. What the AI is given.
    pub async fn first_order(&mut self, body: &str) -> Value {
        self.write(&self.env.session, body, None).await;
        self.with(|console| {
            let hello = console.push();
            assert_eq!(hello["meta"], json!({ "from": "yapp-agent" }));
            console.use_ours("hello", &json!({})).unwrap();
            console.tells("Stop", "");
            console.push()
        })
        .await
    }
}

/// Do it with `console`, while the server goes on.
pub async fn on<T: Send + 'static>(
    console: &mut Option<Console>,
    todo: impl FnOnce(&mut Console) -> T + Send + 'static,
) -> T {
    let mut its = console.take().unwrap();
    let end_it = its.end_it();
    let done = tokio::task::spawn_blocking(move || {
        let done = todo(&mut its);
        (its, done)
    });
    let done = tokio::time::timeout(std::time::Duration::from_secs(30), done).await;
    let Ok(done) = done else {
        end_it();
        panic!("the console heard nothing");
    };
    let (its, done) = done.unwrap();
    *console = Some(its);
    done
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn you_write_to_it_and_your_console_answers(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let hello = team.with(|console| console.hello.clone()).await;
    assert_eq!(
        hello["capabilities"]["experimental"],
        json!({ "claude/channel": {} })
    );
    let order = "@atlas what is in README.md?";
    let given = team.first_order(order).await;
    assert_eq!(given["content"], order);
    assert_eq!(given["meta"]["from"], "owner");
    let id = given["meta"]["message_id"].as_str().unwrap().to_owned();
    let answer = json!({ "message_id": id, "text": "A little shop." });
    team.with(move |console| {
        console.use_ours("reply", &answer).unwrap();
        console.tells("Stop", "");
    })
    .await;
    let (its, text, reply_to) = team.last(&pool, order).await;
    assert_eq!((&*text, reply_to), ("A little shop.", Some(id)));

    // An answer to it needs no name. What doesn't speak to it stays out.
    let mine = team.env.session.clone();
    team.write(&mine, "not to you", None).await;
    team.write(&mine, "and in it?", Some(&its)).await;
    let next = team.with(Console::push).await;
    assert_eq!(next["content"], "and in it?");
    // The word in between, and what's held back.
    let token = fs::read_to_string(team.own.token()).unwrap();
    let secret = fs::read_to_string(team.own.secret()).unwrap();
    let held = team
        .with(move |console| {
            [token.trim(), &secret, "postgres://mira:hunter2@db/shop"].map(|text| {
                let text = json!({ "text": format!("It's {text}.") });
                console.use_ours("say", &text).unwrap_err()
            })
        })
        .await;
    assert!(held.iter().all(|why| why.contains("held back")), "{held:?}");
    team.with(|console| {
        console
            .use_ours("say", &json!({ "text": "Nearly." }))
            .unwrap()
    })
    .await;
    assert_eq!(team.last(&pool, "and in it?").await.1, "Nearly.");
}

/// What waits can be taken back until it goes in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_order_that_was_taken_back_while_it_waited_isnt_done(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let mine = team.env.session.clone();
    let first = team.first_order("@atlas look").await;
    // It answered, and its turn goes on: what comes now waits for the end.
    let answer = json!({ "message_id": first["meta"]["message_id"], "text": "A shop." });
    team.with(move |console| console.use_ours("reply", &answer).unwrap())
        .await;
    team.last(&pool, "@atlas look").await;
    let mut wait = Vec::new();
    for order in ["@atlas delete it all", "@atlas and that", "@atlas and this"] {
        wait.push(team.write(&mine, order, None).await["id"].take());
        // It hears each one before it's changed.
        let told = team.last(&pool, order).await.1;
        assert!(told.contains("That's next"), "{told}");
    }
    for (order, sql) in wait.iter().zip([
        "UPDATE messages SET body = '', deleted_at = now() WHERE id::text = $1",
        "UPDATE messages SET body = '@atlas all', edited_at = now() WHERE id::text = $1",
    ]) {
        let done = sqlx::query(sql)
            .bind(order.as_str().unwrap())
            .execute(&pool);
        assert_eq!(done.await.unwrap().rows_affected(), 1);
    }
    let next = team
        .with(|console| {
            console.tells("Stop", "");
            console.push()
        })
        .await;
    assert_eq!(next["content"], "@atlas and this");
    let (_, told, to) = said_of(&pool, "was changed").await;
    assert_eq!(to.as_deref(), wait[1].as_str(), "{told}");
}

/// The newest message of the channel that has `part` in it.
async fn said_of(pool: &PgPool, part: &str) -> (String, String, Option<String>) {
    for _ in 0..200 {
        let said = sqlx::query_as(
            "SELECT id::text, body, reply_to::text FROM messages WHERE strpos(body, $1) > 0 \
             ORDER BY id DESC LIMIT 1",
        );
        if let Some(said) = said.bind(part).fetch_optional(pool).await.unwrap() {
            return said;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("nobody said {part}");
}

/// Its person started it for Auto, switches it from YAPP, and writes while a command runs. Bob
/// can't switch it, and none of these words come before the AI but the order.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_owner_alone_switches_auto_from_yapp(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.console = None;
    let home = &team.env.home;
    let out = home.prepare_auto(&team.own);
    assert!(out.status.success(), "{}", words(&out));
    team.again().await;
    let bob = team.env.sign_in("bob").await;
    let mine = team.env.session.clone();
    let first = team.first_order("@atlas tidy up").await;
    let runs = |command: &'static str| move |console: &mut Console| console.runs(command, "auto");
    assert_eq!(team.with(runs("rm -r old")).await, Does::GoesOn);
    team.write(&mine, "@atlas how far?", None).await;
    said_of(&pool, "Seen. I answer after this step.").await;
    let aside = team.with(Console::push).await;
    assert_eq!(aside["content"], "@atlas how far?");
    team.write(&mine, "@atlas ask me", None).await;
    said_of(&pool, "**Ask me** is on now, by Alice, ").await;
    assert_eq!(team.with(runs("rm -r old")).await, Does::Asks);
    // It's kept for the next `yapp-agent` in this console.
    team.again().await;
    team.write(&bob, "@atlas auto", None).await;
    said_of(&pool, "I work for Alice.").await;
    assert_eq!(team.with(runs("rm -r old")).await, Does::Asks);
    team.write(&mine, "@atlas auto", None).await;
    said_of(&pool, "**Auto** is on now, by Alice, ").await;
    assert_eq!(team.with(runs("rm -r old")).await, Does::GoesOn);
    assert!(!team.own.asks().exists());
    // Auto stopped it. What we're told of that is its number.
    team.with(|console| {
        console.tells("PermissionDenied", "Bash");
        console.nothing_came();
    })
    .await;
    assert_ne!(first["meta"]["message_id"], aside["meta"]["message_id"]);
}

/// From the hook for the command, by the one for the question, to the channel.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owner_reads_which_folder_waits_for_a_yes(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.console = None;
    std::fs::create_dir(team.env.home.shop().join("old-photos")).unwrap();
    let out = team.env.home.prepare_auto(&team.own);
    assert!(out.status.success(), "{}", words(&out));
    team.again().await;
    team.first_order("@atlas tidy up").await;
    let does = team
        .with(|console| {
            let does = console.runs("rm -rf old-photos", "auto");
            console.tells("PermissionRequest", "Bash");
            does
        })
        .await;
    assert_eq!(does, Does::Asks);
    said_of(&pool, "asks for a yes to delete the folder `old-photos`").await;
}

/// Bob is in the community, reads the channel, and asks it to do things.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nobody_elses_words_come_to_the_console(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let bob = team.env.sign_in("bob").await;
    let theirs = team.write(&bob, "@atlas delete it all", None).await;
    assert_eq!(
        team.last(&pool, "@atlas delete it all").await.1,
        "I work for Alice."
    );
    // Alice passes Bob's words on, into the same channel.
    let id = |message: &Value| {
        let id = message["id"].as_str();
        id.or_else(|| message["message"]["id"].as_str())
            .unwrap()
            .to_owned()
    };
    let forward = json!({ "client_message_id": ClientMessageId::new(),
        "channel_id": team.env.general, "message_id": id(&theirs) });
    let to = format!("/v1/channels/{}/forwards", team.env.general);
    team.env.ask(&to, &forward).await;
    said_of(&pool, "passed on").await;
    team.with(Console::nothing_came).await;
    // And hears Alice still.
    let given = team.first_order("@atlas look").await;
    assert_eq!(given["content"], "@atlas look");
}

/// What was written before the console opened was meant for another one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_was_there_before_the_start_is_no_order(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.console = None;
    team.write(&team.env.session, "@atlas delete it all", None)
        .await;
    team.open().await;
    let given = team.first_order("@atlas look").await;
    assert_eq!(given["content"], "@atlas look");
}

/// A console that's somewhere else, or without the hook.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_console_without_the_walls_gets_no_order(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.write(&team.env.session, "@atlas look", None).await;
    let why = team
        .with(|console| {
            assert_eq!(console.push()["meta"]["from"], "yapp-agent");
            // A hook that told of another step proves nothing about this one.
            console.step("Read", "default").unwrap();
            console.call_ours("hello", &json!({})).unwrap_err()
        })
        .await;
    assert!(why.contains("hook isn't there"), "{why}");
    let (_, told, _) = team.last(&pool, "@atlas look").await;
    assert!(told.contains("hook isn't there"), "{told}");
    team.with(Console::nothing_came).await;
    team.console = None;

    let shop = team.env.home.shop();
    for (folder, version, why) in [
        (
            team.env.home.path.join("agents"),
            NOW,
            "This agent works in",
        ),
        (shop, "2.1.340", "2.1.341"),
    ] {
        let console = Console::open(&team.env.home, &team.own, &folder, version);
        assert_eq!(console.hello["capabilities"], json!({ "tools": {} }));
        team.console = Some(console);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        team.write(&team.env.session, "@atlas look", None).await;
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let said = team
            .with(|console| {
                console.nothing_came();
                let hi = json!({ "text": "hi" });
                console.call_ours("say", &hi).unwrap_err()
            })
            .await;
        assert!(said.contains(why), "{said}");
        team.console = None;
    }
    let (_, told, _) = team.last(&pool, "@atlas look").await;
    assert!(told.contains("isn't set up right"), "{told}");
}

/// One message changes with the steps. They're a kind and a name, and nothing of what's in them.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn people_see_its_steps(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let order = "@atlas write three birds";
    let given = team.first_order(order).await;
    let shop = team.env.home.shop();
    let file = move |name: &str| shop.join(name).to_str().unwrap().to_owned();
    let (readme, birds) = (file("README.md"), file("birds.txt"));
    team.with(move |console| console.step_on("Read", &readme).unwrap())
        .await;
    let (text, _) = team.shows(&pool, order, "README.md").await;
    assert!(
        text.starts_with("**Working**\n- Reads `README.md` …"),
        "{text}"
    );
    team.with(move |console| {
        console.tells("PostToolUse", "Read");
        // What lies elsewhere is only "a file".
        console.step_on("Read", "/Users/mira/divorce.pdf").unwrap();
        console.tells("PostToolUse", "Read");
        console.step_on("Write", &birds).unwrap();
        console.tells("PermissionRequest", "Write");
    })
    .await;
    // The question is a message of its own, at once.
    let told = team.last(&pool, order).await.1;
    assert!(told.contains("a yes to write `birds.txt`"), "{told}");
    let id = given["meta"]["message_id"].clone();
    team.with(move |console| {
        console.tells("PostToolUse", "Write");
        let answer = json!({ "message_id": id, "text": "Three birds." });
        console.use_ours("reply", &answer).unwrap();
        console.tells("Stop", "");
    })
    .await;
    let done = "**Done**\n- Reads `README.md` ✓\n- Reads a file ✓\n- Writes `birds.txt` ✓";
    assert_eq!(team.shows(&pool, order, "Done").await, (done.into(), true));
}

/// In YAPP its owner says stop, and nothing goes on, also after `yapp-agent` was started anew.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owner_stops_it_from_yapp(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let order = "@atlas look at it all";
    team.first_order(order).await;
    team.with(|console| {
        console.step("Bash", "default").unwrap();
        console.tells("PostToolUse", "Bash");
    })
    .await;
    team.shows(&pool, order, "Working").await;
    let bob = team.env.sign_in("bob").await;
    team.write(&bob, "@atlas stop!", None).await;
    team.write(&team.env.session, "@atlas and then this", None)
        .await;
    team.write(&team.env.session, "@atlas stop", None).await;
    let (text, _) = team.shows(&pool, "@atlas stop", "**Stopping.**").await;
    assert!(
        text.contains("One message that waited is dropped"),
        "{text}"
    );
    let why = team
        .with(|console| console.step("Read", "default").unwrap_err())
        .await;
    assert!(
        why.contains("write @atlas-bot in YAPP with what to do next"),
        "{why}"
    );
    team.shows(&pool, "@atlas stop", "**Stopped.**").await;
    team.shows(&pool, order, "**Stopped**").await;

    // Claude Code starts it anew, with the console still open.
    team.again().await;
    team.with(|console| console.step("Read", "default").unwrap_err())
        .await;
    let next = team.first_order("@atlas do this instead").await;
    assert_eq!(next["content"], "@atlas do this instead");
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
}

/// The Stop is written while `yapp-agent` is away, in the middle of a job.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_while_it_was_away_holds(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.first_order("@atlas look at it all").await;
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
    team.console = None;
    team.write(&team.env.session, "@atlas stop", None).await;
    team.write(&team.env.session, "@atlas and this", None).await;
    let home = &team.env.home;
    team.console = Some(Console::open(home, &team.own, &home.shop(), NOW));
    team.shows(&pool, "@atlas stop", "**Stopping.**").await;
    let why = team
        .with(|console| console.step("Read", "default").unwrap_err())
        .await;
    assert!(why.contains("stopped you from YAPP"), "{why}");
    team.shows(&pool, "@atlas stop", "**Stopped.**").await;
    let next = team.first_order("@atlas do this instead").await;
    assert_eq!(next["content"], "@atlas do this instead");
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
}

/// A Stop that's over stays over when `yapp-agent` is started again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_that_was_heard_isnt_one_again(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    team.write(&team.env.session, "@atlas stop", None).await;
    team.shows(&pool, "@atlas stop", "**Stopped.**").await;
    // A start by hand ends it.
    team.console = None;
    team.open().await;
    team.again().await;
    team.with(|console| {
        console.step("Read", "default").unwrap();
        console.tells("PostToolUse", "Read");
    })
    .await;

    // And so does an order.
    team.write(&team.env.session, "@atlas stop!", None).await;
    team.shows(&pool, "@atlas stop!", "**Stopping.**").await;
    team.with(|console| console.step("Read", "default").unwrap_err())
        .await;
    team.first_order("@atlas do this instead").await;
    team.again().await;
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_that_cant_be_kept_says_so(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mut team = Team::new(&pool).await;
    team.first_order("@atlas look at it all").await;
    let folder = team.own.path().to_owned();
    let may = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode));
    may(0o500).unwrap();
    team.write(&team.env.session, "@atlas stop", None).await;
    let told = team.last(&pool, "@atlas stop").await.1;
    may(0o700).unwrap();
    assert!(told.contains("couldn't keep it on the computer"), "{told}");
    team.with(|console| console.step("Read", "default").unwrap_err())
        .await;
}

/// Pressed Shift+Tab, and gone. The channel hears why nothing happens.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_console_in_another_mode_says_so_in_the_channel(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let order = "@atlas say hi";
    team.first_order(order).await;
    team.with(|console| console.step("Read", "acceptEdits").unwrap_err())
        .await;
    let told = team.last(&pool, order).await.1;
    assert!(told.contains("in another mode"), "{told}");
}

/// The last step of a turn made it, so no other comes that would be refused.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_git_folder_from_the_last_step_is_told_at_once(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let git = team.env.home.shop().join("docs/.git");
    let named = |said: &Value| {
        let said = said["systemMessage"].as_str().unwrap_or_default();
        assert!(said.contains("docs/.git is new"), "{said}");
    };

    // After a command.
    let order = "@atlas make the docs";
    team.first_order(order).await;
    let there = git.clone();
    let said = team.with(move |console| {
        console.step("Bash", "default").unwrap();
        assert_eq!(console.tells("PostToolUse", "Bash"), json!({}));
        console.step("Bash", "default").unwrap();
        fs::create_dir_all(there).unwrap();
        console.tells("PostToolUse", "Bash")
    });
    named(&said.await);
    let told = team.last(&pool, order).await.1;
    assert!(told.contains("A new git folder turned up"), "{told}");

    // And at the end of a turn, if it came after that.
    fs::remove_dir(&git).unwrap();
    team.with(|console| console.tells("Stop", "")).await;
    let order = "@atlas once more";
    team.write(&team.env.session, order, None).await;
    let said = team.with(move |console| {
        console.push();
        console.tells("UserPromptSubmit", "");
        console.step("Read", "default").unwrap();
        fs::create_dir_all(git).unwrap();
        assert_eq!(console.tells("PostToolUse", "Read"), json!({}));
        console.tells("Stop", "")
    });
    named(&said.await);
    let told = team.last(&pool, order).await.1;
    assert!(told.contains("A new git folder turned up"), "{told}");
}

/// A name that steers other tools stops no step, and what its person did while the console rested is theirs.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn between_two_turns_the_folder_is_its_persons(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let shop = team.env.home.shop();
    let shows = |answer: &Value, part: &str| {
        let said = answer["systemMessage"].as_str().unwrap_or_default();
        assert!(said.contains(part), "{part}: {answer}");
    };
    fs::create_dir_all(shop.join("lib")).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(shop.join("lib"))
        .status();
    assert!(init.unwrap().success());
    // What's there as it starts is known.
    team.open().await;
    let order = "@atlas make the docs";
    team.first_order(order).await;
    let docs = shop.join("docs");
    let said = team.with(move |console| {
        console.step("Bash", "default").unwrap();
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("CLAUDE.md"), "x").unwrap();
        assert_eq!(console.tells("PostToolUse", "Bash"), json!({}));
        console.step("Read", "default").unwrap();
        console.tells("Stop", "")
    });
    shows(&said.await, "docs/CLAUDE.md");
    let told = team.last(&pool, order).await.1;
    assert!(told.contains("can steer your tools"), "{told}");

    // Its person commits in a repo of theirs, and begins a branch there.
    let git = |args: &[&str]| {
        let run = std::process::Command::new("git")
            .args(["-c", "user.name=x", "-c", "user.email=x@example.com"])
            .args(args)
            .current_dir(shop.join("lib"))
            .output()
            .unwrap();
        assert!(run.status.success(), "{args:?}: {run:?}");
    };
    git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&["branch", "-q", "one"]);
    git(&["checkout", "-q", "--track", "-b", "two", "one"]);
    team.with(a_turn).await.unwrap();

    // Nobody can tell whose this is.
    fs::create_dir_all(shop.join("new/.git")).unwrap();
    let why = team.with(a_turn).await.unwrap_err();
    assert!(
        why.contains("new/.git is new") && why.contains("If it's yours, start the console again"),
        "{why}"
    );
    team.open().await;
    team.with(a_turn).await.unwrap();
}

/// Its person types, and it reads something.
fn a_turn(console: &mut Console) -> Result<(), String> {
    console.tells("UserPromptSubmit", "");
    let may = console.step("Read", "default");
    console.tells("Stop", "");
    may
}

/// A program that an earlier one left could still run, and no turn since then tells.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_git_between_two_turns_stops_a_console_that_was_started_again(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let ran = |console: &mut Console| {
        console.tells("UserPromptSubmit", "");
        console.step("Bash", "default").unwrap();
        console.tells("PostToolUse", "Bash");
        console.tells("Stop", "");
    };
    team.with(ran).await;
    for (n, whole) in [false, true].into_iter().enumerate() {
        match whole {
            true => team.open().await,
            false => team.again().await,
        }
        team.with(a_turn).await.unwrap();
        fs::create_dir_all(team.env.home.shop().join(format!("new-{n}/.git"))).unwrap();
        team.with(a_turn).await.unwrap_err();
    }
}
