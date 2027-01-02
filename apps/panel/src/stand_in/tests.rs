//! Two tabs and a program at the stand-in table, over real connections.

use futures_util::stream::FusedStream as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::time::timeout;
use tokio_tungstenite::client_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use super::*;

const SOON: Duration = Duration::from_secs(10);

struct Env {
    stand: Arc<Stand>,
    folder: tempfile::TempDir,
}

struct Player(WebSocketStream<TcpStream>);

impl Env {
    async fn new(files: &[(&str, &str)]) -> Env {
        let folder = tempfile::tempdir().unwrap();
        for (name, words) in files {
            std::fs::write(folder.path().join(name), words).unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stand = Stand::new(folder.path().to_owned(), port, Arc::new(|_| {}));
        let serves = Arc::clone(&stand);
        tokio::spawn(async move {
            serve(serves, listener, &Stop::default(), game::Times::default()).await;
        });
        Env { stand, folder }
    }

    async fn stream(&self) -> TcpStream {
        let to = ("127.0.0.1", self.stand.port);
        TcpStream::connect(to).await.unwrap()
    }

    /// The whole answer to a request with these headers.
    async fn asks(&self, first: &str, headers: &str, body: &str) -> String {
        let mut stream = self.stream().await;
        let length = body.len();
        let asks = format!("{first} HTTP/1.1\r\n{headers}Content-Length: {length}\r\n\r\n{body}");
        stream.write_all(asks.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        let read = stream.read_to_end(&mut answer);
        timeout(SOON, read).await.unwrap().unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    async fn gets(&self, path: &str) -> String {
        let host = format!("Host: 127.0.0.1:{}\r\n", self.stand.port);
        self.asks(&format!("GET {path}"), &host, "").await
    }

    async fn does(&self, what: Value) {
        let port = self.stand.port;
        let headers = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n");
        let body = what.to_string();
        let answer = self.asks("POST /.yapp/do", &headers, &body).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    async fn line(&self, origin: &str) -> Option<Player> {
        let port = self.stand.port;
        let url = format!("ws://127.0.0.1:{port}/.yapp/line");
        let mut asks = url.into_client_request().unwrap();
        let headers = asks.headers_mut();
        headers.insert("origin", origin.parse().unwrap());
        let opened = client_async(asks, self.stream().await).await;
        opened.ok().map(|(line, _)| Player(line))
    }

    /// A tab whose game listens.
    async fn player(&self) -> Player {
        let origin = format!("http://127.0.0.1:{}", self.stand.port);
        let mut player = self.line(&origin).await.unwrap();
        player.posts("\"listens\"".to_owned()).await;
        player
    }

    fn wrong(&self) -> String {
        self.stand.held().wrong.join("\n")
    }

    async fn is_wrong(&self, words: &str) {
        let told = async {
            while !self.wrong().contains(words) {
                sleep(Duration::from_millis(5)).await;
            }
        };
        let in_time = timeout(SOON, told).await;
        assert!(in_time.is_ok(), "{words:?} isn't in: {}", self.wrong());
    }
}

impl Player {
    /// Word for word as `yapp` writes it.
    async fn posts(&mut self, line: String) {
        self.0.send(Frame::text(line)).await.unwrap();
    }

    async fn says(&mut self, to: &str, m: Value) {
        self.posts(format!(r#"{{"say":{{"to":"{to}","m":{m}}}}}"#))
            .await;
    }

    /// The next thing it hears that `is` so.
    async fn hears(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        let heard = async {
            loop {
                let frame = self.0.next().await.unwrap().unwrap();
                let heard = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                if is(&heard) {
                    return heard;
                }
            }
        };
        timeout(SOON, heard).await.unwrap()
    }
}

/// How many the page is told are there.
fn people(heard: &Value) -> usize {
    let people = heard["here"]["people"].as_array();
    people.map_or(0, Vec::len)
}

const GAME: (&str, &str) = (
    "index.html",
    "<!DOCTYPE html><title>It</title><script>1</script>",
);

#[tokio::test]
async fn the_page_gets_yapp_before_its_own_scripts_and_the_same_rules() {
    let env = Env::new(&[GAME]).await;
    let page = env.gets("/index.html").await;
    assert!(page.contains("<!DOCTYPE html><script src=\"/.yapp/page.js\"></script><title>"));
    assert!(page.contains("default-src 'none'; script-src 'self'"));
    assert!(env.gets("/.yapp/page.js").await.contains("\"yapp\""));
    assert!(env.gets("/").await.contains("Open a player"));
}

#[test]
fn a_page_may_load_just_what_it_may_in_yapp() {
    let window = include_str!("../../../game-window/src/page.rs");
    let theirs = window.split("const POLICY: &str = \"").nth(1).unwrap();
    let theirs = theirs.split("\";").next().unwrap();
    let plain = |policy: &str| {
        let words = policy.replace("\\\n", " ").replace(" game:", "");
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(plain(POLICY), plain(theirs));
    assert!(POLICY.contains("connect-src 'self'"));
}

#[tokio::test]
async fn a_change_to_the_folder_is_there_on_the_next_load() {
    let env = Env::new(&[GAME]).await;
    env.gets("/index.html").await;
    std::fs::write(env.folder.path().join("index.html"), "another").unwrap();
    std::fs::write(env.folder.path().join("new.js"), "let a;").unwrap();
    assert!(env.gets("/index.html").await.ends_with("another"));
    assert!(env.gets("/new.js").await.ends_with("let a;"));
}

#[tokio::test]
async fn two_tabs_are_two_players_who_hear_each_other() {
    let env = Env::new(&[GAME]).await;
    let mut first = env.player().await;
    let here = first.hears(|h| h.get("here").is_some()).await;
    let mut second = env.player().await;
    second.hears(|h| h.get("here").is_some()).await;
    first.hears(|h| people(h) == 2).await;
    second.says("all", json!({"x": 1})).await;
    let heard = first.hears(|h| h.get("say").is_some()).await;
    assert!(heard.to_string().contains(r#"{"x":1}"#), "{heard}");
    assert!(here.to_string().contains("\"lead\""), "{here}");
    drop(second);
    first.hears(|h| people(h) == 1).await;
}

#[tokio::test]
async fn a_dropped_line_comes_back_and_a_slow_one_takes_its_time() {
    let env = Env::new(&[GAME]).await;
    let mut player = env.player().await;
    player.hears(|h| h.get("here").is_some()).await;
    env.does(json!({"drop": 1})).await;
    player.hears(|h| h.get("here").is_some()).await;
    env.does(json!({"slow": 150})).await;
    let mut other = env.player().await;
    let asked = Instant::now();
    other.hears(|h| h.get("here").is_some()).await;
    // Half of it each way. Some of that may have gone before the clock started.
    assert!(asked.elapsed() > Duration::from_millis(75));
}

#[tokio::test]
async fn another_page_in_the_browser_gets_nothing() {
    let env = Env::new(&[GAME]).await;
    assert!(env.line("http://evil.example").await.is_none());
    let port = env.stand.port;
    let named = env
        .asks("GET /index.html", "Host: evil.example\r\n", "")
        .await;
    assert!(named.starts_with("HTTP/1.1 403"), "{named}");
    let from = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\n");
    let posts = env.asks("POST /.yapp/do", &from, r#"{"slow":150}"#).await;
    assert!(posts.starts_with("HTTP/1.1 403"), "{posts}");
    assert_eq!(env.stand.held().slow, 0);
}

#[tokio::test]
async fn nothing_outside_the_game_is_served() {
    let env = Env::new(&[GAME, (".env", "SECRET=1"), ("panel.toml", "[panel]")]).await;
    env.gets("/index.html").await;
    for path in [
        "/.env",
        "/../.env",
        "/panel.toml",
        "//etc/passwd",
        "/%2e%2e/.env",
    ] {
        let answer = env.gets(path).await;
        assert!(answer.starts_with("HTTP/1.1 404"), "{path}: {answer}");
        assert!(!answer.contains("SECRET"), "{path}: {answer}");
    }
}

#[tokio::test]
async fn what_the_game_does_wrong_is_told_with_what_to_change() {
    let env = Env::new(&[GAME, ("Cat.png", "")]).await;
    env.gets("/index.html").await;
    env.gets("/cat.png").await;
    env.is_wrong("the file is called \"Cat.png\"").await;
    let mut player = env.player().await;
    let long = "x".repeat(20 * 1024);
    player.says("all", json!(long)).await;
    env.is_wrong("`yapp.say` takes 16 KB at most").await;
    for _ in 0..40 {
        player.says("all", json!(1)).await;
    }
    env.is_wrong("30 messages").await;
    let font = json!({"what": "font-src", "from": "https://fonts.example/a"});
    player
        .posts(json!({"wrong": {"blocked": font}}).to_string())
        .await;
    env.is_wrong("It loads a font from https://fonts.example/a")
        .await;
    // All of that is over when the page is opened anew.
    env.gets("/index.html").await;
    assert_eq!(env.wrong(), "");
    assert!(!player.0.is_terminated());
}

#[tokio::test]
async fn a_folder_without_a_page_says_what_is_missing() {
    let env = Env::new(&[("play.js", "1")]).await;
    let answer = env.gets("/index.html").await;
    assert!(answer.contains("There's no index.html in"), "{answer}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_folders_program_is_at_the_table_too() {
    let script = r#"while read -r line; do
case "$line" in '{"say"'*)
    table=${line#*'"table":"'}
    echo '{"say":{"table":"'${table%%'"'*}'","to":"all","m":"seen"}}' ;;
esac
done"#;
    let note = "run = [\"true\"]\n[game]\nrun = [\"sh\", \"game.sh\"]\n";
    let files = [GAME, ("panel.toml", note), ("game.sh", script)];
    let env = Env::new(&files).await;
    let mut player = env.player().await;
    let runs = |h: &Value| h.to_string().contains("\"program\":true");
    player.hears(runs).await;
    player.says("program", json!(1)).await;
    let seen = player.hears(|h| h.get("say").is_some()).await;
    assert!(seen.to_string().contains("\"seen\""), "{seen}");
}

#[test]
fn a_game_is_called_as_its_note_says_or_as_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let game = folder.path().join("maze");
    std::fs::create_dir(&game).unwrap();
    assert_eq!(name_in(&game).as_str(), "maze");
    std::fs::write(game.join("yapp-game.toml"), "name = \"The Maze\"").unwrap();
    assert_eq!(name_in(&game).as_str(), "The Maze");
}
