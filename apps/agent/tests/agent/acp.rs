//! Our side of the Agent Client Protocol, with a made-up AI tool.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::{Instant, timeout};
use yapp_agent::acp::{Ai, End, How, Kind, Question, Session, Step, Task, TaskHow, Tells, Wanted};
use yapp_agent::alone::Alone;
use yapp_bot::types::AgentDoingKind;

use crate::made_up_ai::{MODE, MadeUp};
use crate::made_up_console::OURS;

struct Env {
    _dir: tempfile::TempDir,
    ai: MadeUp,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let ai = MadeUp::new(dir.path());
        Env { _dir: dir, ai }
    }

    async fn start(&self) -> anyhow::Result<Ai> {
        Ai::start(Alone::new(Path::new(OURS), self.ai.program())).await
    }

    async fn open(&self, before: Option<&str>) -> (Ai, String, bool) {
        let mut ai = self.start().await.unwrap();
        let opened = ai.open(&session(before)).await.unwrap();
        (ai, opened.id, opened.goes_on)
    }
}

fn session(before: Option<&str>) -> Session<'_> {
    Session {
        folder: Path::new("/shop"),
        server: json!({ "name": "yapp", "command": "/yapp-agent", "args": [], "env": [] }),
        meta: json!({ "walls": true }),
        mode: MODE,
        before,
        models: Vec::new(),
        learn: Vec::new(),
    }
}

async fn next(ai: &mut Ai) -> anyhow::Result<Tells> {
    let next = timeout(Duration::from_secs(20), ai.next()).await;
    next.expect("it told nothing")
}

/// All it tells in one turn.
async fn turn(ai: &mut Ai, turn: &str) -> Vec<Tells> {
    ai.prompt(turn).unwrap();
    let mut told = Vec::new();
    loop {
        told.push(next(ai).await.unwrap());
        if matches!(told.last(), Some(Tells::Ended(_))) {
            return told;
        }
    }
}

async fn question(ai: &mut Ai) -> Question {
    loop {
        if let Tells::Asks(question) = next(ai).await.unwrap() {
            return question;
        }
    }
}

fn is_there(process: &Value) -> bool {
    let listed = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &process.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8(listed.stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[tokio::test]
async fn a_turn_tells_its_plan_and_its_steps() {
    let env = Env::new();
    env.ai.plays(&[json!([
        { "plan": [["Look", "completed"], ["Build", "in_progress"], ["Test", "pending"]] },
        { "update": { "sessionUpdate": "tool_call", "toolCallId": "1", "title": "Read lib.rs",
            "kind": "read", "status": "pending", "locations": [{ "path": "/shop/lib.rs" }] } },
        { "update": { "sessionUpdate": "tool_call_update", "toolCallId": "1",
            "status": "completed" } },
        { "update": { "sessionUpdate": "something_new" } },
        { "helper": { "id": "h", "state": "running" } },
        { "helper": { "id": "h", "state": "idle" } },
        { "say": "There." },
    ])]);
    let (mut ai, _, goes_on) = env.open(None).await;
    assert!(!goes_on);
    let task = |title: &str, how| Task {
        title: title.into(),
        how,
    };
    let step = |kind, does: Option<AgentDoingKind>, file: Option<&str>, how| {
        Tells::Step(Step {
            id: "1".into(),
            begins: does.is_some(),
            kind,
            does,
            file: file.map(str::to_owned),
            how: Some(how),
            refused: false,
        })
    };
    assert_eq!(
        turn(&mut ai, "Build it").await,
        [
            Tells::Plan(vec![
                task("Look", TaskHow::Done),
                task("Build", TaskHow::Now),
                task("Test", TaskHow::Open),
            ]),
            step(
                Some(Kind::Read),
                Some(AgentDoingKind::Reading),
                Some("/shop/lib.rs"),
                How::Open,
            ),
            step(None, None, None, How::Done),
            Tells::Helper("h".into(), true),
            Tells::Helper("h".into(), false),
            Tells::Said("There.".into()),
            Tells::Ended(End::Done),
        ]
    );
    let begun = &env.ai.asked("session/new")[0];
    assert_eq!(begun["cwd"], "/shop");
    assert_eq!(begun["mcpServers"][0]["name"], "yapp");
    assert_eq!(begun["_meta"], json!({ "walls": true }));
    assert_eq!(
        env.ai.asked("session/prompt")[0]["prompt"],
        json!([{ "type": "text", "text": "Build it" }])
    );
    ai.end().await;
}

/// What it thinks and keeps in mind stays there: only that it does so is told.
#[tokio::test]
async fn that_it_thinks_and_compacts_is_told_and_not_what() {
    let env = Env::new();
    let text = json!({ "type": "text", "text": "secret thought" });
    let compacts = |status: &str| {
        json!({ "update": { "sessionUpdate": "compaction_update", "compactionId": "c",
            "status": status, "summary": [text] } })
    };
    env.ai.plays(&[json!([
        { "update": { "sessionUpdate": "agent_thought_chunk", "content": text } },
        compacts("in_progress"),
        { "update": { "sessionUpdate": "compaction_summary_chunk", "compactionId": "c",
            "content": text } },
        compacts("completed"),
    ])]);
    let (mut ai, ..) = env.open(None).await;
    // Without this it may not send them.
    let hello = &env.ai.asked("initialize")[0]["clientCapabilities"];
    assert_eq!(hello["session"]["compaction"], json!({}));
    let told = turn(&mut ai, "x").await;
    assert!(!format!("{told:?}").contains("secret"), "{told:?}");
    let [Tells::Thinks, Tells::Step(begins), Tells::Step(ends), _] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!((begins.begins, begins.how), (true, Some(How::Open)));
    assert_eq!(begins.does, Some(AgentDoingKind::Compacting));
    assert_eq!((&ends.id, ends.how), (&begins.id, Some(How::Done)));
    ai.end().await;
}

/// They'd run in our process, outside the sandbox.
#[tokio::test]
async fn files_and_terminal_are_refused() {
    let env = Env::new();
    let wants = [
        "fs/read_text_file",
        "fs/write_text_file",
        "terminal/create",
        "elicitation/create",
    ];
    env.ai
        .plays(&[json!(wants.map(|want| json!({ "want": want })))]);
    let (mut ai, ..) = env.open(None).await;
    assert_eq!(turn(&mut ai, "x").await, [Tells::Ended(End::Done)]);
    assert_eq!(env.ai.notes("answer"), [-32601; 4]);
    let hello = &env.ai.asked("initialize")[0]["clientCapabilities"];
    assert_eq!(
        hello["fs"],
        json!({ "readTextFile": false, "writeTextFile": false })
    );
    assert_eq!(hello["terminal"], false);
    ai.end().await;
}

#[tokio::test]
async fn a_yes_is_for_once_and_a_no_is_a_no() {
    let env = Env::new();
    let call =
        json!({ "toolCallId": "1", "kind": "execute", "rawInput": { "command": "make it" } });
    env.ai.plays(&[json!([
        { "ask": { "call": call } },
        { "ask": { "call": call } },
        // The command stood in the step, and the title is no command.
        { "ask": { "call": { "toolCallId": "1", "title": "other" } } },
        { "ask": { "call": { "toolCallId": "2", "title": "`rm x`", "kind": "execute" } } },
        { "ask": { "call": call, "session": "somebody-else" } },
    ])]);
    let (mut ai, ..) = env.open(None).await;
    // One it asks with a step before, so the command is known by then.
    ai.prompt("x").unwrap();
    let first = question(&mut ai).await;
    assert_eq!(
        (first.kind, first.command.as_deref()),
        (Kind::Run, Some("make it"))
    );
    ai.may(&first.id, true).unwrap();
    // A second answer to the same one goes nowhere.
    ai.may(&first.id, true).unwrap();
    let second = question(&mut ai).await;
    ai.may(&second.id, false).unwrap();
    let third = question(&mut ai).await;
    assert_eq!(third.command, None);
    ai.may(&third.id, false).unwrap();
    let fourth = question(&mut ai).await;
    assert_eq!((fourth.kind, fourth.command), (Kind::Run, None));
    ai.may(&fourth.id, false).unwrap();
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Ended(End::Done));
    let picked = |option: &str| json!({ "outcome": "selected", "optionId": option });
    let no = picked("no");
    assert_eq!(
        env.ai.notes("answer"),
        [picked("yes"), no.clone(), no.clone(), no, json!(-32601)]
    );
    ai.end().await;
}

#[tokio::test]
async fn cancelled_its_questions_are_a_no_and_the_turn_ends() {
    let env = Env::new();
    let call = json!({ "toolCallId": "1", "kind": "execute", "rawInput": { "command": "x" } });
    env.ai
        .plays(&[json!([{ "ask": { "call": call } }, { "work": "" }])]);
    let (mut ai, ..) = env.open(None).await;
    ai.prompt("x").unwrap();
    let asked = question(&mut ai).await;
    ai.cancel().unwrap();
    // Too late.
    ai.may(&asked.id, true).unwrap();
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Ended(End::Cancelled));
    assert_eq!(env.ai.notes("answer"), [json!({ "outcome": "cancelled" })]);
    ai.end().await;
}

/// Also what left its group, and when it doesn't listen any more.
#[tokio::test]
async fn it_ends_with_all_it_started() {
    let env = Env::new();
    env.ai
        .plays(&[json!([{ "child": true }, { "hang": true }])]);
    let (mut ai, ..) = env.open(None).await;
    ai.prompt("x").unwrap();
    let begun = Instant::now();
    while env.ai.notes("child").is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let child = env.ai.notes("child").remove(0);
    assert!(is_there(&child));
    ai.cancel().unwrap();
    let asked = Instant::now();
    ai.end().await;
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    assert!(!is_there(&child));
}

#[tokio::test]
async fn a_session_goes_on_after_a_restart() {
    for can in [
        json!({ "loadSession": true }),
        json!({ "sessionCapabilities": { "resume": {} } }),
    ] {
        let env = Env::new();
        env.ai.can(&can, false);
        let (ai, first, _) = env.open(None).await;
        ai.end().await;
        let (mut ai, again, goes_on) = env.open(Some(&first)).await;
        assert_eq!((&again, goes_on), (&first, true));
        // The walls go along each time, and what's told again isn't new.
        let how = if can["loadSession"] == true {
            "load"
        } else {
            "resume"
        };
        let opened = &env.ai.asked(&format!("session/{how}"))[0];
        assert_eq!(opened["_meta"], json!({ "walls": true }));
        assert_eq!(opened["mcpServers"][0]["name"], "yapp");
        let told = turn(&mut ai, "x").await;
        assert_eq!(told, [Tells::Said("Done.".into()), Tells::Ended(End::Done)]);
        ai.end().await;
        // One that's gone begins anew.
        let (ai, new, goes_on) = env.open(Some("gone")).await;
        assert!(!goes_on && new != "gone");
        ai.end().await;
    }
    // Nor is a tool asked for what it can't.
    let env = Env::new();
    env.ai.can(&json!({}), false);
    let (ai, _, goes_on) = env.open(Some("before")).await;
    assert!(!goes_on && env.ai.asked("session/load").is_empty());
    ai.end().await;
}

/// It takes the first one from its person's own settings, and that could be one that asks nobody.
#[tokio::test]
async fn it_begins_in_the_mode_it_was_told() {
    let env = Env::new();
    env.ai.begins_in("acceptEdits");
    let (ai, id, _) = env.open(None).await;
    let set = env.ai.asked("session/set_mode");
    assert_eq!(set, [json!({ "sessionId": id, "modeId": MODE })]);
    ai.end().await;
}

fn wants(id: &str, efforts: &[&str]) -> Wanted {
    Wanted {
        id: id.to_owned(),
        efforts: efforts.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// How hard it thinks is what it says when it's asked, and not that it was told so.
#[tokio::test]
async fn it_thinks_as_hard_as_it_was_told_or_not_at_all() {
    let env = Env::new();
    env.ai.has_models(&["default", "opus", "haiku"]);
    env.ai
        .has_efforts(&json!({ "opus": ["low", "medium", "high", "max"] }));
    let open = async |efforts: &[&str]| {
        env.ai.forgets();
        let mut ai = env.start().await.unwrap();
        let session = Session {
            models: vec![wants("opus", efforts), wants("haiku", efforts)],
            ..session(None)
        };
        let opened = ai.open(&session).await;
        ai.end().await;
        let set = env.ai.asked("session/set_config_option");
        let set = set.iter().filter(|one| one["configId"] == "effort");
        let set: Vec<_> = set.map(|one| one["value"].clone()).collect();
        (opened, set)
    };
    let (opened, set) = open(&["high", "low"]).await;
    let opened = opened.unwrap();
    assert_eq!(opened.effort.as_deref(), Some("high"));
    assert_eq!(set, ["high"]);
    let (model, can) = &opened.efforts[0];
    let can: Vec<_> = can.iter().map(|one| &*one.id).collect();
    assert_eq!(
        (&**model, &can[..]),
        ("opus", &["low", "medium", "high", "max"][..])
    );
    // Nobody allowed any: it's never touched.
    let (opened, set) = open(&[]).await;
    assert!(opened.unwrap().effort.is_none() && set.is_empty());
    // One that it doesn't list isn't said.
    let (opened, set) = open(&["ultra", "low"]).await;
    assert_eq!(opened.unwrap().effort.as_deref(), Some("low"));
    assert_eq!(set, ["low"]);
    // Its computer has another word in it.
    env.ai.always_thinks(Some("low"));
    let (opened, set) = open(&["high", "low"]).await;
    assert_eq!(opened.unwrap().effort.as_deref(), Some("low"));
    assert_eq!(set, ["high", "low"]);
    env.ai.always_thinks(Some("max"));
    let why = open(&["high", "low"]).await.0.unwrap_err().to_string();
    assert!(why.contains("doesn't think as you allowed"), "{why}");
    // It lists none any more, so nobody knows how hard it thinks.
    env.ai.always_thinks(None);
    env.ai.has_efforts(&json!({}));
    let (opened, set) = open(&["high", "low"]).await;
    let why = opened.unwrap_err().to_string();
    assert!(why.contains("doesn't think as you allowed"), "{why}");
    assert!(set.is_empty(), "{set:?}");
    assert!(open(&[]).await.0.is_ok());
}

/// Only one that's on its list, by its very name. And the mode is said again after: a model can have
/// another one.
#[tokio::test]
async fn it_works_with_a_model_that_it_was_told_or_not_at_all() {
    let env = Env::new();
    let with = |models: &[&str]| Session {
        models: models.iter().map(|id| wants(id, &[])).collect(),
        ..session(None)
    };
    // One that says nothing of models takes none.
    let mut ai = env.start().await.unwrap();
    ai.open(&with(&["opus"])).await.unwrap_err();
    ai.end().await;

    env.ai.has_models(&["default", "opus", "haiku"]);
    let mut ai = env.start().await.unwrap();
    let opened = ai.open(&with(&[])).await.unwrap();
    assert_eq!(opened.model.as_deref(), Some("default"));
    let ids: Vec<_> = opened.models.iter().map(|one| &*one.id).collect();
    assert_eq!(ids, ["default", "opus", "haiku"]);
    assert!(env.ai.asked("session/set_config_option").is_empty());
    ai.end().await;

    let mut ai = env.start().await.unwrap();
    let opened = ai.open(&with(&["hai", "haiku", "opus"])).await.unwrap();
    assert_eq!(opened.model.as_deref(), Some("haiku"));
    let id = &opened.id;
    let set = env.ai.asked("session/set_config_option");
    let haiku = json!({ "sessionId": id, "configId": "model", "value": "haiku" });
    assert_eq!(set, [haiku]);
    let mode = json!({ "sessionId": id, "modeId": MODE });
    assert_eq!(env.ai.asked("session/set_mode"), [mode]);
    ai.end().await;

    let mut ai = env.start().await.unwrap();
    let why = ai.open(&with(&["sonnet"])).await.unwrap_err().to_string();
    assert!(why.contains("none of the models that you allowed"), "{why}");
    ai.end().await;
}

#[tokio::test]
async fn a_word_in_the_middle_goes_in_where_the_tool_can() {
    let env = Env::new();
    assert!(!env.start().await.unwrap().can.steer);
    env.ai.can(&json!({}), true);
    env.ai.plays(&[json!([{ "work": "until a word" }])]);
    let (mut ai, ..) = env.open(None).await;
    assert!(ai.can.steer);
    ai.prompt("x").unwrap();
    ai.steer("and y").unwrap();
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Steered(true));
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Ended(End::Done));
    ai.end().await;
}

/// Else whoever gave the word would take it for one that never got in.
#[tokio::test]
async fn a_turn_ends_after_the_answer_about_a_word_in_it() {
    let env = Env::new();
    env.ai.can(&json!({}), true);
    env.ai
        .plays(&[json!([{ "word": "late" }]), json!([{ "word": "never" }])]);
    let (mut ai, ..) = env.open(None).await;
    ai.prompt("x").unwrap();
    ai.steer("and y").unwrap();
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Steered(true));
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Ended(End::Done));
    // It isn't waited for without end.
    ai.prompt("x").unwrap();
    ai.steer("and y").unwrap();
    assert_eq!(next(&mut ai).await.unwrap(), Tells::Ended(End::Done));
    ai.end().await;
}

#[tokio::test]
async fn one_that_dies_or_speaks_nonsense_is_an_error() {
    let env = Env::new();
    env.ai.plays(&[
        json!([{ "raw": "{broken" }, { "raw": "[1]" }, { "raw": "" }, { "say": "Still here." }]),
        json!(vec![json!({ "raw": "nonsense" }); 30]),
    ]);
    let (mut ai, ..) = env.open(None).await;
    let told = turn(&mut ai, "x").await;
    assert_eq!(told[0], Tells::Said("Still here.".into()));
    ai.prompt("x").unwrap();
    let why = next(&mut ai).await.unwrap_err().to_string();
    assert!(why.contains("doesn't speak"), "{why}");
    ai.end().await;

    env.ai.plays(&[json!([{ "die": true }])]);
    let (mut ai, ..) = env.open(None).await;
    ai.prompt("x").unwrap();
    let why = next(&mut ai).await.unwrap_err().to_string();
    assert!(why.contains("ended"), "{why}");
    ai.end().await;

    env.ai.says_hello(&json!({ "protocolVersion": 2 }));
    assert!(env.start().await.is_err());
}

/// It waits for us, however much it has to tell, and a Stop gets by.
#[tokio::test]
async fn a_flood_fills_nothing() {
    let env = Env::new();
    env.ai.plays(&[json!([{ "flood": 200_000 }])]);
    let (mut ai, ..) = env.open(None).await;
    ai.prompt("x").unwrap();
    for _ in 0..1000 {
        assert!(matches!(next(&mut ai).await.unwrap(), Tells::Step(_)));
    }
    let asked = Instant::now();
    ai.cancel().unwrap();
    ai.end().await;
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
}

/// In its person's terminal a command could type a yes to its own question.
#[tokio::test]
async fn it_has_no_part_in_the_terminal() {
    let env = Env::new();
    env.ai.plays(&[json!([{ "session": true }])]);
    let (mut ai, ..) = env.open(None).await;
    turn(&mut ai, "go").await;
    let its = env.ai.notes("session").remove(0);
    let ours = nix::unistd::getsid(None).unwrap().as_raw();
    assert_eq!(its["terminal"], false);
    assert!(its["session"] != ours, "{its}");
    // One of its own, by which all of it is ended.
    assert_eq!(its["session"], its["id"]);
}

/// Something that's started right when it's asked to end is ended too.
#[tokio::test]
async fn what_began_while_it_ended_is_gone_too() {
    let env = Env::new();
    env.ai.plays(&[json!([{ "late": true }])]);
    let (mut ai, ..) = env.open(None).await;
    turn(&mut ai, "go").await;
    ai.end().await;
    let late = env.ai.late();
    // One that was ended has its number until the system took it away.
    let is_there = || nix::sys::signal::kill(nix::unistd::Pid::from_raw(late), None).is_ok();
    let since = Instant::now();
    while is_there() && since.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!is_there(), "{late} still runs");
}
