//! A shell script stands in for the helper.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use super::*;

const HASTY: Patience = Patience {
    pauses: &[Duration::from_millis(10), Duration::from_millis(20)],
    good: Duration::from_secs(60),
    to_leave: Duration::from_millis(500),
};

struct Env {
    at: tempfile::TempDir,
    news: Arc<Mutex<Vec<News>>>,
}

impl Env {
    /// A helper that does `script`, beside which it can leave files.
    fn new(script: &str) -> Env {
        let at = tempfile::tempdir().unwrap();
        let helper = at.path().join("helper");
        let draft = at.path().join("draft");
        fs::write(&draft, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&draft, fs::Permissions::from_mode(0o700)).unwrap();
        // Written by a program of its own. Were it open for writing in here, a program that
        // another test starts just then would have it open too, and Linux wouldn't run it.
        let copied = std::process::Command::new("cp")
            .args([&draft, &helper])
            .status();
        assert!(copied.unwrap().success());
        let news = Arc::default();
        Env { at, news }
    }

    fn start(&self) -> Start {
        Start {
            helper: self.at.path().join("helper"),
            folder: self.at.path().join("--a folder"),
            go: Go {
                is_bot: true,
                run: vec!["python3".into(), "bot.py".into()],
                game: None,
                server: "https://yapp.example".into(),
                installation: "one".into(),
                code: Some("K7QM-4M2B".into()),
            },
        }
    }

    fn hears(&self) -> impl Fn(News) + Send + Sync + 'static {
        let news = Arc::clone(&self.news);
        move |said| news.lock().unwrap().push(said)
    }

    /// Until it ends by itself.
    async fn ends(&self) -> End {
        let (_stops, stop) = oneshot::channel();
        keep(self.start(), stop, &self.hears(), &HASTY).await
    }

    fn wrote(&self, file: &str) -> String {
        fs::read_to_string(self.at.path().join(file)).unwrap_or_default()
    }

    async fn heard(&self, what: News) {
        for _ in 0..500 {
            if self.news.lock().unwrap().contains(&what) {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("{what:?} isn't in {:?}", self.news.lock().unwrap());
    }
}

const RUNS: &str = "echo '\"running\"'";
/// Until its input closes.
const WAITS: &str = "cat > rest; echo ended > ended";

#[tokio::test]
async fn it_runs_until_its_dropped_and_ends_what_its_at() {
    let env = Env::new(&format!("read go; {RUNS}; {WAITS}"));
    let going = Going::start(&Handle::current(), env.start(), env.hears());
    env.heard(News::Running).await;
    drop(going);
    env.heard(News::Over(End::Stopped)).await;
    assert_eq!(env.wrote("ended"), "ended\n");
}

/// As when YAPP breaks: nobody is there to say stop.
#[test]
fn it_ends_when_the_app_is_gone() {
    let env = Env::new(&format!("read go; {RUNS}; {WAITS}"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _going = Going::start(rt.handle(), env.start(), env.hears());
    rt.block_on(env.heard(News::Running));
    rt.shutdown_background();
    let gone = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        env.wrote("ended") == "ended\n"
    });
    assert!(gone);
}

#[tokio::test]
async fn one_that_doesnt_listen_is_ended() {
    let env = Env::new(&format!(
        "trap '' TERM; echo $$ > pid; {RUNS}; exec sleep 60"
    ));
    let (stops, stop) = oneshot::channel();
    let hears = env.hears();
    let kept = keep(env.start(), stop, &hears, &HASTY);
    let stopping = async {
        env.heard(News::Running).await;
        drop(stops);
    };
    let began = Instant::now();
    let (end, ()) = tokio::join!(kept, stopping);
    assert_eq!(end, End::Stopped);
    assert!(began.elapsed() < Duration::from_secs(30));
    let asks = std::process::Command::new("kill")
        .args(["-0", env.wrote("pid").trim()])
        .output();
    assert!(!asks.unwrap().status.success(), "it still runs");
}

/// The list of processes is for everyone on this computer.
#[tokio::test]
async fn the_code_goes_on_the_input_once_and_never_in_the_arguments() {
    let env = Env::new(
        "echo \"$*\" >> arguments; read go; echo \"$go\" >> told; echo '\"linked\"'; exit 1",
    );
    assert_eq!(env.ends().await, End::Broke);
    let folder = env.start().folder;
    let line = format!("app-run -- {}\n", folder.display());
    assert_eq!(env.wrote("arguments"), line.repeat(3));
    let told: Vec<Go> = (env.wrote("told").lines())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let codes: Vec<_> = told.iter().map(|go| go.code.as_deref()).collect();
    assert_eq!(codes, [Some("K7QM-4M2B"), None, None]);
}

#[tokio::test]
async fn one_that_breaks_is_started_again_a_few_times_after_longer_and_longer() {
    let env = Env::new("read go; echo '{\"says\":\"Oh no\"}'; exit 1");
    assert_eq!(env.ends().await, End::Broke);
    let once = [News::Starting, News::Says("Oh no".into())];
    let again = |n: usize| [News::Again(HASTY.pauses[n])];
    let all = [&once[..], &again(0), &once, &again(1), &once].concat();
    assert_eq!(*env.news.lock().unwrap(), all);
}

#[tokio::test]
async fn what_the_helper_says_is_over_isnt_tried_again() {
    for (said, over) in [
        ("changed", Over::Changed),
        ("busy", Over::Busy),
        ("said", Over::Said),
    ] {
        let env = Env::new(&format!("read go; echo '{{\"over\":\"{said}\"}}'; exit 1"));
        assert_eq!(env.ends().await, End::Over(over));
        assert_eq!(*env.news.lock().unwrap(), [News::Starting]);
    }
}

#[tokio::test]
async fn one_that_says_too_much_or_nonsense_is_broken() {
    for script in ["yes | tr -d '\\n'", "echo hello; exec sleep 60"] {
        assert_eq!(Env::new(script).ends().await, End::Broke, "{script}");
    }
}

#[tokio::test]
async fn one_the_system_doesnt_start_isnt_tried_again() {
    let env = Env::new("");
    fs::remove_file(env.at.path().join("helper")).unwrap();
    assert!(matches!(env.ends().await, End::DidntStart(_)));
}

#[tokio::test]
async fn a_folder_is_looked_into() {
    let look = async |script: &str| {
        let env = Env::new(script);
        look(&env.start().helper, &env.start().folder).await
    };
    let found =
        r#"{"Ok":{"is_bot":true,"run":["python3","bot.py"],"link":null,"computer":"BOB-PC"}}"#;
    let found = look(&format!("[ $1 = app-look ] && echo '{found}'")).await;
    assert_eq!(found.unwrap().run, ["python3", "bot.py"]);
    let gone = look(r#"echo '{"Err":"It is gone."}'"#).await;
    assert_eq!(gone, Err("It is gone.".to_owned()));
    let broke = look("exit 3").await.unwrap_err();
    assert!(broke.contains("broke"), "{broke}");
}
