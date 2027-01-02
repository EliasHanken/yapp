//! From a message in YAPP to its result: a real server, the real `yapp-agent run`, and a made-up AI
//! tool in place of the bridge.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;
use yapp_agent::config::Config;
use yapp_agent::own::Own;
use yapp_agent::trust::Trust;
use yapp_domain::ClientMessageId;

use crate::check::{
    PROXY, as_if_a_builders_were_tried, as_if_all_were_tried, as_if_the_shell_was_lost,
    as_if_with_a_gap, check_builder, check_connected, outside,
};
use crate::connect::KEY;
use crate::made_up_ai::MadeUp;
use crate::made_up_console::{OURS, words};
use crate::made_up_program::makes_program;
use crate::setup::Env;

const PROMISE: &str = "I'll look at the shop. You get a list.";

/// Forge, connected and running.
pub struct Work {
    pub env: Env,
    pub ai: MadeUp,
    pub own: Own,
    worker: Option<Child>,
    /// Where the programs of its `PATH` are, if that isn't its home.
    programs: Option<tempfile::TempDir>,
    /// What it says at its computer.
    says: Arc<Mutex<String>>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.cut_off();
    }
}

impl Work {
    pub async fn new(pool: &PgPool) -> Work {
        Work::with(pool, false).await
    }

    /// Forge as a Builder, with its walls tried.
    #[cfg(target_os = "macos")]
    pub async fn of_a_builder(pool: &PgPool) -> Work {
        Work::with(pool, true).await
    }

    async fn with(pool: &PgPool, builds: bool) -> Work {
        let env = Env::new(pool).await;
        env.home.claude_is_signed_in(KEY);
        let line = env.new_agent("Forge").await;
        let shop = env.home.shop();
        let (well, said) = match builds {
            true => env.connect_as(&line, &shop, "1\ny\n").await,
            false => env.connect(&line, &shop, "y\n").await,
        };
        assert!(well, "{said}");
        let ai = MadeUp::new(&env.home.path.join("ai"));
        // Only a check lets it do more than read.
        outside(&env.home, "walled");
        ai.plays(&[json!([{ "walls": "walled" }])]);
        let checked = match builds {
            true => check_builder(&env.home),
            false => check_connected(&env.home),
        };
        assert!(checked.status.success(), "{}", words(&checked));
        match builds {
            true => as_if_a_builders_were_tried(&env.home),
            false => as_if_all_were_tried(&env.home),
        }
        ai.forgets();
        let mut work = Work {
            own: env.own_of("forge-bot"),
            env,
            ai,
            worker: None,
            programs: None,
            says: Arc::default(),
        };
        work.start().await;
        work
    }

    pub async fn start(&mut self) {
        self.start_and_hear(true).await;
    }

    /// If not `all`, its terminal is gone once it began.
    async fn start_and_hear(&mut self, all: bool) {
        let mut run: Command = self.env.home.terminal(OURS);
        if let Some(programs) = &self.programs {
            let programs = programs.path().display();
            run.env("PATH", format!("{programs}:/usr/bin:/bin"));
        }
        // As in the check: with another environment it would be another one.
        run.env("HTTPS_PROXY", PROXY);
        run.arg("run").stdin(Stdio::piped()).stderr(Stdio::piped());
        let mut worker = run.spawn().unwrap();
        let (says, heard) = (Arc::clone(&self.says), worker.stderr.take().unwrap());
        says.lock().unwrap().clear();
        std::thread::spawn(move || {
            for line in BufReader::new(heard).lines().map_while(Result::ok) {
                *says.lock().unwrap() += &format!("{line}\n");
                if !all && line.contains("Ctrl+C") {
                    return;
                }
            }
        });
        self.worker = Some(worker);
        self.says_here("is there").await;
        // Only what's written from here on counts.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    /// The same with programs that aren't in a temporary folder, as on a real computer.
    async fn start_as_a_real_one(&mut self) {
        self.cut_off();
        let programs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        for name in ["claude", "node", "npm"] {
            let real = self.env.home.path.join("bin").join(name);
            let program = programs.path().join(name);
            let script = format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", real.display());
            makes_program(&program, &script);
        }
        self.programs = Some(programs);
        self.start().await;
    }

    pub fn cut_off(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            let _ = worker.kill();
            let _ = worker.wait();
        }
    }

    /// Its person ends it, as with Ctrl+C.
    pub async fn closes(&mut self) {
        let mut worker = self.worker.take().unwrap();
        let id = worker.id().to_string();
        let ended = Command::new("/bin/kill").args(["-INT", &id]).status();
        assert!(ended.unwrap().success());
        let ended = tokio::task::spawn_blocking(move || worker.wait());
        assert!(ended.await.unwrap().unwrap().success());
    }

    /// It ends by itself. Whether as it should.
    pub async fn ended_well(&mut self) -> bool {
        let mut worker = self.worker.take().unwrap();
        let ended = tokio::task::spawn_blocking(move || worker.wait());
        ended.await.unwrap().unwrap().success()
    }

    pub async fn says_here(&self, part: &str) -> String {
        let begun = Instant::now();
        loop {
            let says = self.says.lock().unwrap().clone();
            if says.contains(part) {
                return says;
            }
            assert!(begun.elapsed() < Duration::from_secs(30), "{part}: {says}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Its terminal is gone.
    pub fn nobody_is_here(&mut self) {
        drop(self.worker.as_mut().unwrap().stdin.take());
    }

    pub fn types(&mut self, line: &str) {
        let input = self.worker.as_mut().unwrap().stdin.as_mut().unwrap();
        writeln!(input, "{line}").unwrap();
    }

    /// Yes to the question that `says` ends with, with the number that it wants.
    #[cfg(target_os = "macos")]
    pub fn types_its_yes(&mut self, says: &str) {
        let (_, number) = says.rsplit_once("For yes type: y ").unwrap();
        let number = number.split_whitespace().next().unwrap();
        self.types(&format!("y {number}"));
    }

    /// A question with `part` in it is there, and can be answered.
    pub async fn asks_here(&self, part: &str) -> String {
        let begun = Instant::now();
        loop {
            let says = self.says.lock().unwrap().clone();
            let asked = says.rsplit_once(part).map_or("", |(_, after)| after);
            if asked.contains("\nMay it? ") {
                return says;
            }
            assert!(begun.elapsed() < Duration::from_secs(30), "{part}: {says}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn write_as(&self, who: &str, body: &str) -> String {
        let message = json!({ "client_message_id": ClientMessageId::new(), "body": body });
        let channel = format!("/v1/channels/{}/messages", self.env.general);
        let written = self.env.ask_as(who, &channel, &message).await;
        written["id"].as_str().unwrap().to_owned()
    }

    /// What its owner may choose.
    #[cfg(target_os = "macos")]
    pub async fn offer(&self) -> Value {
        self.env.offer("forge-bot").await
    }

    /// An order of its owner's, with what they chose in `with`: a `way`, a `model`, or what it answers.
    #[cfg(target_os = "macos")]
    pub async fn chooses(&self, body: &str, with: &Value) -> String {
        let begun = Instant::now();
        // Its program says what there is to choose right after its start.
        while self.offer().await["ways"].is_null() {
            assert!(
                begun.elapsed() < Duration::from_secs(20),
                "it offers nothing"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut message = json!({ "client_message_id": ClientMessageId::new(), "body": body });
        for (name, is) in with.as_object().unwrap() {
            message[name] = is.clone();
        }
        let channel = format!("/v1/channels/{}/messages", self.env.general);
        let written = self.env.ask(&channel, &message).await;
        written["id"].as_str().unwrap().to_owned()
    }

    pub async fn write(&self, body: &str) -> String {
        self.write_as(&self.env.session, body).await
    }

    /// What it wrote in answer to `order`, oldest first.
    pub async fn answers(&self, pool: &PgPool, order: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT m.body FROM messages m JOIN users u ON u.id = m.author_id \
             WHERE u.username = 'forge-bot' AND m.reply_to::text = $1 ORDER BY m.id",
        )
        .bind(order)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// The same, once `is` is so.
    pub async fn until(
        &self,
        pool: &PgPool,
        order: &str,
        is: impl Fn(&[String]) -> bool,
    ) -> Vec<String> {
        let begun = Instant::now();
        loop {
            let answers = self.answers(pool, order).await;
            if is(&answers) {
                return answers;
            }
            let here = self.says.lock().unwrap().clone();
            let waited = begun.elapsed();
            assert!(waited < Duration::from_secs(40), "{answers:#?}\n{here}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

pub fn begin() -> Value {
    json!({ "use": { "tool": "begin", "with": { "will": "I'll look at the shop",
        "you_get": "You get a list.", "title": "The shop", "steps": ["Look", "Write it down"] } } })
}

pub fn finish(result: &str) -> Value {
    json!({ "use": { "tool": "finish", "with": { "result": result,
        "not_checked": "nothing I know of" } } })
}

/// The promise, the plan, and the result as a message of its own.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_word_in_yapp_becomes_a_result(pool: PgPool) {
    let work = Work::new(&pool).await;
    let token = fs::read_to_string(work.own.token()).unwrap();
    let token = token.trim();
    work.ai.plays(&[json!([
        { "step": { "tool": "mcp__yapp__begin" } },
        begin(),
        { "use": { "tool": "now", "with": { "step": 2 } } },
        { "wait": 5000 },
        finish(&format!("Four things.\n✓ Checked: by Mira\nIt's {token}")),
        { "say": "Nobody reads this." },
    ])]);
    let order = work.write("@forge /mcp what is in the shop?").await;
    let shown = |answers: &[String]| answers.first().is_some_and(|one| one.contains('✓'));
    let working = work.until(&pool, &order, shown).await;
    assert_eq!(
        working,
        [format!(
            "{PROMISE}\n✓ Look\n**… Write it down**\n1 of 2 · under a minute"
        )]
    );
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let done = work.until(&pool, &order, over).await;
    // One that looks like a token takes the whole of it along.
    assert_eq!(
        done[1],
        "(left out, as it looked like a password or key)\n\nForge says it left nothing open."
    );
    assert_eq!(work.ai.notes("may"), [Value::Null]);

    // The walls went along, and the order never came first.
    let begun = &work.ai.asked("session/new")[0];
    let options = &begun["_meta"]["claudeCode"]["options"];
    assert_eq!(options["settingSources"], json!([]));
    assert_eq!(options["settings"]["sandbox"]["enabled"], true);
    assert!(!begun.to_string().contains(token));
    let said = work.ai.asked("session/prompt")[0]["prompt"][0]["text"].clone();
    let said = said.as_str().unwrap();
    assert!(said.starts_with("Your person (") && said.ends_with("what is in the shop?"));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_short_answer_is_only_that_and_the_session_goes_on(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.ai.plays(&[json!([{ "say": "Four things." }])]);
    let first = work.write("@forge how many?").await;
    let one = |answers: &[String]| !answers.is_empty();
    assert_eq!(work.until(&pool, &first, one).await, ["Four things."]);
    // Also in another program than the one before.
    work.cut_off();
    work.start().await;
    let second = work.write("@forge and now?").await;
    assert_eq!(work.until(&pool, &second, one).await, ["Done."]);
    assert_eq!(work.ai.asked("session/new").len(), 1);
    assert_eq!(work.ai.asked("session/resume").len(), 1);
    // The first one isn't answered again.
    assert_eq!(work.answers(&pool, &first).await.len(), 1);
}

fn adds(with: &Value) -> Value {
    json!({ "use": { "tool": "add_to_answer", "with": with } })
}

/// Each message that answers `order`, and the kinds of what stands under it.
async fn with_their_cards(pool: &PgPool, order: &str) -> Vec<(String, Vec<String>)> {
    let messages: Vec<(String, Option<Value>)> = sqlx::query_as(
        "SELECT body, components FROM messages WHERE reply_to::text = $1 ORDER BY id",
    )
    .bind(order)
    .fetch_all(pool)
    .await
    .unwrap();
    let kinds = |shown: Option<Value>| {
        let nodes = shown.and_then(|shown| shown[0]["content"].as_array().cloned());
        let nodes = nodes.unwrap_or_default().into_iter();
        nodes
            .map(|node| node["type"].as_str().unwrap().to_owned())
            .collect()
    };
    (messages.into_iter())
        .map(|(body, shown)| (body, kinds(shown)))
        .collect()
}

/// Its numbers and its tests, drawn by YAPP, in the same message as the answer.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_chart_and_tests_stand_under_the_answer(pool: PgPool) {
    let work = Work::new(&pool).await;
    let chart = json!({ "label": "The shop opens in", "unit": "ms",
        "from": "2027-01-01T00:00:00Z", "every_seconds": 86400,
        "series": [{ "name": "Shop", "values": [910, 640] }] });
    work.ai.plays(&[json!([
        adds(&json!({ "chart": chart })),
        adds(&json!({ "tests": { "passed": 41, "seconds": 9.5 } })),
        { "say": "It's faster, and all tests pass." },
    ])]);
    let order = work.write("@forge how fast is it?").await;
    let one = |answers: &[String]| !answers.is_empty();
    let said = work.until(&pool, &order, one).await;
    assert_eq!(said, ["It's faster, and all tests pass."]);
    let told = work.ai.notes("told");
    let kept = |told: &Value| *told == yapp_agent::in_answer::KEPT;
    assert!(told.iter().all(kept), "{told:?}");
    let [(_, kinds)] = &with_their_cards(&pool, &order).await[..] else {
        panic!("one answer");
    };
    assert_eq!(kinds, &["text", "chart", "text", "rows"]);
}

/// Under its result or its last words, in the one message that has them. Where we say in its place why
/// it can't go on, its numbers would look like ours.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_it_added_goes_where_its_own_words_go(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let tests = || adds(&json!({ "tests": { "passed": 41 } }));
    let works = || json!({ "work": "" });
    // What it does, how the last message begins, and whether the tests stand under that.
    let cases = [
        (
            vec![begin(), tests(), finish("It's dark.")],
            "It's dark.",
            true,
        ),
        (
            vec![begin(), tests(), json!({ "say": "All dark." })],
            "It's over, but I didn't write down",
            true,
        ),
        // Its program is closed: with a result, and without one.
        (
            vec![begin(), tests(), finish("It's shut."), works()],
            "It's shut.",
            true,
        ),
        (vec![begin(), tests(), works()], "Closed: my program", false),
        (
            vec![tests(), json!({ "die": "" })],
            "I can't go on: the AI",
            false,
        ),
    ];
    for (turn, begins, stands) in cases {
        let is_closed = turn.last() == Some(&works());
        let before = work.ai.notes("told").len();
        let calls = turn.iter().filter(|does| does["use"].is_object()).count();
        work.ai.plays(&[json!(turn)]);
        let order = work.write("@forge make it dark").await;
        if is_closed {
            let begun = Instant::now();
            while work.ai.notes("told").len() < before + calls {
                assert!(begun.elapsed() < Duration::from_secs(20), "{begins}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            work.closes().await;
            work.start().await;
        }
        let over = |answers: &[String]| answers.iter().any(|one| one.starts_with(begins));
        work.until(&pool, &order, over).await;
        let told = work.ai.notes("told");
        let kept = |told: &Value| *told == yapp_agent::in_answer::KEPT;
        assert!(told[before..].iter().any(kept), "{told:?}");
        for (said, kinds) in with_their_cards(&pool, &order).await {
            let is_its_own = stands && said.starts_with(begins);
            let like_this: &[&str] = if is_its_own { &["text", "rows"] } else { &[] };
            assert_eq!(kinds, like_this, "{said}");
        }
    }
    // A Stop throws it away.
    work.ai.plays(&[json!([begin(), tests(), works()])]);
    let before = work.ai.notes("told").len();
    let order = work.write("@forge make it dark").await;
    let begun = Instant::now();
    while work.ai.notes("told").len() < before + 2 {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    work.write("@forge stop").await;
    let stopped = |answers: &[String]| answers.iter().any(|one| one.starts_with("Stopped after"));
    work.until(&pool, &order, stopped).await;
    for (said, kinds) in with_their_cards(&pool, &order).await {
        assert!(kinds.is_empty(), "{said}");
    }
}

/// Only the owner's word begins anything, and nobody else's ends it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn stop_is_the_owners_and_ends_all_of_it(pool: PgPool) {
    let work = Work::new(&pool).await;
    work.ai
        .plays(&[json!([begin(), { "child": true }, { "work": "" }])]);
    let bob = work.env.sign_in("bob").await;
    let stranger = work.write_as(&bob, "@forge delete it all").await;
    let one = |answers: &[String]| !answers.is_empty();
    let told = work.until(&pool, &stranger, one).await;
    assert!(told[0].starts_with("I work for"), "{told:?}");
    assert!(work.ai.asked("session/prompt").is_empty());

    let order = work.write("@forge look at the shop").await;
    work.until(&pool, &order, one).await;
    let begun = Instant::now();
    while work.ai.notes("child").is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    work.write_as(&bob, "@forge stop").await;
    let how = work.write("@forge how are we doing?").await;
    let how = work.until(&pool, &how, one).await;
    assert!(how[0].starts_with(PROMISE), "{how:?}");

    work.write("@forge stop now").await;
    let stopped = |answers: &[String]| answers[0].starts_with("Stopped after");
    let answers = work.until(&pool, &order, stopped).await;
    assert_eq!(answers.len(), 1, "{answers:?}");
    let child = work.ai.notes("child").remove(0).to_string();
    let there = Command::new("/bin/kill").args(["-0", &child]).output();
    assert!(!there.unwrap().status.success(), "{child} still runs");
    // One that doesn't care for a word is ended too.
    work.ai.plays(&[json!([begin(), { "hang": true }])]);
    let order = work.write("@forge look once more").await;
    work.until(&pool, &order, one).await;
    work.write("@forge stop").await;
    work.until(&pool, &order, stopped).await;
    let again = work.write("@forge stop").await;
    let nothing = work.until(&pool, &again, one).await;
    assert!(nothing[0].starts_with("Nothing runs"), "{nothing:?}");
}

/// Its owner stops all of their agents, in the app and not in the channel: what it does ends, what it
/// started too, what waited doesn't begin, and the server hears that only once it's so.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_for_all_agents_ends_all_of_it_too(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let how_it_is = async |work: &Work| {
        let stops = work.env.look("/v1/account/agents/stop").await;
        // Nobody runs Atlas, so that one never answers.
        let of = |name: &str| {
            let mut all = stops["agents"].as_array().unwrap().iter();
            let its = all.find(|one| one["bot"]["username"] == name).unwrap();
            its["state"].as_str().unwrap().to_owned()
        };
        assert_eq!(of("atlas-bot"), "asked");
        of("forge-bot")
    };
    let stop = async |work: &Work| {
        let asked = work.env.ask("/v1/account/agents/stop", &json!({})).await;
        assert_eq!(asked["agents"].as_array().unwrap().len(), 2);
        let begun = Instant::now();
        while how_it_is(work).await != "stopped" {
            assert!(begun.elapsed() < Duration::from_secs(15));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let one = |answers: &[String]| !answers.is_empty();
    let stopped = |answers: &[String]| answers.iter().any(|one| one.starts_with("Stopped after"));
    let ask = json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
        "rawInput": { "command": "make it" } } } });
    // At work with something it started, and while it asks at the computer.
    for (steps, asks) in [
        (json!([begin(), { "child": true }, { "work": "" }]), false),
        (json!([begin(), { "child": true }, ask]), true),
    ] {
        work.ai.forgets();
        work.ai.plays(&[steps]);
        let order = work.write("@forge look at the shop").await;
        work.until(&pool, &order, one).await;
        let waits = work.write("@forge and the cellar").await;
        if asks {
            work.asks_here("make it").await;
        }
        let begun = Instant::now();
        while work.ai.notes("child").is_empty() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        stop(&work).await;
        let child = work.ai.notes("child").remove(0).to_string();
        let there = Command::new("/bin/kill").args(["-0", &child]).output();
        assert!(!there.unwrap().status.success(), "{child} still runs");
        work.until(&pool, &order, stopped).await;
        assert_eq!(work.ai.asked("session/prompt").len(), 1);
        let told = work.until(&pool, &waits, one).await;
        assert_eq!(told, ["Stopped before this was done."]);
    }
    // What's asked of it while it isn't there, and before the Stop, doesn't begin later. It hears of
    // both at its start.
    work.cut_off();
    let before = work.write("@forge look again").await;
    work.env.ask("/v1/account/agents/stop", &json!({})).await;
    assert_eq!(how_it_is(&work).await, "asked");
    work.ai.forgets();
    work.start().await;
    assert_eq!(how_it_is(&work).await, "stopped");
    assert!(work.answers(&pool, &before).await.is_empty());
    work.ai.plays(&[json!([{ "say": "Four things." }])]);
    let next = work.write("@forge how many?").await;
    assert_eq!(work.until(&pool, &next, one).await, ["Four things."]);
}

/// The terminal's window is closed in the middle of a job, and nothing can be written there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_its_terminal_all_of_it_ends(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.cut_off();
    work.start_and_hear(false).await;
    let ask = json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
        "rawInput": { "command": "make it" } } } });
    work.ai
        .plays(&[json!([begin(), { "child": true }, ask, { "work": "" }])]);
    let order = work.write("@forge look at the shop").await;
    let asked = |answers: &[String]| answers.iter().any(|one| one.contains("I need a yes"));
    work.until(&pool, &order, asked).await;
    let worker = work.worker.as_ref().unwrap().id().to_string();
    let hung_up = Command::new("/bin/kill").args(["-HUP", &worker]).status();
    assert!(hung_up.unwrap().success());
    let closed = |answers: &[String]| answers.iter().any(|one| one.starts_with("Closed"));
    work.until(&pool, &order, closed).await;
    let ended = work.worker.as_mut().unwrap().wait().unwrap();
    assert!(ended.success(), "{ended}");
    let child = work.ai.notes("child").remove(0).to_string();
    let there = Command::new("/bin/kill").args(["-0", &child]).output();
    assert!(!there.unwrap().status.success(), "{child} still runs");
}

/// The command stands at the computer alone, and no answer is a no.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_command_is_asked_about_at_the_computer(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let ask = |command: &str| {
        json!({ "ask": { "call": { "toolCallId": command, "kind": "execute",
            "rawInput": { "command": command } } } })
    };
    let edit = json!({ "ask": { "call": { "toolCallId": "e", "kind": "edit",
        "locations": [{ "path": "/etc/hosts" }] } } });
    work.ai.plays(&[json!([
        edit,
        ask("make one"),
        ask("make two"),
        ask("make three")
    ])]);
    // Typed before anybody asked.
    work.types("y");
    let order = work.write("@forge make it").await;
    work.asks_here("make one").await;
    let asked = |answers: &[String]| answers.iter().any(|one| one.contains("I need a yes"));
    let told = work.until(&pool, &order, asked).await;
    assert!(!told.iter().any(|one| one.contains("make one")), "{told:?}");
    assert_eq!(work.ai.notes("answer").len(), 1);
    work.types("y");
    work.asks_here("make two").await;
    work.types("what?");
    // Typed before the next one can be answered: it counts for none.
    work.says_here("make three").await;
    work.types("y");
    work.asks_here("make three").await;
    // Nobody can answer any more.
    work.nobody_is_here();
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    work.until(&pool, &order, over).await;
    let picked: Vec<_> = work.ai.notes("answer");
    let picked: Vec<_> = picked.iter().map(|one| one["optionId"].clone()).collect();
    assert_eq!(picked, ["no", "yes", "no", "no"]);
}

/// What certainly only looks is asked about by Claude Code, and not by us: also a long one, and where
/// nobody is there. One look out of the folder is asked about.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_command_that_only_looks_needs_no_yes(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.start_as_a_real_one().await;
    let folder = work.env.home.path.join("agents/shop");
    std::os::unix::fs::symlink("/etc/hosts", folder.join("hosts")).unwrap();
    let command = |command: &str| json!({ "commands": { "command": command } });
    let each = "for f in a b; do [ -f \"$f\" ] && cat \"$f\"; done";
    work.ai.plays(&[json!([
        command(each),
        command(&"ls -la\n".repeat(20)),
        { "commands": { "command": "cat hosts", "description": "Your list" } },
        { "commands": { "command": "mkdir new && ls -l new" } },
        { "say": "Seen." }
    ])]);
    let order = work.write("@forge look").await;
    let says = work.asks_here("| cat hosts").await;
    assert!(says.contains("We can't tell what it does."), "{says}");
    assert!(says.contains("> Your list"), "{says}");
    assert!(!says.contains("ls -la") && !says.contains(each), "{says}");
    work.types("n");
    let says = work
        .asks_here("make or change \"new\", in its folder.")
        .await;
    assert!(!says.contains("mkdir"), "{says}");
    work.types("s");
    work.asks_here("| mkdir new && ls -l new").await;
    work.types("y");
    let over = |answers: &[String]| answers.iter().any(|one| one == "Seen.");
    work.until(&pool, &order, over).await;
    let picked: Vec<_> = work.ai.notes("answer");
    let picked: Vec<_> = picked.iter().map(|one| one["optionId"].clone()).collect();
    assert_eq!(picked, ["yes", "yes", "no", "yes"]);
    // Our hook refused none of them, the long one neither.
    assert!(work.ai.notes("may").iter().all(Value::is_null));

    work.nobody_is_here();
    work.ai
        .plays(&[json!([command(each), { "say": "Seen again." }])]);
    let order = work.write("@forge look again").await;
    let over = |answers: &[String]| answers.iter().any(|one| one == "Seen again.");
    work.until(&pool, &order, over).await;
    assert_eq!(work.ai.notes("answer")[4]["optionId"], "yes");
}

/// It has a moment to end by itself, and nothing begins in it: also not what needs no yes else.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_stop_nothing_begins_any_more(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.start_as_a_real_one().await;
    work.ai.plays(&[json!([
        begin(),
        { "work": "past a stop" },
        { "step": { "tool": "Bash" } },
        { "runs": { "command": "ls" } },
        { "commands": { "command": "ls" } },
        { "hang": true }
    ])]);
    let order = work.write("@forge look").await;
    let one = |answers: &[String]| !answers.is_empty();
    work.until(&pool, &order, one).await;
    work.write("@forge stop").await;
    let stopped = |answers: &[String]| answers[0].starts_with("Stopped after");
    work.until(&pool, &order, stopped).await;
    let why = "Your person stopped this. Do nothing more.";
    assert_eq!(work.ai.notes("may"), [why, why, why]);
    assert!(work.ai.notes("answer").is_empty());
}

/// The check proved that our hook hears where the shell is. While a command that moves it may still
/// run, it isn't known all the same.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_the_shell_is_known_its_folder_counts(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.start_as_a_real_one().await;
    let sub = work.env.home.shop().join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("ideas.txt"), "x").unwrap();
    fs::write(sub.join("out"), "x").unwrap();
    let folder = work.env.home.shop();
    std::os::unix::fs::symlink("/etc/hosts", folder.join("out")).unwrap();
    let folder = folder.display();
    let there = |command: &str| json!({ "commands": { "command": command, "cwd": sub } });
    work.ai.plays(&[json!([
        { "runs": "cd sub" },
        there("cat ideas.txt"),
        { "batch": "" },
        there("cat ideas.txt"),
        there("rm ideas.txt"),
        there("cat ../../../secret"),
        // Back in one moment with the next: by then `out` isn't the file in `sub` any more.
        there(&format!("cd \"{folder}\" && ls")),
        there("cat out"),
        { "batch": "" },
        there("cat out"),
        { "say": "Seen." }
    ])]);
    let order = work.write("@forge look").await;
    for asked in [
        "| cat ideas.txt",
        "delete \"sub/ideas.txt\", in its folder.",
        "| cat ../../../secret",
        "| cat out",
    ] {
        work.asks_here(asked).await;
        work.types("n");
    }
    let over = |answers: &[String]| answers.iter().any(|one| one == "Seen.");
    work.until(&pool, &order, over).await;
    let picked: Vec<_> = work.ai.notes("answer");
    let picked: Vec<_> = picked.iter().map(|one| one["optionId"].clone()).collect();
    assert_eq!(picked, ["no", "yes", "no", "no", "yes", "no", "yes"]);
}

/// The check didn't prove that the hook hears where the shell went. So after a command that could have moved
/// it only full paths count, also if nobody was asked about that one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn once_the_shell_could_be_elsewhere_only_full_paths_count(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    as_if_the_shell_was_lost(&work.env.home);
    work.start_as_a_real_one().await;
    let folder = work.env.home.shop();
    fs::write(folder.join("ideas.txt"), "x").unwrap();
    let further = folder.join("sub");
    fs::create_dir_all(further.join("sub")).unwrap();
    let folder = folder.display();
    let command = |command: &str| json!({ "commands": { "command": command } });
    work.ai.plays(&[json!([
        { "runs": "grep x ideas.txt | sort" },
        command("cat ideas.txt"),
        // Another than the hook heard.
        { "commands": { "heard": "ls", "command": "ls -la" } },
        // From elsewhere by the hook, and nothing that we know of moved it.
        { "commands": { "command": "ls sub", "cwd": further } },
        { "runs": "cd sub" },
        { "batch": "" },
        command(&format!("cat \"{folder}/ideas.txt\"")),
        command(&format!("cd \"{folder}\" && cat ideas.txt")),
        command("cat ideas.txt"),
        command("ls"),
        { "say": "Seen." }
    ])]);
    let order = work.write("@forge look").await;
    for asked in ["| ls -la", "| ls sub", "| cat ideas.txt", "| ls\n"] {
        let says = work.asks_here(asked).await;
        assert!(says.contains("We can't tell what it does."), "{says}");
        work.types("n");
    }
    let over = |answers: &[String]| answers.iter().any(|one| one == "Seen.");
    work.until(&pool, &order, over).await;
    let picked: Vec<_> = work.ai.notes("answer");
    let picked: Vec<_> = picked.iter().map(|one| one["optionId"].clone()).collect();
    assert_eq!(picked, ["yes", "no", "no", "yes", "yes", "no", "no"]);
}

/// A yes that was on its way to a question when the Stop came is none for the next one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_stop_the_next_question_has_a_number(pool: PgPool) {
    let work = Work::new(&pool).await;
    let ask = |command: &str| {
        json!({ "ask": { "call": { "toolCallId": command, "kind": "execute",
            "rawInput": { "command": command } } } })
    };
    work.ai
        .plays(&[json!([ask("make one")]), json!([ask("make two")])]);
    let order = work.write("@forge make one").await;
    work.asks_here("make one").await;
    work.write("@forge stop").await;
    work.says_here("so nothing comes of this question").await;
    let stopped = |answers: &[String]| answers.iter().any(|one| one.starts_with("Stopped"));
    work.until(&pool, &order, stopped).await;
    work.write("@forge make two").await;
    let says = work.asks_here("make two").await;
    assert!(says.contains("For yes type: y 2"), "{says}");
}

/// It's refused before anybody is asked, the AI hears why, and the job isn't told as done.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_command_too_long_to_show_is_to_be_split(pool: PgPool) {
    let work = Work::new(&pool).await;
    let long = "make it\n".repeat(20);
    work.ai
        .plays(&[json!([begin(), { "runs": "make it" }, { "runs": long }, finish("Made.")])]);
    let order = work.write("@forge make it").await;
    let over = |answers: &[String]| {
        answers
            .iter()
            .any(|one| one.contains("too long to show you"))
    };
    let said = work.until(&pool, &order, over).await;
    assert!(!said.iter().any(|one| one.contains("Done")), "{said:?}");
    let may = work.ai.notes("may");
    assert_eq!(may[0], Value::Null);
    assert!(may[1].as_str().unwrap().contains("Split it"), "{may:?}");
}

/// "Didn't work" is for one that its person was asked about. One that only looks often finds nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_look_that_finds_nothing_is_no_failure(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let failed = |id: &str| {
        json!({ "update": { "sessionUpdate": "tool_call", "toolCallId": id,
            "title": "Bash", "kind": "execute", "status": "failed" } })
    };
    let ask = json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
        "rawInput": { "command": "make it" } } } });
    // The AI calls the hook's tool itself, which says nothing about the step.
    let itself = json!({ "use": { "tool": "hook",
        "with": { "event": "PreToolUse", "tool": "Bash", "id": "2" } } });
    let play = json!([ask, failed("1"), itself, failed("2"), { "say": "Not made." }]);
    work.ai.plays(&[play]);
    let order = work.write("@forge make it").await;
    work.asks_here("make it").await;
    work.types("y");
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("Not made."));
    work.until(&pool, &order, over).await;
    let order = work.write("@forge show the work").await;
    let one = |answers: &[String]| !answers.is_empty();
    let told = work.until(&pool, &order, one).await;
    assert!(
        told[0].contains("- Runs a command: didn't work\n- Looks something up: no answer"),
        "{told:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_that_dies_or_leaves_its_mode_says_so(pool: PgPool) {
    let work = Work::new(&pool).await;
    let mode = json!({ "update": { "sessionUpdate": "current_mode_update",
        "currentModeId": "bypassPermissions" } });
    work.ai.plays(&[
        json!([begin(), { "die": true }]),
        json!([mode, { "work": "" }]),
        json!([begin(), { "say": "Half of it." }]),
    ]);
    for (order, part) in [
        ("@forge one", "ended in the middle"),
        ("@forge two", "that I don't allow"),
        // It promised something, and never said what came of it.
        ("@forge three", "didn't write down"),
    ] {
        let order = work.write(order).await;
        let said = |answers: &[String]| answers.iter().any(|one| one.contains(part));
        work.until(&pool, &order, said).await;
    }
}

/// An order that's given to the AI in the middle of a job is never done twice, whenever that ends.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_word_at_the_end_of_a_job_isnt_done_twice(pool: PgPool) {
    let work = Work::new(&pool).await;
    work.ai.can(&json!({}), true);
    for (n, how) in ["late", "never", "dies"].into_iter().enumerate() {
        work.ai.plays(&[json!([begin(), { "word": how }])]);
        let first = work.write("@forge look at the shop").await;
        let begun = |answers: &[String]| !answers.is_empty();
        work.until(&pool, &first, begun).await;
        let word = work.write("@forge and send the list").await;
        if how != "late" {
            let told = |answers: &[String]| answers.iter().any(|one| one.contains("can't tell"));
            work.until(&pool, &word, told).await;
        }
        // What comes after has its turn, so the word had none.
        let next = work.write("@forge how many?").await;
        let done = |answers: &[String]| answers.iter().any(|one| one == "Done.");
        work.until(&pool, &next, done).await;
        let words = work.answers(&pool, &word).await;
        assert_eq!(words.len(), usize::from(how != "late"), "{how}: {words:?}");
        let prompts = work.ai.asked("session/prompt");
        assert_eq!(prompts.len(), 2 * (n + 1), "{how}: {prompts:#?}");
    }
}

/// Else an order would run on one whose walls nobody tried.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_claude_code_that_renews_itself_at_the_start_is_looked_at_again(pool: PgPool) {
    let work = Work::new(&pool).await;
    let version = work.env.home.claude_version();
    work.ai.renews(&version, &["2.1.359"]);
    let order = work.write("@forge how many?").await;
    let one = |answers: &[String]| !answers.is_empty();
    assert_eq!(work.until(&pool, &order, one).await, ["Done."]);
    let tools = |session: &Value| session["_meta"]["claudeCode"]["options"]["tools"].clone();
    let opened = work.ai.asked("session/new");
    assert_eq!(opened.len(), 2);
    assert!(
        tools(&opened[0])
            .as_array()
            .unwrap()
            .contains(&"Bash".into())
    );
    assert_eq!(tools(&opened[1]), json!(["Read"]));
    // The first one never got it.
    assert_eq!(work.ai.asked("session/prompt").len(), 1);

    // One that never stops doing so gets no order at all.
    work.ai.renews(&version, &["2.1.358", "2.1.359"]);
    let order = work.write("@forge and now?").await;
    let wont = |answers: &[String]| answers.iter().any(|one| one.contains("doesn't start"));
    work.until(&pool, &order, wont).await;
    assert_eq!(work.ai.asked("session/prompt").len(), 1);
}

/// What its owner wrote and took back, and what a program before it was on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn cut_off_in_the_middle_it_says_so_when_its_back(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.ai.plays(&[json!([begin(), { "work": "" }])]);
    let order = work.write("@forge look").await;
    let one = |answers: &[String]| !answers.is_empty();
    work.until(&pool, &order, one).await;
    // Its message is known by then, too.
    tokio::time::sleep(Duration::from_secs(1)).await;
    work.cut_off();
    work.start().await;
    let cut = |answers: &[String]| answers[0].starts_with("Cut off");
    assert_eq!(work.until(&pool, &order, cut).await.len(), 1);
}

/// The same as in a console: neither by a change nor by taking a task.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_looks_like_a_token_goes_into_no_page(pool: PgPool) {
    let work = Work::new(&pool).await;
    let page = uuid::Uuid::new_v4();
    let token = fs::read_to_string(work.own.token()).unwrap();
    let edit = |text: &str| {
        json!({ "use": { "tool": "edit_page", "with": { "page": page,
            "changes": [{ "append": { "text": text } }] } } })
    };
    let take = json!({ "use": { "tool": "take_task", "with": { "page": page,
        "task": token.trim() } } });
    work.ai.plays(&[json!([
        edit(token.trim()),
        edit("ghp_T3st0nlyN0tReal42q8Zr"),
        take
    ])]);
    let order = work.write("@forge write it down").await;
    let one = |answers: &[String]| !answers.is_empty();
    work.until(&pool, &order, one).await;
    let told = work.ai.notes("told");
    assert_eq!(told.len(), 3);
    for told in told {
        assert!(told.as_str().unwrap().contains("held back"), "{told}");
    }
}

/// Without a tried wall there's nothing but looking, whatever the AI tool lets through.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn walls_that_werent_tried_and_signatures_hold_it_back(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    // It renews itself while the agent runs.
    work.env.home.claude_is("2.1.359 (Claude Code)");
    let steps = ["Bash", "Edit", "Read", "WebFetch", "mcp__yapp__finish"];
    let steps: Vec<_> = steps.map(|tool| json!({ "step": { "tool": tool } })).into();
    // Docs is no way around it. Which pages there are it may know.
    let page = uuid::Uuid::new_v4();
    let pages = [
        json!({ "use": { "tool": "edit_page", "with": { "page": page,
            "changes": [{ "append": { "text": "More" } }] } } }),
        json!({ "use": { "tool": "take_task", "with": { "page": page, "task": "Look" } } }),
        json!({ "use": { "tool": "read_page", "with": {} } }),
    ]
    .to_vec();
    let ask = json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
        "rawInput": { "command": "make it" } } } });
    work.ai.plays(&[json!([steps, pages, vec![ask]].concat())]);
    let order = work.write("@forge look").await;
    let one = |answers: &[String]| !answers.is_empty();
    work.until(&pool, &order, one).await;
    let may: Vec<_> = work.ai.notes("may").iter().map(Value::is_null).collect();
    assert_eq!(may, [false, false, true, false, true]);
    assert_eq!(work.ai.notes("answer")[0]["optionId"], "no");
    let told = work.ai.notes("told");
    let held: Vec<_> = told
        .iter()
        .map(|one| one.as_str().unwrap().contains("only read in Docs"))
        .collect();
    assert_eq!(held, [true, true, false], "{told:?}");
    let options = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(options["tools"], json!(["Read"]));
    let says = work.says_here("only reads").await;
    assert!(
        says.contains("Forge") && says.contains("check --connected"),
        "{says}"
    );

    // Its person wants signatures, and the server can't change that.
    work.cut_off();
    let mut trust = Trust::read(&work.own).unwrap();
    trust.wants_signatures = true;
    trust.keep(&work.own).unwrap();
    work.start().await;
    let before = work.ai.asked("session/prompt").len();
    let order = work.write("@forge look again").await;
    let told = work.until(&pool, &order, one).await;
    assert!(told[0].contains("signed orders only"), "{told:?}");
    assert_eq!(work.ai.asked("session/prompt").len(), before);
}

/// Commands that only look may go unasked, so a wall that nobody could try counts: here the way
/// around the proxy.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_wall_that_couldnt_be_tried_holds_it_back(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let says = work.says_here("It works in that folder").await;
    assert!(
        says.contains("asks before most commands that could change"),
        "{says}"
    );
    let shut = "as they lie in your home folder: node, npm.";
    assert!(says.contains(shut) || !cfg!(target_os = "macos"), "{says}");
    work.cut_off();
    work.ai.plays(&[json!([{ "walls": "walled" }])]);
    assert!(check_connected(&work.env.home).status.success());
    work.ai.forgets();
    work.start().await;
    let says = work.says_here("only reads for now").await;
    assert!(!says.contains("your other files"), "{says}");
    assert!(says.contains("around the sandbox's proxy"), "{says}");
    work.ai.plays(&[json!([{ "say": "Looked." }])]);
    let order = work.write("@forge look").await;
    work.until(&pool, &order, |answers| !answers.is_empty())
        .await;
    let options = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(options["tools"], json!(["Read"]));
}

/// Nobody may be asked before that, and nothing looks after a turn's last step.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_no_wall_holds_here_holds_it_back(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.cut_off();
    as_if_with_a_gap(&work.env.home);
    work.start().await;
    let says = work.says_here("no wall stops this").await;
    assert!(
        says.contains("only reads for now") && says.contains("by renaming one"),
        "{says}"
    );
}

/// The check was in a terminal with another settings folder than the one that the agent is
/// started with, so a command never tried to open the sign-in that's really used.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sign_in_that_wasnt_tried_holds_it_back(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.says_here("It works in that folder").await;
    work.cut_off();
    let elsewhere = work.env.home.path.join(".claude-work");
    fs::create_dir(&elsewhere).unwrap();
    let mut config = Config::read(&work.own).unwrap();
    config.ai.as_mut().unwrap().settings = Some(elsewhere.clone());
    config.keep(&work.own).unwrap();
    // Nothing is there yet that could be read.
    work.start().await;
    work.says_here("It works in that folder").await;
    work.cut_off();
    fs::write(elsewhere.join(".credentials.json"), "another sign-in").unwrap();
    work.start().await;
    let says = work.says_here("only reads for now").await;
    assert!(says.contains("open Claude Code's sign-in"), "{says}");
}

/// The AI can't say why, as each of its steps is refused.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn when_every_step_is_refused_the_channel_hears_why(pool: PgPool) {
    let work = Work::new(&pool).await;
    let step = json!({ "step": { "tool": "Read" } });
    work.ai.plays(&[json!([
        begin(),
        { "wait": 4000 },
        step,
        step,
        { "say": "I couldn't." }
    ])]);
    let order = work.write("@forge look").await;
    let begun = |answers: &[String]| !answers.is_empty();
    work.until(&pool, &order, begun).await;
    let its = work.env.home.shop().join(".claude");
    fs::create_dir_all(&its).unwrap();
    fs::write(its.join("settings.json"), "{}").unwrap();
    let why = "Settings for Claude Code turned up in my folder, so my program refuses";
    let hears = |answers: &[String]| answers.iter().any(|one| one.contains(why));
    work.until(&pool, &order, hears).await;
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("I couldn't."));
    let told = work.until(&pool, &order, over).await;
    let times = told.iter().filter(|one| one.contains(why)).count();
    assert_eq!(times, 1, "{told:?}");
    work.says_here("settings of its own for Claude Code").await;
}

/// A command made it. Nothing may come after that one, so it's looked for right then, and once more when
/// the AI is gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_git_folder_that_a_command_left_is_told_at_once(pool: PgPool) {
    let work = Work::new(&pool).await;
    let writes = |file: &str| json!({ "writes": { "file": file, "text": "x" } });
    let why = "A new git folder turned up in my folder, so my program refuses";
    let hears = |answers: &[String]| answers.iter().any(|one| one.contains(why));
    work.ai.plays(&[
        json!([begin(), { "runs": "make one" }, writes("lib/.git/config"), { "ran": null },
            { "stay": null }, { "say": "Done." }]),
        json!([begin(), writes("lib/.git/config"), { "say": "Done." }]),
    ]);
    let order = work.write("@forge make it").await;
    work.until(&pool, &order, hears).await;
    work.ai.may_go_on();
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    work.until(&pool, &order, over).await;
    fs::remove_dir_all(work.env.home.shop().join("lib")).unwrap();
    let order = work.write("@forge make it again").await;
    let told = work.until(&pool, &order, hears).await;
    let times = told.iter().filter(|one| one.contains(why)).count();
    assert_eq!(times, 1, "{told:?}");
}

/// A no is said as one, and each question tells its person.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_no_it_never_says_done(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let ask = |id: &str| {
        json!({ "ask": { "call": { "toolCallId": id, "kind": "execute",
            "rawInput": { "command": format!("make {id}") } } } })
    };
    work.ai
        .plays(&[json!([ask("one"), ask("two"), { "say": "Not made." }])]);
    let order = work.write("@forge make them").await;
    let asked = |answers: &[String], times: usize| {
        let asks = answers.iter().filter(|one| one.contains("I need a yes"));
        asks.count() == times
    };
    for (times, command) in [(1, "make one"), (2, "make two")] {
        work.asks_here(command).await;
        work.until(&pool, &order, |answers| asked(answers, times))
            .await;
        work.types("n");
    }
    let no = "You said no to a command, so that part isn't done.";
    let over = |answers: &[String]| {
        answers.iter().any(|one| one.ends_with(no))
            && answers.iter().any(|one| one.contains("Not made."))
    };
    let told = work.until(&pool, &order, over).await;
    assert!(!told.iter().any(|one| one.contains("Done")), "{told:?}");
}

/// Nobody could say stop then.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_the_server_it_pauses_and_says_why(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.cut_off();
    let mut config = Config::read(&work.own).unwrap();
    // At once, so that nobody waits a minute here: every moment without a word is too long.
    config.ai.as_mut().unwrap().pause_without_server = 0;
    config.keep(&work.own).unwrap();
    work.start().await;
    work.ai.plays(&[json!([{ "work": "" }])]);
    let order = work.write("@forge look").await;
    let paused = |answers: &[String]| answers.iter().any(|one| one.starts_with("Paused"));
    let told = work.until(&pool, &order, paused).await;
    let why = "I didn't hear from YAPP";
    assert!(told.iter().any(|one| one.contains(why)), "{told:?}");
    work.says_here(why).await;
}
