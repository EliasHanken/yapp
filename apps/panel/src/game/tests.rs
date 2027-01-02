//! The helper and a shell script as a game's program, against a scripted server.

use std::path::Path;
use std::sync::Mutex;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use yapp_bot::BotToken;
use yapp_domain::ProgramTableId;

use super::*;
use crate::program::Stop;

const SOON: Duration = Duration::from_secs(10);

type Ws = WebSocketStream<TcpStream>;

struct Env {
    listener: TcpListener,
    folder: tempfile::TempDir,
    said: Arc<Mutex<Vec<String>>>,
    over: Arc<watch::Sender<bool>>,
    stop: Stop,
    runs: JoinHandle<Error>,
}

impl Env {
    async fn new(script: &str) -> Env {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let client = Client::new(&server, BotToken::new("yapp_b_game").unwrap()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let line = ["sh", "-c", script].map(str::to_owned).to_vec();
        let stop = Stop::default();
        let program = Program::find(line, folder.path()).await.unwrap();
        let program = program.stopped_by(&stop);
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let hears = Arc::clone(&said);
        let out: Output = Arc::new(move |text| hears.lock().unwrap().push(text));
        let over = Arc::new(watch::Sender::new(false));
        let times = Times {
            again: (Duration::from_millis(50), Duration::from_millis(100)),
            ..Times::default()
        };
        let runs = tokio::spawn(keep_going(client, program, out, times, Arc::clone(&over)));
        Env {
            listener,
            folder,
            said,
            over,
            stop,
            runs,
        }
    }

    async fn connects(&self) -> Ws {
        let (tcp, _) = timeout(SOON, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        tokio_tungstenite::accept_async(tcp).await.unwrap()
    }

    fn said(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    async fn wrote(&self, file: &str, words: &str) {
        let file = self.folder.path().join(file);
        eventually(words, || read(&file) == words).await;
    }
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

async fn eventually(what: &str, is: impl Fn() -> bool) {
    let looks = async {
        while !is() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    let came = timeout(SOON, looks).await;
    assert!(came.is_ok(), "never: {what}");
}

async fn tells(ws: &mut Ws, word: Value) {
    ws.send(Message::text(word.to_string())).await.unwrap();
}

async fn hears(ws: &mut Ws) -> Value {
    loop {
        if let Message::Text(text) = timeout(SOON, ws.next()).await.unwrap().unwrap().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// One table with somebody at it.
async fn sits(ws: &mut Ws, table: ProgramTableId) {
    let people = json!([{"seat": 3, "player": null}]);
    tells(
        ws,
        json!({"here": {"table": table, "game": "Blocks", "people": people}}),
    )
    .await;
    tells(ws, json!({"tables": [table]})).await;
}

/// It hears each word as the server says it, and what it writes is said there.
#[tokio::test]
async fn it_stays_and_talks_with_its_tables() {
    let table = ProgramTableId::random();
    let script = format!(
        "while read -r word; do
            printf '%s\\n' \"$word\" >> heard
            case $word in *'\"say\"'*)
                n=$((n + 1))
                echo '{{\"say\":{{\"table\":\"{table}\",\"to\":{{\"seat\":3}},\"m\":'$n'}}}}' ;;
            esac
        done"
    );
    let env = Env::new(&script).await;
    let mut ws = env.connects().await;
    sits(&mut ws, table).await;
    for n in 1..=2 {
        tells(
            &mut ws,
            json!({"say": {"table": table, "from": 3, "m": {"card": n}}}),
        )
        .await;
        let answer = json!({"say": {"table": table, "to": {"seat": 3}, "m": n}});
        assert_eq!(
            hears(&mut ws).await,
            answer,
            "the same program, that counts"
        );
    }
    tells(&mut ws, json!({"gone": {"table": table}})).await;
    drop(ws);
    let heard = [
        json!({"here": {"table": table, "game": "Blocks",
            "people": [{"seat": 3, "player": null}]}}),
        json!({"tables": [table]}),
        json!({"say": {"table": table, "from": 3, "m": {"card": 1}}}),
        json!({"say": {"table": table, "from": 3, "m": {"card": 2}}}),
        json!({"gone": {"table": table}}),
        json!({"away": true}),
    ];
    let file = env.folder.path().join("heard");
    eventually("all of it, and that the line is gone", || {
        let lines = read(&file);
        let lines = lines.lines().map(|line| serde_json::from_str(line).ok());
        lines.eq(heard.iter().cloned().map(Some))
    })
    .await;
    assert_eq!(env.said(), "", "nothing of it is shown");
}

/// The players are told at once, as its line goes with it, and it hears all its tables anew.
#[tokio::test]
async fn one_that_stops_is_started_again_with_a_new_line() {
    let env = Env::new("read -r first; echo once >> lives; echo 'line 3: oh' >&2; exit 3").await;
    let table = ProgramTableId::random();
    for lives in ["once\n", "once\nonce\n"] {
        let mut ws = env.connects().await;
        sits(&mut ws, table).await;
        env.wrote("lives", lives).await;
        let end = async { while let Some(Ok(_)) = ws.next().await {} };
        timeout(SOON, end).await.expect("its line goes with it");
    }
    eventually("why", || env.said().contains("line 3: oh")).await;
    assert!(
        env.said()
            .contains("ended (exit status: 3). It's started again in 1 s")
    );
}

#[tokio::test]
async fn a_line_that_is_no_word_is_left_out_and_told_once_without_what_it_says() {
    let table = ProgramTableId::random();
    let word = format!("echo '{{\"now\":{{\"table\":\"{table}\",\"m\":7}}}}'");
    let script = format!(
        "read -r here; echo; echo secret plan; echo '{{\"say\":1}}'
        head -c 200000 /dev/zero | tr '\\0' x; echo; {word}; sleep 60"
    );
    let env = Env::new(&script).await;
    let mut ws = env.connects().await;
    sits(&mut ws, table).await;
    assert_eq!(
        hears(&mut ws).await,
        json!({"now": {"table": table, "m": 7}})
    );
    let said = env.said();
    assert_eq!(said.matches("says nothing to a table").count(), 1, "{said}");
    assert!(!said.contains("secret"), "{said}");
}

/// What it still says before it ends arrives too.
const WITH_NOTES: &str = "trap 'sleep 0.2; echo saved > notes; exit' TERM
    echo > at-it; while :; do sleep 0.05; done";

#[tokio::test]
async fn it_may_finish_its_notes_when_all_ends() {
    let env = Env::new(WITH_NOTES).await;
    let _ws = env.connects().await;
    env.wrote("at-it", "\n").await;
    env.over.send_replace(true);
    timeout(SOON, env.runs).await.unwrap().unwrap();
    assert_eq!(read(&env.folder.path().join("notes")), "saved\n");
}

#[tokio::test]
async fn it_may_finish_its_notes_on_ctrl_c_and_isnt_started_again() {
    let env = Env::new(WITH_NOTES).await;
    let _ws = env.connects().await;
    env.wrote("at-it", "\n").await;
    let mut pressed = 0;
    let once = async || {
        pressed += 1;
        if pressed > 1 {
            std::future::pending::<()>().await;
        }
    };
    let ended = env.stop.or(env.runs, once);
    assert!(timeout(SOON, ended).await.unwrap().is_none());
    assert_eq!(read(&env.folder.path().join("notes")), "saved\n");
    assert_eq!(env.said.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn a_program_that_isnt_there_is_said() {
    let nobody = vec!["yapp-no-such-program".to_owned()];
    let program = Program::find(nobody, Path::new(".")).await.unwrap();
    let (_to, happens) = mpsc::channel(1);
    let (says, _from) = mpsc::channel(1);
    let (out, there): (Output, _) = (Arc::new(|_| {}), watch::Sender::new(false));
    let never = std::future::pending();
    let why = live(&program, happens, says, &out, &there, never).await;
    assert!(
        why.unwrap_err()
            .to_string()
            .contains("yapp-no-such-program")
    );
}
