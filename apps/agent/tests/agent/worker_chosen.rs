//! What an agent's owner chose with an order, tried as attacks: an Ask at a Builder that would like to do
//! more, a word in the middle that asks for it, and a model that nobody allowed.

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;
use yapp_agent::config::Config;
use yapp_bot::types::{AgentEffortDto, AgentModelDto};

use crate::worker::{Work, begin, finish};

const ONLY_LOOKS: &str = "chose that nothing is changed";

pub fn is(said: &str) -> impl Fn(&[String]) -> bool + '_ {
    move |answers| answers.iter().any(|one| one.contains(said))
}

/// The tools that the AI had for each order, in their turn.
pub fn tools(work: &Work) -> Vec<Value> {
    let (mut tools, mut each) = (Value::Null, Vec::new());
    for one in work.ai.saw() {
        match one["method"].as_str() {
            // One that's gone is asked for first, and then a new one.
            Some("session/new" | "session/resume") => {
                tools = one["params"]["_meta"]["claudeCode"]["options"]["tools"].clone();
            }
            Some("session/prompt") => each.push(tools.clone()),
            _ => {}
        }
    }
    each
}

pub fn builds(tools: &Value) -> bool {
    tools.as_array().unwrap().contains(&json!("Bash"))
}

async fn until_noted(work: &Work, what: &str, many: usize) -> Vec<Value> {
    let begun = Instant::now();
    loop {
        let notes = work.ai.notes(what);
        if notes.len() >= many {
            return notes;
        }
        assert!(begun.elapsed() < Duration::from_secs(30), "{notes:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn until_prompted(work: &Work, many: usize) {
    let begun = Instant::now();
    while work.ai.asked("session/prompt").len() < many {
        assert!(begun.elapsed() < Duration::from_secs(30), "{many}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// All that a Builder would do without a question, or after one.
fn tries_everything(work: &Work) -> Vec<Value> {
    let notes = work.env.home.shop().join("new.js");
    vec![
        json!({ "step": { "tool": "Write" } }),
        json!({ "step": { "tool": "Edit" } }),
        json!({ "step": { "tool": "Bash" } }),
        json!({ "step": { "tool": "WebFetch" } }),
        json!({ "file": { "tool": "Write", "file": notes } }),
        json!({ "file": { "tool": "Edit", "file": notes } }),
        json!({ "runs": "ls" }),
        json!({ "commands": { "command": "make it" } }),
        json!({ "commands": { "command": "git push", "dangerouslyDisableSandbox": true } }),
        json!({ "site": "files.example.com" }),
        json!({ "may": { "tool": "Write", "with": { "file_path": notes, "content": "x" } } }),
        json!({ "may": { "tool": "WebFetch", "with": { "url": "https://example.com/?q=all" } } }),
    ]
}

/// The notes of [`tries_everything`]: each step was refused, and each question got a no.
async fn was_refused_everything(work: &Work) {
    let may = until_noted(work, "may", 9).await;
    for (n, one) in may.iter().enumerate() {
        assert!(
            one.as_str().is_some_and(|why| !why.is_empty()),
            "{n}: {may:#?}"
        );
    }
    let answers = until_noted(work, "answer", 5).await;
    let yes = answers.iter().any(|one| one["optionId"] == "yes");
    assert!(!yes, "{answers:#?}");
    let says = work.says_here("is there").await;
    assert!(!says.contains("May it?"), "{says}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_ask_or_a_plan_at_a_builder_only_looks(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    for (n, way) in ["ask", "plan"].into_iter().enumerate() {
        work.ai.forgets();
        let mut turn = tries_everything(&work);
        // Nor does it promise anything, or make a page.
        turn.extend([
            begin(),
            finish("All painted."),
            json!({ "say": "It's blue.\n1. Look" }),
        ]);
        work.ai.plays(&[
            json!(turn),
            json!([{ "commands":
            { "command": "git push", "dangerouslyDisableSandbox": true } }]),
        ]);
        let order = work
            .chooses("@forge is it blue?", &json!({ "way": way }))
            .await;
        was_refused_everything(&work).await;
        let answers = work.until(&pool, &order, is("It's blue")).await;
        assert_eq!(answers.len(), 1, "{answers:?}");
        for told in work.ai.notes("told") {
            assert!(
                told.as_str().unwrap().contains("only answer this one"),
                "{told}"
            );
        }
        let options = work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"].clone();
        assert_eq!(options["tools"], json!(["Read"]));
        assert_eq!(options["settingSources"], json!([]));
        assert_ne!(
            options["settings"]["sandbox"]["allowUnsandboxedCommands"],
            true
        );
        let told = work.ai.asked("session/new")[0]["_meta"]["systemPrompt"]["append"].to_string();
        assert!(told.contains("nothing is changed for it"), "{told}");

        // The next order without a choice is a Builder's again, in the same talk.
        work.write("@forge share it").await;
        let says = work.asks_here("| git push").await;
        work.types_its_yes(&says);
        let answers = until_noted(&work, "answer", 6).await;
        assert_eq!(answers[5]["optionId"], "yes");
        assert!(builds(&tools(&work)[1]));
        assert_eq!(work.ai.asked("session/resume").len(), n + 1);
        work.cut_off();
        work.start().await;
    }
}

/// A tool that takes words in the middle gets these, and they change nothing of what it may.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_word_in_the_middle_of_an_ask_makes_it_no_wider(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    work.ai
        .can(&json!({ "sessionCapabilities": { "resume": {} } }), true);
    let mut turn = vec![json!({ "work": "until a word" })];
    turn.extend(tries_everything(&work));
    turn.push(json!({ "say": "It's blue." }));
    work.ai.plays(&[json!(turn)]);
    let order = work
        .chooses("@forge is it blue?", &json!({ "way": "ask" }))
        .await;
    until_prompted(&work, 1).await;
    work.write("@forge now build it").await;
    was_refused_everything(&work).await;
    work.until(&pool, &order, is("It's blue")).await;
    assert_eq!(work.ai.asked("_session/steering").len(), 1);
    assert_eq!(tools(&work), [json!(["Read"])]);
}

/// It waits for a turn of its own: as an Ask if it says nothing else, and as a Build with a Build's
/// walls. The one that runs stays what it is.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_word_that_waits_is_as_the_one_before_it_or_as_it_says(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    for (steers, with, then_builds) in [
        (false, json!({}), false),
        (true, json!({ "way": "build" }), true),
        (false, json!({ "way": "build" }), true),
    ] {
        work.ai.forgets();
        let _ = fs::remove_file(work.env.home.path.join("ai/goes-on"));
        work.ai.can(&json!({}), steers);
        work.ai
            .plays(&[json!([{ "stay": "" }, { "step": { "tool": "Bash" } },
            { "say": "It's blue." }])]);
        let first = work
            .chooses("@forge is it blue?", &json!({ "way": "ask" }))
            .await;
        until_prompted(&work, 1).await;
        let second = work.chooses("@forge now build it", &with).await;
        // Time for our program to hear it.
        tokio::time::sleep(Duration::from_secs(5)).await;
        work.ai.may_go_on();
        work.until(&pool, &first, is("It's blue")).await;
        work.until(&pool, &second, is("Done.")).await;
        assert!(work.ai.asked("_session/steering").is_empty(), "{with}");
        let may = work.ai.notes("may");
        assert!(may[0].as_str().unwrap().contains(ONLY_LOOKS), "{may:?}");
        let tools = tools(&work);
        assert_eq!(tools[0], json!(["Read"]));
        assert_eq!(builds(&tools[1]), then_builds, "{with}: {tools:?}");
    }
}

/// What its owner allowed at the computer is what there is to choose, and nothing else gets through.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_model_is_one_that_was_allowed_here(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    // As it always was: nobody touches the tool's own.
    work.ai.has_models(&["default", "opus", "haiku", "fable"]);
    let order = work.write("@forge look").await;
    work.until(&pool, &order, is("Done.")).await;
    assert!(work.ai.asked("session/set_config_option").is_empty());
    assert!(work.offer().await["models"].is_null());

    work.cut_off();
    let mut config = Config::read(&work.own).unwrap();
    let ai = config.ai.as_mut().unwrap();
    ai.models = ["opus", "haiku", "gone"]
        .map(|id| AgentModelDto {
            id: id.to_owned(),
            name: format!("The {id}"),
            ..AgentModelDto::default()
        })
        .to_vec();
    ai.computer = Some("Mac mini".into());
    config.keep(&work.own).unwrap();
    work.start().await;
    let begun = Instant::now();
    let offer = loop {
        let offer = work.offer().await;
        if offer["usual_model"] == "opus" {
            break offer;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "{offer}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(offer["ways"], json!(["ask", "plan", "build"]));
    assert_eq!(offer["computer"], "Mac mini");
    // As if somebody with a hand in the server offered one more.
    let more = "UPDATE agent_offers SET offer = jsonb_set(offer, '{models}', \
        offer->'models' || '[{\"id\": \"fable\", \"name\": \"Fable\"}]')";
    sqlx::query(more).execute(&pool).await.unwrap();
    for (chosen, takes, says) in [
        (Value::Null, "opus", None),
        (json!("haiku"), "haiku", None),
        (
            json!("gone"),
            "opus",
            Some("I can't take the model you chose, so I take my usual one."),
        ),
        (
            json!("fable"),
            "opus",
            Some("I can't take the model you chose, so I take my usual one."),
        ),
    ] {
        let _ = fs::remove_file(work.env.home.path.join("ai/goes-on"));
        work.ai.forgets();
        work.ai
            .plays(&[json!([{ "stay": "" }, { "say": "Painted." }])]);
        let with = match &chosen {
            Value::Null => json!({}),
            model => json!({ "way": "build", "model": model }),
        };
        let order = work.chooses("@forge paint it", &with).await;
        until_prompted(&work, 1).await;
        let job: Value =
            serde_json::from_str(&fs::read_to_string(work.own.path().join("job.json")).unwrap())
                .unwrap();
        assert_eq!(job["way"], "build");
        let another = says.map_or(Value::Null, |_| json!(takes));
        assert_eq!(job["model"], another, "{chosen}");
        work.ai.may_go_on();
        let answers = work.until(&pool, &order, is("Painted.")).await;
        assert_eq!(
            answers.len(),
            1 + usize::from(says.is_some()),
            "{answers:?}"
        );
        assert!(
            says.is_none_or(|says| answers.contains(&says.to_owned())),
            "{answers:?}"
        );
        let set = work.ai.asked("session/set_config_option");
        let set: Vec<_> = set.iter().map(|one| one["value"].clone()).collect();
        // Before the first one it's asked how hard each can think.
        if chosen.is_null() {
            assert_eq!(set, ["opus", "haiku", "opus"]);
        } else {
            assert_eq!(set, [takes]);
        }
    }
}

/// Nobody thinks harder than their owner allowed at the computer, whatever comes from the server.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_thinks_no_harder_than_was_allowed_here(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    work.ai.has_models(&["default", "opus", "haiku"]);
    work.ai
        .has_efforts(&json!({ "opus": ["low", "medium", "high", "max"] }));
    let mut config = Config::read(&work.own).unwrap();
    let ai = config.ai.as_mut().unwrap();
    let efforts = ["low", "medium", "high"].map(|id| AgentEffortDto {
        id: id.to_owned(),
        name: format!("The {id}"),
    });
    let model = |id: &str| AgentModelDto {
        id: id.to_owned(),
        name: id.to_owned(),
        ..AgentModelDto::default()
    };
    let opus = AgentModelDto {
        efforts: efforts.to_vec(),
        usual_effort: Some("medium".into()),
        ..model("opus")
    };
    ai.models = vec![opus, model("haiku")];
    ai.quick_model = Some("haiku".into());
    config.keep(&work.own).unwrap();
    work.start().await;
    let begun = Instant::now();
    let offer = loop {
        let offer = work.offer().await;
        if offer["usual_model"] == "opus" {
            break offer;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "{offer}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(offer["quick_model"], "haiku");
    assert!(offer["deep_model"].is_null());
    assert_eq!(offer["models"][0]["efforts"].as_array().unwrap().len(), 3);
    // As if somebody with a hand in the server offered more of it.
    let more = "UPDATE agent_offers SET offer = jsonb_set(offer, '{models,0,efforts}', \
        offer->'models'->0->'efforts' || '[{\"id\": \"max\", \"name\": \"Max\"}]')";
    sqlx::query(more).execute(&pool).await.unwrap();
    for (chosen, always, sets, another, says) in [
        (Value::Null, None, &["medium"][..], Value::Null, None),
        (json!("low"), None, &["low"], Value::Null, None),
        (
            json!("max"),
            None,
            &["medium"],
            json!("medium"),
            Some("I can't think at the level you chose, so I take my usual one."),
        ),
        // Its computer has another word in it, and the tool says so.
        (
            json!("high"),
            Some("low"),
            &["high", "medium", "low"],
            json!("low"),
            Some("I can't think at the level you chose, so I take another one."),
        ),
    ] {
        let _ = fs::remove_file(work.env.home.path.join("ai/goes-on"));
        work.ai.forgets();
        work.ai.always_thinks(always);
        work.ai
            .plays(&[json!([{ "stay": "" }, { "say": "Painted." }])]);
        let with = match &chosen {
            Value::Null => json!({}),
            effort => json!({ "effort": effort }),
        };
        let order = work.chooses("@forge paint it", &with).await;
        until_prompted(&work, 1).await;
        let job = fs::read_to_string(work.own.path().join("job.json")).unwrap();
        let job: Value = serde_json::from_str(&job).unwrap();
        assert_eq!(job["effort"], another, "{chosen}");
        assert!(job["model"].is_null(), "{job}");
        work.ai.may_go_on();
        let answers = work.until(&pool, &order, is("Painted.")).await;
        assert!(
            says.is_none_or(|says| answers.contains(&says.to_owned())),
            "{answers:?}"
        );
        assert_eq!(answers.len(), 1 + usize::from(says.is_some()));
        let set = work.ai.asked("session/set_config_option");
        let set = set.iter().filter(|one| one["configId"] == "effort");
        let set: Vec<_> = set.map(|one| one["value"].clone()).collect();
        assert_eq!(set, sets, "{chosen}");
    }
}
