//! Hearing where games may be played (ADR-0021): whatever isn't a word is no games, and what
//! was heard last counts while the host can't be reached.
#![allow(clippy::unwrap_used)]

#[path = "update_host/mod.rs"]
mod update_host;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use update_host::{Host, Reply, Routes, host};
use yapp_client_core::games_held::{System, WALLS};
use yapp_client_core::updater::UpdateCheckConfig;
use yapp_client_core::{ClientError, GamesWord};
use yapp_updater::{PublicKey, TrustedKeys, UpdateSource};

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
}

fn word(off: &str) -> String {
    let made = now().as_secs();
    format!(r#"{{"v":1,"made":{made},"off":[{off}],"windows":{{"{WALLS}":[159]}}}}"#)
}

fn says(text: &str) -> Host {
    let at = "/desktop/games/word.json".to_owned();
    host(Routes::from([(at, Reply::ok(text.to_owned()))]), false)
}

async fn open(host: &Host, dir: &tempfile::TempDir) -> Result<GamesWord, ClientError> {
    let port = host.addr.port();
    let config = UpdateCheckConfig {
        source: UpdateSource::new(&format!("https://localhost:{port}/desktop/")).unwrap(),
        keys: TrustedKeys::new(
            PublicKey::from_base64("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap(),
            None,
        ),
        app_version: "1.3.0".parse().unwrap(),
        timeout: Duration::from_secs(5),
        extra_root_certs: vec![host.ca.clone()],
    };
    GamesWord::open(config, dir.path().join("games-word.json")).await
}

#[tokio::test]
async fn a_word_is_heard_and_kept_for_when_nobody_answers() {
    let dir = tempfile::tempdir().unwrap();
    let there = says(&word(""));
    let mut heard = open(&there, &dir).await.unwrap();
    assert_eq!(heard.word(), None, "nothing was heard yet");
    assert!(heard.ask().await);
    assert_eq!(heard.word().unwrap().held(now()), [159]);
    let asked = there.requests.lock().unwrap().join("\n");
    assert!(
        asked.starts_with("GET /desktop/games/word.json HTTP/1.1"),
        "{asked}"
    );
    assert!(!asked.to_lowercase().contains("cookie"), "{asked}");
    // The next time the app starts nobody answers.
    let silent = host(Routes::default(), false);
    let mut later = open(&silent, &dir).await.unwrap();
    assert!(!later.ask().await);
    assert_eq!(later.word().unwrap().held(now()), [159]);
}

#[tokio::test]
async fn off_is_heard_over_what_was_kept() {
    let dir = tempfile::tempdir().unwrap();
    let on = says(&word(""));
    assert!(open(&on, &dir).await.unwrap().ask().await);
    let off = says(&word(r#""windows""#));
    let mut heard = open(&off, &dir).await.unwrap();
    assert_eq!(heard.word().unwrap().held(now()), [159], "what was kept");
    assert!(heard.ask().await);
    assert!(heard.word().unwrap().is_off(System::Windows));
    assert!(heard.word().unwrap().held(now()).is_empty());
}

#[tokio::test]
async fn an_answer_that_is_no_word_leaves_only_what_is_off() {
    for odd in [
        "<html>We'll be back soon</html>",
        "",
        r#"{"v":2,"made":1,"off":[],"windows":{}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let first = says(&word(r#""macos""#));
        let mut heard = open(&first, &dir).await.unwrap();
        assert!(heard.ask().await);
        assert_eq!(heard.word().unwrap().held(now()), [159]);
        let odd = says(odd);
        let mut heard = open(&odd, &dir).await.unwrap();
        assert!(heard.ask().await);
        // And the next time the app starts.
        let later = open(&odd, &dir).await.unwrap();
        for word in [heard.word(), later.word()] {
            assert!(word.unwrap().held(now()).is_empty(), "nothing holds");
            assert!(word.unwrap().is_off(System::Macos), "off stays off");
        }
    }
}

#[tokio::test]
async fn off_is_known_before_anything_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("games-word.json");
    assert_eq!(GamesWord::kept(&file), None);
    let off = says(&word(r#""macos""#));
    assert!(open(&off, &dir).await.unwrap().ask().await);
    assert!(GamesWord::kept(&file).unwrap().is_off(System::Macos));
}

#[tokio::test]
async fn a_word_is_kept_whole_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let on = says(&word(""));
    assert!(open(&on, &dir).await.unwrap().ask().await);
    let kept = std::fs::read(dir.path().join("games-word.json")).unwrap();
    // A folder in the way of the new file: it can't be written, and the last one stays.
    std::fs::create_dir(dir.path().join("games-word.json.tmp")).unwrap();
    let off = says(&word(r#""windows""#));
    let mut heard = open(&off, &dir).await.unwrap();
    assert!(heard.ask().await);
    assert!(heard.word().unwrap().is_off(System::Windows));
    let still = std::fs::read(dir.path().join("games-word.json")).unwrap();
    assert_eq!(still, kept);
}
