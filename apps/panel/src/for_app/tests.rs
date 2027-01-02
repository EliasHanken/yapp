//! All of it against a real server; what needs none is in `tests/for_app.rs`.

use std::sync::Mutex;

use serde_json::json;
use sqlx::PgPool;
use yapp_protocol::making::MadeBotResponse;

use super::*;
use crate::e2e::{Env, PW, ask, eventually, origin};

/// The helper as YAPP started it, until `closes` is dropped.
struct Started {
    closes: Option<oneshot::Sender<()>>,
    told: Arc<Mutex<Vec<Tell>>>,
    end: oneshot::Receiver<Result<End>>,
}

impl Started {
    fn with(folder: &Path, own: &Path, id: uuid::Uuid, go: Go) -> Started {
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
        let folder = folder.to_owned();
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
        let (end, told) = self.ends().await;
        (end.unwrap(), told)
    }

    /// By itself, unless it was closed.
    async fn ends(self) -> (Result<End>, Vec<Tell>) {
        let end = tokio::time::timeout(Duration::from_secs(10), self.end).await;
        let told = self.told.lock().unwrap().clone();
        (end.expect("it ends").unwrap(), told)
    }
}

/// A bot that starts something and ends before that does.
const LEAVES_ONE: &str = "read asked
    sleep 60 >/dev/null 2>&1 &
    echo $! >left
    echo '{\"say\": \"Mia\"}'";

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn started_from_the_app_it_links_runs_stops_and_goes_on_without_a_code(pool: PgPool) {
    let run = ["sh", "bot.sh"];
    let toml = format!("run = {run:?}\n");
    let files = [("bot.toml", toml.as_str()), ("bot.sh", LEAVES_ONE)];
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
            json!({ "name": name, "proof": { "password": PW } }),
        );
        serde_json::from_value::<MadeBotResponse>(made.await).unwrap()
    };
    let go = |made: &MadeBotResponse, code: Option<&str>| Go {
        is_bot: true,
        run: run.map(str::to_owned).to_vec(),
        game: None,
        server: at.to_string(),
        installation: made.installation_id.to_string(),
        code: code.map(str::to_owned),
    };
    let own = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4();
    let start = |go| Started::with(env.folder.path(), own.path(), id, go);

    let plants = make("Plants").await;
    let first = start(go(&plants, Some(&plants.link.code)));
    first.runs().await;
    let left = std::fs::read_to_string(env.folder.path().join("left")).unwrap();
    let left = nix::unistd::Pid::from_raw(left.trim().parse().unwrap());
    let is_gone = async || nix::sys::signal::kill(left, None).is_err();
    eventually("what it left behind ends", is_gone).await;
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

    // Started on another computer, and later here again.
    let (other, others) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for (name, text) in files {
        std::fs::write(other.path().join(name), text).unwrap();
    }
    let new_code = async || {
        let path = format!("/v1/installations/{}/link", plants.installation_id);
        let proof = json!({ "proof": { "password": PW } });
        let code = ask(&env.http, &at, "POST", &env.alice, &path, proof).await;
        code["code"].as_str().unwrap().to_owned()
    };
    let there = go(&plants, Some(&new_code().await));
    let there = Started::with(other.path(), others.path(), uuid::Uuid::new_v4(), there);
    there.runs().await;
    let here = Here {
        computer: Computer {
            name: "ADA-LAPTOP".into(),
            id: Some(id),
        },
        own: Some(own.path().to_owned()),
    };
    let linked_here = || found(env.folder.path(), &here).unwrap().link.unwrap().here;
    assert!(linked_here(), "nothing here knows yet");
    let refused = start(go(&plants, None));
    assert_eq!(refused.ends().await.0.unwrap(), End::Over(Over::Said));
    assert!(!linked_here(), "so the next start takes a code");
    let back = start(go(&plants, Some(&new_code().await)));
    back.runs().await;
    assert_eq!(back.stops().await.0, End::Stopped);
    there.stops().await;

    // The folder of one isn't taken for another, and the other's code isn't spent on it.
    let chess = make("Chess").await;
    let taken = start(go(&chess, Some(&chess.link.code)));
    let why = taken.ends().await.0.unwrap_err().to_string();
    assert!(why.contains("\"Plants\" going already"), "{why}");

    // Its maker ended the link: it stops while it runs, says why, and takes a code to start.
    let ended = start(go(&plants, None));
    ended.runs().await;
    let bot = format!("/v1/account/keys/bots/{}", plants.installation_id);
    ask(&env.http, &at, "DELETE", &env.alice, &bot, json!({})).await;
    let (end, told) = ended.ends().await;
    assert_eq!(end.unwrap(), End::Over(Over::Said));
    let said = format!("{told:?}");
    assert!(said.contains("its link was ended"), "{said}");
    assert!(!linked_here());
}

/// A proxy in between wants a password: what opens the bot stays, and it's tried again. The same
/// number from the server itself, in its own words, ends the link.
#[tokio::test]
async fn only_the_servers_own_word_ends_a_link() {
    const OURS: &str = r#"{"error": {"code": "unauthorized", "message": "no"}}"#;
    const ID: &str = "0193f7a0-0000-7000-8000-000000000001";
    let linked = json!({ "token": "yapp_b_fine", "installation_id": ID, "name": "Plants",
        "maker": "0193f7a0-0000-7000-8000-000000000002" });
    let says = Arc::new(Mutex::new("<html>Sign in to the Wi-Fi</html>"));
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let (word, paths) = (Arc::clone(&says), Arc::clone(&asked));
    let refuses = move |uri: axum::http::Uri| {
        paths.lock().unwrap().push(uri.path().to_owned());
        let said = *word.lock().unwrap();
        async move { (axum::http::StatusCode::UNAUTHORIZED, said) }
    };
    let trades = axum::routing::post(move || async move { axum::Json(linked) });
    let app = axum::Router::new()
        .route("/v1/app-links", trades)
        .fallback(refuses);
    let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}/", at.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(at, app).await });

    let (folder, own) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let run = ["sh", "bot.sh"];
    std::fs::write(folder.path().join("bot.toml"), format!("run = {run:?}")).unwrap();
    std::fs::write(folder.path().join("bot.sh"), LEAVES_ONE).unwrap();
    let id = uuid::Uuid::new_v4();
    let start = |code: Option<&str>| {
        let go = Go {
            is_bot: true,
            run: run.map(str::to_owned).to_vec(),
            game: None,
            server: server.clone(),
            installation: ID.to_owned(),
            code: code.map(str::to_owned),
        };
        Started::with(folder.path(), own.path(), id, go)
    };
    let here = Here {
        computer: Computer {
            name: "ADA-LAPTOP".into(),
            id: Some(id),
        },
        own: Some(own.path().to_owned()),
    };
    let linked_here = || found(folder.path(), &here).unwrap().link.unwrap().here;

    let waits = start(Some("K7QM-4M2B"));
    let tries_again = async || {
        let told = waits.told.lock().unwrap();
        let mut says = told.iter().map(|tell| format!("{tell:?}"));
        says.any(|said| said.contains("doesn't answer, trying again"))
    };
    eventually("it tries again", tries_again).await;
    let paths = asked.lock().unwrap().clone();
    assert!(paths.len() > 1, "at the gateway, then who it is: {paths:?}");
    assert_eq!(waits.stops().await.0, End::Stopped);
    assert!(linked_here());

    *says.lock().unwrap() = OURS;
    let ended = start(None).ends().await.0.unwrap();
    assert_eq!(ended, End::Over(Over::Said));
    assert!(!linked_here());
}
