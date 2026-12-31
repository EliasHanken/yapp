//! All of it against a real server; what needs none is in `tests/for_app.rs`.

use std::sync::Mutex;

use serde_json::json;
use sqlx::PgPool;
use yapp_protocol::making::MadeBotResponse;

use super::*;
use crate::e2e::{Env, ask, eventually, origin};

/// The helper as YAPP started it, until `closes` is dropped.
struct Started {
    closes: Option<oneshot::Sender<()>>,
    told: Arc<Mutex<Vec<Tell>>>,
    end: oneshot::Receiver<Result<End>>,
}

impl Started {
    fn with(env: &Env, own: &Path, id: uuid::Uuid, go: Go) -> Started {
        let told: Arc<Mutex<Vec<Tell>>> = Arc::default();
        let (says, tells) = (Arc::clone(&told), Arc::clone(&told));
        let window = Window {
            out: Arc::new(move |line| says.lock().unwrap().push(Tell::Says(line))),
            app: Some(Arc::new(move |tell| tells.lock().unwrap().push(tell))),
        };
        let here = Here {
            computer: Computer {
                name: "ADA-LAPTOP".into(),
                id: Some(id),
            },
            own: Some(own.to_owned()),
        };
        let folder = env.folder.path().to_owned();
        let (closes, closed) = oneshot::channel();
        // On a thread of its own, as the program has it.
        let (ends, end) = oneshot::channel();
        std::thread::spawn(move || {
            let mut rt = tokio::runtime::Builder::new_current_thread();
            let rt = rt.enable_all().build().unwrap();
            let _ = ends.send(rt.block_on(keep(&folder, go, closed, here, window)));
        });
        Started {
            closes: Some(closes),
            told,
            end,
        }
    }

    async fn runs(&self) {
        let runs = async || self.told.lock().unwrap().contains(&Tell::Running);
        eventually("it runs", runs).await;
    }

    async fn stops(mut self) -> (End, Vec<Tell>) {
        self.closes.take();
        let end = tokio::time::timeout(Duration::from_secs(10), self.end).await;
        let told = self.told.lock().unwrap().clone();
        (end.expect("it stops").unwrap().unwrap(), told)
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn started_from_the_app_it_links_runs_stops_and_goes_on_without_a_code(pool: PgPool) {
    let run = ["sh", "bot.sh"];
    let toml = format!("run = {run:?}\n");
    let files = [
        ("bot.toml", toml.as_str()),
        ("bot.sh", "read asked; echo '{\"say\": \"Mia\"}'"),
    ];
    let env = Env::with(pool, &["commands"], "", &files).await;
    let at = origin(&env.srv);
    let make = async |name: &str| {
        let path = format!("/v1/channels/{}/bots/make", env.s.a_general);
        let made = ask(
            &env.http,
            &at,
            "POST",
            &env.alice,
            &path,
            json!({ "name": name }),
        );
        serde_json::from_value::<MadeBotResponse>(made.await).unwrap()
    };
    let go = |made: &MadeBotResponse, code: Option<&str>| Go {
        is_bot: true,
        run: run.map(str::to_owned).to_vec(),
        server: at.to_string(),
        installation: made.installation_id.to_string(),
        code: code.map(str::to_owned),
    };
    let own = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4();
    let start = |go| Started::with(&env, own.path(), id, go);

    let plants = make("Plants").await;
    let first = start(go(&plants, Some(&plants.link.code)));
    first.runs().await;
    let (end, told) = first.stops().await;
    assert_eq!(end, End::Stopped);
    assert!(told.contains(&Tell::Linked), "{told:?}");
    let words = format!("{told:?}");
    assert!(!words.contains("Ctrl-C") && !words.contains(&plants.link.code));

    let again = start(go(&plants, None));
    again.runs().await;
    let (end, told) = again.stops().await;
    assert_eq!(end, End::Stopped);
    assert!(!told.contains(&Tell::Linked), "{told:?}");

    // The folder of one isn't taken for another, and the other's code isn't spent on it.
    let chess = make("Chess").await;
    let taken = start(go(&chess, Some(&chess.link.code)));
    let why = taken.end.await.unwrap().unwrap_err().to_string();
    assert!(why.contains("\"Plants\" going already"), "{why}");
}
