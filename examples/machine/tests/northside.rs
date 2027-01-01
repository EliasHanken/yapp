//! The library with the showcase's pretend machine, each story of it, without Docker and
//! twenty times as fast. What needs a disk that's full is in `scripts/check-northside.sh`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use yapp_machine::state::{Condition, Kind, Program, What};
use yapp_machine::{Action, Answer, Id, Machine, State};

const PROGRAM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/showcase/machine/northside"
);
/// A busy computer is slower than twenty times.
const PATIENCE: Duration = Duration::from_secs(60);

/// A Northside of its own.
struct Northside {
    first: Child,
    machine: Machine,
    /// `env`, its settings and the program, for what the library can't ask.
    command: Vec<String>,
    _folder: TempDir,
}

impl Northside {
    async fn new() -> Northside {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path.display().to_string()
        };
        let command = vec![
            "env".to_owned(),
            format!("NORTHSIDE_HOME={}", at("home")),
            format!("NORTHSIDE_RUN={}", at("run")),
            "NORTHSIDE_TICK=0.05".to_owned(),
            // Five and a half hours ahead, by a name that needs no list of zones.
            "TZ=IST-5:30".to_owned(),
            PROGRAM.to_owned(),
        ];
        let first = asks(&command, &["keep"]).spawn().unwrap();
        let northside = Northside {
            first,
            machine: Machine::new(&command).unwrap(),
            command,
            _folder: folder,
        };
        northside.runs().await;
        northside
    }

    async fn becomes(&self, what: &str, is: impl Fn(&State) -> bool) -> State {
        let until = Instant::now() + PATIENCE;
        loop {
            // Nothing is there yet in its first moment.
            let state = self.machine.state().await;
            match &state {
                Ok(state) if is(state) => return state.clone(),
                _ => assert!(Instant::now() < until, "never {what}: {state:#?}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Everything runs or waits for its time, and nothing is being done.
    async fn runs(&self) -> State {
        let well = |p: &Program| {
            matches!(p.state, Condition::Running | Condition::Waiting) && p.doing.is_none()
        };
        let all = |state: &State| state.programs.iter().all(well);
        self.becomes("well", all).await
    }

    async fn program(&self, what: &str, id: &str, is: impl Fn(&Program) -> bool) -> Program {
        let id = named(id);
        let state = self.becomes(what, |state| state.program(&id).is_some_and(&is));
        state.await.program(&id).unwrap().clone()
    }

    async fn begins(&self, action: Action) {
        let answer = self.machine.act(&action).await.unwrap();
        assert!(matches!(answer, Answer::Began(_)), "{action:?}: {answer:?}");
    }

    /// `break memory` and the like, as somebody at the showcase types it. What it tells them
    /// meanwhile.
    async fn hears(&self, words: &[&str]) -> String {
        let mut command = tokio::process::Command::from(asks(&self.command, words));
        let done = command.stderr(Stdio::piped()).output().await.unwrap();
        let said = String::from_utf8(done.stderr).unwrap();
        assert!(done.status.success(), "{words:?}: {said}");
        said
    }
}

impl Northside {
    /// `STOP` holds the program that does what people ask for, `CONT` lets it go on. Asking
    /// it works meanwhile.
    fn tell(&self, signal: &str) {
        let pid = self.first.id().to_string();
        let told = Command::new("kill")
            .args([&format!("-{signal}"), &pid])
            .status();
        assert!(told.unwrap().success(), "{signal}");
    }
}

impl Drop for Northside {
    fn drop(&mut self) {
        // Asked nicely, it takes its programs with it, unless it's being held.
        let pid = self.first.id().to_string();
        for signal in ["-TERM", "-CONT"] {
            let _ = Command::new("kill").args([signal, &pid]).status();
        }
        let _ = self.first.wait();
    }
}

fn asks(command: &[String], words: &[&str]) -> Command {
    let mut asks = Command::new(&command[0]);
    asks.args(&command[1..]).args(words);
    asks.stdin(Stdio::null()).stdout(Stdio::null());
    asks
}

fn named(id: &str) -> Id {
    id.parse().unwrap()
}

#[tokio::test]
async fn at_first_everything_runs_and_has_a_past() {
    let northside = Northside::new().await;
    let state = northside.machine.state().await.unwrap();
    assert!(state.pretend, "it says so");
    let ids: Vec<_> = state.programs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        ["minecraft", "shop", "database", "letters", "nightly-backup"]
    );

    let game = &state.programs[0];
    assert_eq!((game.kind, game.seats), (Kind::Game, Some(8)));
    assert_eq!(game.memory_most_mb, 4096);
    assert!((1500..4096).contains(&game.memory_mb), "{game:?}");
    assert!(game.backup.unwrap().at < state.at);
    // As if it had been here for a while.
    assert!(!game.players.is_empty());
    let since = game.since.unwrap();
    assert!(since < state.at - Duration::from_secs(10 * 24 * 3600));

    let nightly = state.programs.last().unwrap();
    assert_eq!(nightly.state, Condition::Waiting);
    assert!(nightly.until.unwrap() > state.at);
    assert!(state.memory_mb > 2000 && state.memory_mb < state.memory_most_mb);

    for log in state.programs.iter().flat_map(|program| &program.logs) {
        let lines = northside.machine.log(log, 2).await.unwrap();
        assert!((1..=2).contains(&lines.len()), "{log}: {lines:?}");
        assert!(lines.iter().all(|line| line.at.is_some()));
    }
    // On its own clock, and the game's too.
    let lines = northside.machine.log(&named("minecraft"), 1).await.unwrap();
    let at = lines[0].at.unwrap();
    assert_eq!(at.offset().as_hms(), (5, 30, 0));
    let begins = format!("[{:02}:", at.hour());
    assert!(lines[0].raw.starts_with(&begins), "{lines:?}");
    let nobody = northside.machine.log(&named("nobody"), 5).await;
    assert!(nobody.is_err());
}

#[tokio::test]
async fn its_numbers_fit_a_chart_of_an_hour_an_evening_and_a_day() {
    let northside = Northside::new().await;
    let machine = &northside.machine;
    let game = named("minecraft");
    for (minutes, points, every, count) in [
        (1440, 120, 720, 120),
        (240, 120, 120, 120),
        (60, 120, 30, 120),
        // No shorter steps than there are numbers for.
        (5, 120, 10, 30),
        (100, 7, 858, 7),
    ] {
        let now = machine.state().await.unwrap().at;
        let numbers = machine.numbers(&game, minutes, points).await.unwrap();
        assert!(numbers.pretend);
        assert_eq!(numbers.every_seconds, every);
        assert_eq!(numbers.cpu.len(), count);
        // It ends with the step we're in.
        let until = numbers.from + numbers.every_seconds * count as u32 * time::Duration::SECOND;
        let step = Duration::from_secs(u64::from(every) + 5);
        assert!(until >= now && until <= now + step, "{until} at {now}");
        // The step it's in may have nothing yet.
        let there = |some: usize| some >= count - 1;
        assert!(there(numbers.cpu.iter().flatten().count()), "{numbers:?}");
        assert!(there(numbers.memory_mb.iter().flatten().count()));
        assert!(there(numbers.players.iter().flatten().count()));
        assert!(numbers.disk_mb.is_empty());
    }
    let all = machine.all_numbers(1440, 48).await.unwrap();
    assert_eq!((all.disk_mb.len(), all.players.len()), (48, 0));
    assert!(machine.numbers(&game, 60, 121).await.is_err());

    // Where it didn't run there's nothing, and not a zero.
    let backup = named("nightly-backup");
    let nothing = machine.numbers(&backup, 60, 10).await.unwrap();
    assert!(nothing.cpu.iter().all(Option::is_none), "{nothing:?}");
}

#[tokio::test]
async fn a_second_press_never_begins_a_second_one() {
    let northside = Northside::new().await;
    let shop = named("shop");
    // A press after the first restart is over begins another, and on a busy computer the
    // eighth may come that late.
    northside.tell("STOP");
    let presses: Vec<_> = (0..8)
        .map(|_| {
            let (machine, action) = (northside.machine.clone(), Action::Restart(shop.clone()));
            tokio::spawn(async move { machine.act(&action).await.unwrap() })
        })
        .collect();
    let mut began = 0;
    for press in presses {
        match press.await.unwrap() {
            Answer::Began(doing) => {
                assert_eq!(doing.what, What::Restart);
                began += 1;
            }
            Answer::Busy(doing) => assert_eq!(doing.what, What::Restart),
            Answer::No(why) => panic!("{why}"),
        }
    }
    northside.tell("CONT");
    assert_eq!(began, 1);
    // Another program has nothing to do with it.
    northside.begins(Action::Backup(named("minecraft"))).await;
    let state = northside.runs().await;
    let last = state.program(&shop).unwrap().last.clone().unwrap();
    assert!(last.well && last.what == What::Restart, "{last:?}");
    let game = state.program(&named("minecraft")).unwrap();
    assert_eq!(game.last.as_ref().unwrap().what, What::Backup);
    assert!(game.backup.unwrap().at >= last.at - Duration::from_secs(60));
}

#[tokio::test]
async fn what_is_not_on_its_list_is_refused_in_words() {
    let northside = Northside::new().await;
    let (game, shop) = (named("minecraft"), named("shop"));
    for action in [
        Action::Deploy(game.clone()),
        Action::Memory(shop.clone(), 4),
        Action::Memory(game.clone(), 1),
        Action::Memory(game.clone(), 7),
        // It has that already.
        Action::Memory(game, 4),
        // It has only had one version.
        Action::Back(shop),
    ] {
        let answer = northside.machine.act(&action).await.unwrap();
        assert!(
            matches!(&answer, Answer::No(why) if why.ends_with('.')),
            "{action:?}: {answer:?}"
        );
    }
    assert!(
        northside
            .machine
            .act(&Action::Restart(named("nobody")))
            .await
            .is_err()
    );
    let state = northside.machine.state().await.unwrap();
    assert!(
        state
            .programs
            .iter()
            .all(|p| p.doing.is_none() && p.last.is_none())
    );
}

#[tokio::test]
async fn out_of_memory_a_restart_does_not_help_and_more_memory_does() {
    let northside = Northside::new().await;
    let game = named("minecraft");
    let stopped = |p: &Program| p.state == Condition::Stopped && p.doing.is_none();
    northside.hears(&["break", "memory"]).await;
    let down = northside.program("down", "minecraft", stopped).await;
    assert!(down.why.unwrap().contains("memory") && down.players.is_empty());
    let log = northside.machine.log(&game, 3).await.unwrap();
    assert!(log.last().unwrap().raw.contains("Out of memory"), "{log:?}");

    northside.begins(Action::Restart(game.clone())).await;
    let again = |p: &Program| stopped(p) && p.since > down.since;
    northside.program("down again", "minecraft", again).await;

    let more = Action::Memory(game, 6);
    northside.begins(more.clone()).await;
    // Somebody else pressed it too: it's under way, which isn't the same as done.
    let second = northside.machine.act(&more).await.unwrap();
    assert!(matches!(second, Answer::Busy(_)), "{second:?}");
    // More than it had before, and still up.
    let grown = |p: &Program| p.memory_mb > 4500 && p.state == Condition::Running;
    let up = northside.program("up with more", "minecraft", grown).await;
    assert_eq!(up.memory_most_mb, 6144);
    // There's no more than that, so it isn't offered either.
    assert_eq!(up.can, [What::Restart, What::Backup]);
}

#[tokio::test]
async fn a_game_that_crashed_or_hangs_comes_back_with_a_restart() {
    let northside = Northside::new().await;
    let restart = Action::Restart(named("minecraft"));
    let running = |p: &Program| p.state == Condition::Running && p.doing.is_none();
    for (how, is, why) in [
        ("crash", Condition::Stopped, "by itself"),
        ("hang", Condition::Trouble, "doesn't answer"),
    ] {
        northside.hears(&["break", how]).await;
        let broken = northside.program(how, "minecraft", |p| p.state == is).await;
        assert!(broken.why.unwrap().contains(why));
        northside.begins(restart.clone()).await;
        northside.program("back", "minecraft", running).await;
    }
}

#[tokio::test]
async fn a_bad_version_goes_back_and_is_not_brought_out_again() {
    let northside = Northside::new().await;
    let shop = named("shop");
    // A good one first, line by line.
    let before = northside.machine.state().await.unwrap();
    let logs = &before.program(&shop).unwrap().logs;
    assert_eq!(logs, &[shop.clone(), named("deploy")]);
    let mut log = northside.machine.follow(&logs[1], 0).await.unwrap();
    northside.begins(Action::Deploy(shop.clone())).await;
    let mut lines = Vec::new();
    while !lines
        .last()
        .is_some_and(|line: &String| line.contains("is live"))
    {
        let next = tokio::time::timeout(PATIENCE, log.next()).await.unwrap();
        lines.push(next.unwrap().unwrap().plain());
    }
    assert!(
        lines.len() >= 10 && lines[0] == "1.8.1 -> 1.8.2",
        "{lines:#?}"
    );
    let state = northside.runs().await;
    let now = state.program(&shop).unwrap();
    assert_eq!(
        [&now.version, &now.previous, &now.next].map(|v| v.as_deref().unwrap()),
        ["1.8.2", "1.8.1", "1.8.3"]
    );

    northside.hears(&["break", "deploy"]).await;
    let in_trouble = |p: &Program| p.state == Condition::Trouble;
    let bad = northside.program("in trouble", "shop", in_trouble).await;
    assert_eq!(bad.version.as_deref(), Some("1.8.3"));
    assert!(bad.why.unwrap().contains("1.8.3"));
    assert!(bad.can.contains(&What::Back));

    northside.begins(Action::Back(shop)).await;
    let back = |p: &Program| p.state == Condition::Running && p.doing.is_none();
    let back = northside.program("back", "shop", back).await;
    assert_eq!(back.version.as_deref(), Some("1.8.2"));
    assert_eq!(back.next.as_deref(), Some("1.8.4"), "1.8.3 was the bad one");
    assert!(!back.can.contains(&What::Back));
}

/// Somebody pressed a button in the app just before they typed it.
#[tokio::test]
async fn breaking_and_mending_wait_for_what_is_under_way() {
    let northside = Northside::new().await;
    let (game, shop, letters) = (named("minecraft"), named("shop"), named("letters"));
    northside.begins(Action::Deploy(shop.clone())).await;
    let said = northside.hears(&["break", "deploy"]).await;
    assert_eq!(said, "The shop is putting out 1.8.2. Waiting for that…\n");
    let state = northside.machine.state().await.unwrap();
    let bad = state.program(&shop).unwrap();
    assert_eq!(bad.state, Condition::Trouble);
    assert_eq!(
        bad.version.as_deref(),
        Some("1.8.3"),
        "theirs was a good one"
    );

    northside.begins(Action::Back(shop)).await;
    let said = northside.hears(&["mend"]).await;
    assert_eq!(said, "The shop is going back to 1.8.2. Waiting for that…\n");

    northside.begins(Action::Restart(game.clone())).await;
    let said = northside.hears(&["break", "crash"]).await;
    assert_eq!(said, "Minecraft is starting again. Waiting for that…\n");
    northside.begins(Action::Restart(game)).await;
    let said = northside.hears(&["mend"]).await;
    assert!(said.starts_with("Minecraft is starting"), "{said}");

    northside.begins(Action::Restart(letters)).await;
    let said = northside.hears(&["break", "letters"]).await;
    assert!(said.contains("Waiting for that"), "{said}");
}

#[tokio::test]
async fn a_container_that_keeps_ending_waits_longer_each_time() {
    let northside = Northside::new().await;
    northside.hears(&["break", "letters"]).await;
    let letters = northside
        .program("trying", "letters", |p| p.tries >= 3)
        .await;
    assert_eq!(letters.state, Condition::Restarting);
    assert!(letters.why.unwrap().contains("code 1"));
    northside.hears(&["mend"]).await;
    let state = northside.runs().await;
    assert_eq!(state.program(&letters.id).unwrap().tries, 0);
}

/// Starting to follow takes a while, more so through Docker on a busy computer.
#[tokio::test]
async fn no_line_is_lost_while_following_begins() {
    let northside = Northside::new().await;
    let slow = r#"for word; do [ "$word" != follow ] || sleep 0.5; done; exec "$@""#;
    let slow = ["sh", "-c", slow, "sh"].map(str::to_owned);
    let slow = Machine::new(slow.iter().chain(&northside.command)).unwrap();
    let mut log = slow.follow(&named("deploy"), 0).await.unwrap();
    northside.begins(Action::Deploy(named("shop"))).await;
    let first = tokio::time::timeout(PATIENCE, log.next()).await.unwrap();
    assert_eq!(first.unwrap().unwrap().plain(), "1.8.1 -> 1.8.2");
}

/// What the pretend logs have in them on purpose, for whoever shows a log.
#[tokio::test]
async fn nasty_lines_come_untouched_and_can_be_shown() {
    let northside = Northside::new().await;
    let until = Instant::now() + PATIENCE;
    let mut wanted = vec![
        "MAIL_PASSWORD=made-up",
        "\u{1b}[32m",
        "\u{1b}]0;",
        "\u{1b}[2J",
        "\u{202e}",
        "@everyone",
        "%\rletter",
        r#""mug":"blue""#,
    ];
    let mut longest = 0;
    while !wanted.is_empty() {
        assert!(Instant::now() < until, "never came: {wanted:?}");
        for program in ["shop", "letters"] {
            for line in northside.machine.log(&named(program), 500).await.unwrap() {
                wanted.retain(|nasty| !line.raw.contains(nasty));
                longest = longest.max(line.raw.len());
                let shown = line.shown(200);
                assert!(!shown.contains(char::is_control) && !shown.contains('\u{202e}'));
                assert!(!shown.contains("made-up") && shown.chars().count() <= 200);
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(longest > 4000);
}

#[tokio::test]
async fn a_machine_that_is_gone_or_talks_nonsense_is_an_error() {
    let says = |script: &str| Machine::new(["/bin/sh", "-c", script, "sh"]).unwrap();
    assert!(Machine::new(Vec::<String>::new()).is_err());
    let gone = Machine::new(["/nowhere/machine"]).unwrap();
    assert!(gone.state().await.is_err());
    let why = says("echo no such container >&2; exit 1").state().await;
    assert!(why.unwrap_err().to_string().contains("no such container"));
    assert!(says("echo hello").state().await.is_err());
    // Whether it began isn't known, and that's said.
    let act = says("exit 1").act(&Action::Restart(named("shop"))).await;
    assert!(act.unwrap_err().to_string().contains("isn't known"));
    let shop = named("shop");
    let why = says("echo no log yet >&2; exit 1").follow(&shop, 5).await;
    assert!(format!("{:#}", why.err().unwrap()).contains("no log yet"));
    assert!(says("echo one").follow(&shop, 5).await.is_err());
    let mut log = says("printf '\\none\\ntwo'")
        .follow(&shop, 5)
        .await
        .unwrap();
    let mut lines = Vec::new();
    while let Some(line) = log.next().await.unwrap() {
        lines.push(line.raw);
    }
    assert_eq!(lines, ["one", "two"]);
}
