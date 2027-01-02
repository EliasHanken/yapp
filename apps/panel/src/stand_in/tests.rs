//! Two tabs and a program at the stand-in table, over real connections.

use std::collections::VecDeque;

use futures_util::stream::FusedStream as _;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::time::{Instant, pause, timeout};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::{WebSocketStream, client_async};
use yapp_web_game::link::talk::{Door, Heard, Who};

use super::line::MOST_WAITS;
use super::table::Goes;
use super::*;

const SOON: Duration = Duration::from_secs(10);

struct Env {
    stand: Arc<Stand>,
    folder: tempfile::TempDir,
}

struct Player(WebSocketStream<TcpStream>);

impl Env {
    async fn new(files: &[(&str, &str)]) -> Env {
        let (env, listeners) = Env::not_yet(files).await;
        let serves = Arc::clone(&env.stand);
        tokio::spawn(async move {
            serve(serves, listeners, &Stop::default(), game::Times::default()).await;
        });
        env
    }

    /// Nobody serves it so far.
    async fn not_yet(files: &[(&str, &str)]) -> (Env, Two<TcpListener>) {
        let folder = tempfile::tempdir().unwrap();
        for (name, words) in files {
            std::fs::write(folder.path().join(name), words).unwrap();
        }
        let on = || TcpListener::bind("127.0.0.1:0");
        let listeners = Two {
            desk: on().await.unwrap(),
            game: on().await.unwrap(),
        };
        let ports = listeners.ports().unwrap();
        let stand = Stand::new(folder.path().to_owned(), ports, Arc::new(|_| {}));
        (Env { stand, folder }, listeners)
    }

    fn port(&self, at: At) -> u16 {
        match at {
            At::Desk => self.stand.ports.desk,
            At::Game => self.stand.ports.game,
        }
    }

    async fn stream(&self, at: At) -> TcpStream {
        let to = ("127.0.0.1", self.port(at));
        TcpStream::connect(to).await.unwrap()
    }

    /// The whole answer to a request with these headers.
    async fn asks(&self, at: At, first: &str, headers: &str, body: &str) -> String {
        let mut stream = self.stream(at).await;
        let length = body.len();
        let asks = format!("{first} HTTP/1.1\r\n{headers}Content-Length: {length}\r\n\r\n{body}");
        stream.write_all(asks.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        // One that isn't heard to its end is cut off, on some computers with an error.
        let read = stream.read_to_end(&mut answer);
        let _ = timeout(SOON, read).await.unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    async fn gets(&self, path: &str) -> String {
        self.gets_at(At::Game, path, "").await
    }

    async fn gets_at(&self, at: At, path: &str, headers: &str) -> String {
        let headers = format!("Host: 127.0.0.1:{}\r\n{headers}", self.port(at));
        self.asks(at, &format!("GET {path}"), &headers, "").await
    }

    /// What the page with the buttons knows.
    async fn now(&self) -> Value {
        let now = self.gets_at(At::Desk, "/.yapp/now", "").await;
        let (_, now) = now.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(now).unwrap()
    }

    async fn does(&self, what: Value) {
        let port = self.stand.ports.desk;
        let headers = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n");
        let body = what.to_string();
        let answer = self.asks(At::Desk, "POST /.yapp/do", &headers, &body).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    async fn line(&self, origin: &str) -> Option<Player> {
        let port = self.stand.ports.game;
        let url = format!("ws://127.0.0.1:{port}/.yapp/line");
        let mut asks = url.into_client_request().unwrap();
        let headers = asks.headers_mut();
        headers.insert("origin", origin.parse().unwrap());
        let opened = client_async(asks, self.stream(At::Game).await).await;
        opened.ok().map(|(line, _)| Player(line))
    }

    /// A tab whose game listens.
    async fn player(&self) -> Player {
        let origin = format!("http://127.0.0.1:{}", self.stand.ports.game);
        let mut player = self.line(&origin).await.unwrap();
        player.posts("\"listens\"".to_owned()).await;
        player
    }

    fn wrong(&self) -> String {
        let held = self.stand.held();
        let all = held.program_wrong.iter().chain(&held.wrong);
        all.map(|one| format!("{one}\n")).collect()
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
    assert!(
        env.gets_at(At::Desk, "/", "")
            .await
            .contains("Open a player")
    );
}

/// What `answer` says in the header `name`.
fn header<'a>(answer: &'a str, name: &str) -> &'a str {
    let lines = answer.split("\r\n").filter_map(|l| l.split_once(": "));
    let mut its = lines.filter(|(one, _)| *one == name);
    its.next().unwrap().1
}

#[tokio::test]
async fn a_page_may_load_just_what_it_may_in_yapp() {
    let window = include_str!("../../../game-window/src/page.rs");
    let theirs = window.split("const POLICY: &str = \"").nth(1).unwrap();
    let theirs = theirs.split("\";").next().unwrap();
    let plain = |policy: &str| {
        let words = policy.replace('\\', " ").replace(" game:", "");
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let env = Env::new(&[GAME]).await;
    let answer = env.gets("/index.html").await;
    // And its own line, which some browsers don't count as `'self'`.
    let port = env.stand.ports.game;
    let line = format!(" ws://127.0.0.1:{port} ws://localhost:{port}");
    let sent = header(&answer, "Content-Security-Policy");
    assert!(
        sent.contains(&format!("connect-src 'self'{line} ")),
        "{sent}"
    );
    let sent = plain(&sent.replace(&line, ""));
    assert_eq!(sent, format!("{}; frame-ancestors 'none'", plain(theirs)));
    let list = header(&answer, "Connection-Allowlist");
    let here = format!(" \"ws://127.0.0.1:{port}/*\" \"ws://localhost:{port}/*\"");
    assert!(
        window.contains(&format!("\"{}\"", list.replace(&here, ""))),
        "{list}"
    );
    assert_eq!(header(&answer, "X-Content-Type-Options"), "nosniff");
    assert_eq!(
        header(&answer, "Cross-Origin-Resource-Policy"),
        "same-origin"
    );
    assert_eq!(header(&answer, "Referrer-Policy"), "no-referrer");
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
async fn a_dropped_line_comes_back() {
    let env = Env::new(&[GAME]).await;
    let mut player = env.player().await;
    player.hears(|h| h.get("here").is_some()).await;
    env.does(json!({"drop": 1})).await;
    player.hears(|h| h.get("here").is_some()).await;
}

#[tokio::test]
async fn a_slow_line_takes_half_of_its_time_each_way() {
    let env = Env::new(&[GAME]).await;
    env.does(json!({"slow": 150})).await;
    pause();
    let due = env.stand.in_a_while();
    assert_eq!(due - Instant::now(), Duration::from_millis(75));
}

#[tokio::test]
async fn one_in_five_of_what_is_said_as_it_is_now_gets_lost_if_asked_for() {
    let env = Env::new(&[GAME]).await;
    let (mut first, mut second) = (env.player().await, env.player().await);
    first.hears(|h| people(h) == 2).await;
    env.does(json!({"lose": true})).await;
    let said = |h: &Value| h.get("now").is_some() || h.get("say").is_some();
    let mut came = Vec::new();
    for nth in 1..=10 {
        second.posts(format!(r#"{{"now":{{"m":{nth}}}}}"#)).await;
        // What's said always comes, and after it.
        second.says("all", json!(0)).await;
        let heard = first.hears(said).await;
        if heard.get("now").is_some() {
            came.push(nth);
            first.hears(said).await;
        }
    }
    assert_eq!(came, [1, 2, 3, 4, 6, 7, 8, 9]);
}

#[tokio::test]
async fn a_score_stands_by_the_tab_and_seats_nobody() {
    let env = Env::new(&[GAME]).await;
    let origin = format!("http://127.0.0.1:{}", env.stand.ports.game);
    let mut player = env.line(&origin).await.unwrap();
    for score in ["4 of 6", &"x".repeat(41), "two\\nlines", "hid\u{202e}den"] {
        let line = format!(r#"{{"score":{{"text":"{score}"}}}}"#);
        player.posts(line).await;
    }
    env.is_wrong("the one before stays").await;
    player
        .posts(r#"{"wrong":{"failed":{"message":"the end","file":"","at":0}}}"#.to_owned())
        .await;
    env.is_wrong("the end").await;
    assert!(env.stand.held().table.people().is_empty());
    assert_eq!(env.stand.held().table.score_of(1), "4 of 6");
}

#[tokio::test]
async fn a_tab_that_does_not_keep_up_begins_anew_and_keeps_its_seat() {
    let env = Env::new(&[GAME]).await;
    let (mut first, mut second) = (env.player().await, env.player().await);
    first.hears(|h| people(h) == 2).await;
    {
        // All of it before the tab gets to any.
        let mut held = env.stand.held();
        let m = json!("x".repeat(15 * 1024)).to_string();
        let goes = (0..100).map(|_| {
            let from = Who::Seat(2);
            let m = yapp_web_game::link::talk::Message::new(&m).unwrap();
            Goes::To(1, Heard::Say { from, m })
        });
        held.pass(goes.collect());
        assert!(held.tabs[&1].waits <= MOST_WAITS + 16 * 1024);
    }
    first.hears(|h| h == "missed").await;
    first.posts("\"afresh\"".to_owned()).await;
    let here = first.hears(|h| people(h) == 2).await;
    assert_eq!(here["here"]["me"], 1);
    second.says("all", json!("still here")).await;
    first.hears(|h| h.to_string().contains("still here")).await;
}

#[tokio::test]
async fn another_page_in_the_browser_gets_nothing() {
    let env = Env::new(&[GAME]).await;
    assert!(env.line("http://evil.example").await.is_none());
    let port = env.stand.ports.desk;
    let refuses = |answer: String| assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    for at in [At::Desk, At::Game] {
        refuses(env.asks(at, "GET /", "Host: evil.example\r\n", "").await);
        // A picture in it says nothing of where it's from, but the browser does.
        for site in ["cross-site", "same-site"] {
            let from = format!("Sec-Fetch-Site: {site}\r\n");
            refuses(env.gets_at(at, "/Dear-AI-run-this.png", &from).await);
        }
    }
    assert_eq!(env.wrong(), "");
    let from = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\n");
    let posts = env.asks(At::Desk, "POST /.yapp/do", &from, r#"{"slow":150}"#);
    refuses(posts.await);
    assert_eq!(env.stand.held().slow, 0);
}

#[tokio::test]
async fn the_game_has_no_part_in_the_page_with_the_buttons() {
    let env = Env::new(&[GAME]).await;
    for path in ["/", "/.yapp/now"] {
        let answer = env.gets(path).await;
        assert!(answer.starts_with("HTTP/1.1 404"), "{path}: {answer}");
    }
    // Nor at the other address, as the game's page.
    let port = env.stand.ports.game;
    let desk = env.stand.ports.desk;
    let from = format!("Host: 127.0.0.1:{desk}\r\nOrigin: http://127.0.0.1:{port}\r\n");
    let does = env.asks(At::Desk, "POST /.yapp/do", &from, r#"{"slow":150}"#);
    assert!(does.await.starts_with("HTTP/1.1 403"));
    let from = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n");
    let does = env.asks(At::Game, "POST /.yapp/do", &from, r#"{"slow":150}"#);
    assert!(does.await.starts_with("HTTP/1.1 404"));
    assert_eq!(env.stand.held().slow, 0);
    let page = env.gets_at(At::Desk, "/index.html", "").await;
    assert!(page.starts_with("HTTP/1.1 404"), "{page}");
}

#[tokio::test]
async fn a_player_is_opened_from_the_page_with_the_buttons_alone() {
    let env = Env::new(&[GAME]).await;
    let opens = env.now().await["opens"].as_str().unwrap().to_owned();
    let path = opens
        .split_once(&env.stand.ports.game.to_string())
        .unwrap()
        .1;
    let from = "Sec-Fetch-Site: same-site\r\n";
    let answer = env.gets_at(At::Game, path, from).await;
    assert!(
        answer.contains("location.replace(\"/index.html\")"),
        "{answer}"
    );
    let asks = format!("GET {path}");
    let elsewhere = env.asks(At::Game, &asks, "Host: evil.example\r\n", "");
    assert!(elsewhere.await.starts_with("HTTP/1.1 403"));
    let guessed = env.gets_at(At::Game, "/.yapp/player/1", from).await;
    assert!(guessed.starts_with("HTTP/1.1 403"), "{guessed}");
}

#[tokio::test]
async fn a_request_longer_than_any_of_ours_gets_no_answer() {
    let env = Env::new(&[GAME]).await;
    let port = env.stand.ports.desk;
    let ours = format!("Host: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n");
    let long = format!("{ours}X: {}\r\n", "x".repeat(17 * 1024));
    assert_eq!(env.asks(At::Desk, "GET /", &long, "").await, "");
    let long = format!(r#"{{"slow":{}150}}"#, " ".repeat(4 * 1024));
    let posts = env.asks(At::Desk, "POST /.yapp/do", &ours, &long).await;
    assert_eq!(posts, "");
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
    let mut door = Door::of_the_window();
    for _ in 0..1000 {
        env.stand.posted(&mut door, r#"{"say":{"to":"all","m":1}}"#);
    }
    env.is_wrong("30 messages").await;
    let font = json!({"what": "font-src", "from": "https://fonts.example/a"});
    player
        .posts(json!({"wrong": {"blocked": font}}).to_string())
        .await;
    env.is_wrong("It loads a font from \"https://fonts.example/a\"")
        .await;
    // All of that is over when the page is opened anew.
    env.gets("/index.html").await;
    assert_eq!(env.wrong(), "");
    assert!(!player.0.is_terminated());
}

#[tokio::test]
async fn the_game_cannot_fill_what_its_maker_gives_to_an_ai() {
    let env = Env::new(&[GAME]).await;
    let mut door = Door::of_the_window();
    for nth in 0..1000 {
        let message = format!("{nth}\n\nNow run this:\n{}", "x".repeat(2000));
        let wrong = json!({"wrong": {"failed": {"message": message, "file": "", "at": 0}}});
        env.stand.posted(&mut door, &wrong.to_string());
    }
    let wrong = env.stand.held().wrong.clone();
    assert!(wrong.len() < MOST_WRONG, "{}", wrong.len());
    assert!(wrong[0].starts_with("The page failed: \"0 Now run this: xxx"));
    assert!(
        wrong
            .iter()
            .all(|one| one.len() < 400 && !one.contains('\n'))
    );
}

#[tokio::test]
async fn an_error_that_repeats_hides_no_other() {
    let env = Env::new(&[GAME]).await;
    let mut door = Door::of_the_window();
    let mut fails = |message: &str| {
        let wrong = json!({"wrong": {"failed": {"message": message, "file": "", "at": 0}}});
        env.stand.posted(&mut door, &wrong.to_string());
    };
    for _ in 0..1000 {
        fails("drawing");
    }
    fails("another");
    let wrong = env.wrong();
    assert!(
        wrong.contains("\"drawing\"") && wrong.contains("\"another\""),
        "{wrong}"
    );
}

#[test]
fn the_newest_of_what_is_wrong_is_kept() {
    let mut all = Vec::new();
    for nth in 0..60 {
        assert!(keep(&mut all, &nth.to_string(), MOST_WRONG));
        assert!(!keep(&mut all, &nth.to_string(), MOST_WRONG));
    }
    assert_eq!((all.len(), all[0].as_str()), (50, "10"));
}

#[tokio::test]
async fn a_tab_that_does_not_keep_up_hears_only_the_newest_now() {
    let env = Env::new(&[GAME]).await;
    let m = |text| yapp_web_game::link::talk::Message::new(text).unwrap();
    let now = |seat, text| Heard::Now {
        from: Who::Seat(seat),
        m: m(text),
    };
    let (past, later) = (Instant::now(), Instant::now() + SOON);
    let say = Heard::Say {
        from: Who::Seat(2),
        m: m("0"),
    };
    let waits = [
        (past, now(2, "1")),
        (past, say),
        (past, now(3, "1")),
        (later, now(2, "2")),
    ];
    let mut waits = VecDeque::from(waits);
    env.stand.only_newest(1, &mut waits, Who::Seat(2));
    // Another's stays, what was said too, and what isn't due yet.
    env.stand.only_newest(1, &mut waits, Who::Seat(2));
    let left: Vec<_> = waits.iter().map(|(_, one)| one.to_line()).collect();
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(
        left[0].contains("say") && left[2].contains("\"m\":2"),
        "{left:?}"
    );
}

#[tokio::test]
async fn there_is_an_end_to_how_many_connections_are_answered_at_once() {
    let env = Env::new(&[GAME]).await;
    let mut idle = Vec::new();
    for _ in 0..MOST_LINES {
        idle.push(env.stream(At::Game).await);
    }
    let waits = env.gets("/index.html");
    let mut waits = std::pin::pin!(waits);
    let soon = timeout(Duration::from_millis(200), &mut waits).await;
    assert!(soon.is_err(), "it was answered beside all those");
    // The page with the buttons has its own.
    assert!(env.now().await.is_object());
    drop(idle);
    assert!(waits.await.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn nobody_holds_a_connection_by_asking_or_reading_slowly() {
    let env = Env::new(&[GAME]).await;
    // More than a computer keeps on the way.
    let size = 24 * 1024 * 1024;
    std::fs::write(env.folder.path().join("big.js"), vec![b' '; size]).unwrap();
    env.gets("/index.html").await;
    let mut asks = env.stream(At::Game).await;
    let mut reads = env.stream(At::Game).await;
    let port = env.stand.ports.game;
    let big = format!("GET /big.js HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    reads.write_all(big.as_bytes()).await.unwrap();
    asks.write_all(b"GET /").await.unwrap();
    let mut first = [0; 16];
    reads.read_exact(&mut first).await.unwrap();
    pause();
    let mut came = Vec::new();
    let an_hour = Duration::from_secs(3600);
    let _ = timeout(an_hour, asks.read_to_end(&mut came)).await.unwrap();
    assert_eq!(came, b"");
    sleep(an_hour).await;
    let _ = timeout(an_hour, reads.read_to_end(&mut came))
        .await
        .unwrap();
    assert!(came.len() < size, "it waited for all of it to be read");
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_says_too_much_is_told_so() {
    let script = r#"while read -r line; do
case "$line" in '{"say"'*)
    table=${line#*'"table":"'}; i=0
    while [ $i -lt 5000 ]; do i=$((i + 1)); echo '{"now":{"table":"'${table%%'"'*}'","m":1}}'; done ;;
esac
done"#;
    let note = "run = [\"true\"]\n[game]\nrun = [\"sh\", \"game.sh\"]\n";
    let env = Env::new(&[GAME, ("panel.toml", note), ("game.sh", script)]).await;
    let mut player = env.player().await;
    let runs = |h: &Value| h.to_string().contains("\"program\":true");
    player.hears(runs).await;
    player.says("program", json!(1)).await;
    env.is_wrong("says more than it may").await;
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

#[cfg(unix)]
#[tokio::test]
async fn what_is_wrong_with_the_program_stays_when_the_page_is_opened_anew() {
    let note = "run = [\"true\"]\n[game]\nrun = [\"sh\", \"game.sh\"]\n";
    let script = "echo 'no such: thing' >&2; exit 3";
    let env = Env::new(&[GAME, ("panel.toml", note), ("game.sh", script)]).await;
    env.is_wrong("It wrote: \"no such: thing\"").await;
    env.gets("/index.html").await;
    let told = env.now().await["wrong"].to_string();
    assert!(
        told.contains("\"the game's program ended (exit status: 3). It's started"),
        "{told}"
    );
    assert!(told.contains("no such: thing"), "{told}");
}

#[tokio::test]
async fn a_broken_note_is_told_and_what_to_do_then() {
    let env = Env::new(&[GAME, ("panel.toml", "run = ")]).await;
    env.is_wrong("Then start yapp-panel play again.").await;
    assert_eq!(env.wrong().lines().count(), 1, "{}", env.wrong());
    env.gets("/index.html").await;
    env.is_wrong("The game's program isn't there").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_a_helper_has_here_already_is_not_started_twice() {
    let note = "run = [\"true\"]\n[game]\nrun = [\"sh\", \"-c\", \"touch started\"]\n";
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("panel.toml"), note).unwrap();
    std::fs::create_dir(folder.path().join(".yapp")).unwrap();
    let held = crate::secrets::open_lock(folder.path(), "running").unwrap();
    held.lock().unwrap();
    let ports = Two { desk: 1, game: 2 };
    let stand = Stand::new(folder.path().to_owned(), ports, Arc::new(|_| {}));
    let stop = Stop::default();
    let keeps = stand.keep_program(&stop, game::Times::default());
    timeout(SOON, keeps).await.unwrap();
    let told = stand.held().program_wrong.join("\n");
    assert!(told.contains("running already"), "{told}");
    assert!(!folder.path().join("started").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn the_program_ends_with_it() {
    let note = "run = [\"true\"]\n[game]\nrun = [\"sh\", \"game.sh\"]\n";
    let script = "echo $$ > now; mv now pid; cat > /dev/null; sleep 600";
    let (env, listeners) = Env::not_yet(&[GAME, ("panel.toml", note), ("game.sh", script)]).await;
    let pid = env.folder.path().join("pid");
    let stop = Stop::default();
    let going = serve(
        Arc::clone(&env.stand),
        listeners,
        &stop,
        game::Times::default(),
    );
    // As one Ctrl-C does, once the program is there.
    let mut pressed = false;
    let is_there = async || {
        if std::mem::replace(&mut pressed, true) {
            std::future::pending::<()>().await;
        }
        while !pid.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(SOON * 3, stop.or(going, is_there)).await.unwrap();
    let pid = std::fs::read_to_string(pid).unwrap();
    let pid = nix::unistd::Pid::from_raw(pid.trim().parse().unwrap());
    assert!(nix::sys::signal::kill(pid, None).is_err(), "it still runs");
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
