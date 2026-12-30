//! A game's program and its line to the tables, against a scripted server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use yapp_bot::games::{GamePlayerId, Happens, Options, ProgramTableId, Says, To, run};
use yapp_bot::{BotToken, Client, Error, Result};
use yapp_protocol::bot_gateway::close;

const TOKEN: &str = "yapp_b_games-test-token-never-logged";
const SOON: Duration = Duration::from_secs(5);
const MS: Duration = Duration::from_millis(1);

type Ws = WebSocketStream<TcpStream>;

/// The server's end, and the program's.
struct Both {
    listener: TcpListener,
    happens: mpsc::Receiver<Happens>,
    says: mpsc::Sender<Says>,
    runs: JoinHandle<Result<()>>,
}

impl Both {
    async fn new() -> Both {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let client = Client::new(&server, BotToken::new(TOKEN).unwrap()).unwrap();
        let options = Options {
            min_backoff: 20 * MS,
            max_backoff: 40 * MS,
            not_yet: 30 * MS,
            silent_for: 1000 * MS,
        };
        let (to, happens) = mpsc::channel(4);
        let (says, from) = mpsc::channel(4);
        let runs = tokio::spawn(async move { run(&client, &options, to, from).await });
        Both {
            listener,
            happens,
            says,
            runs,
        }
    }

    async fn accepts(&self) -> Ws {
        let (tcp, _) = timeout(SOON, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        tokio_tungstenite::accept_hdr_async(tcp, |asks: &Request, answer: Response| {
            assert_eq!(asks.uri().path(), "/v1/bot/games");
            let bearer = asks.headers().get("authorization").unwrap();
            assert_eq!(bearer, &format!("Bearer {TOKEN}"));
            Ok(answer)
        })
        .await
        .unwrap()
    }

    async fn refuses(&self, status: u16) {
        let (tcp, _) = timeout(SOON, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        let refused = tokio_tungstenite::accept_hdr_async(tcp, move |_: &Request, _: Response| {
            let mut answer = ErrorResponse::new(None);
            *answer.status_mut() = StatusCode::from_u16(status).unwrap();
            Err(answer)
        });
        assert!(refused.await.is_err());
    }

    async fn next(&mut self) -> Happens {
        timeout(SOON, self.happens.recv()).await.unwrap().unwrap()
    }

    async fn nothing_happens(&mut self) {
        let next = timeout(100 * MS, self.happens.recv()).await;
        assert!(next.is_err(), "{next:?}");
    }

    async fn ended(self) -> Result<()> {
        timeout(SOON, self.runs).await.unwrap().unwrap()
    }
}

async fn tells(ws: &mut Ws, lines: &[Value]) {
    let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
    ws.send(Message::text(lines.join("\n"))).await.unwrap();
}

fn here(table: ProgramTableId, seats: &[u8]) -> Value {
    let people = seats
        .iter()
        .map(|seat| json!({"seat": seat, "player": null}));
    let people: Vec<Value> = people.collect();
    json!({"here": {"table": table, "game": "Chess", "people": people}})
}

fn seats(happens: &Happens) -> Vec<(ProgramTableId, Vec<u8>)> {
    let tables = match happens {
        Happens::There(tables) => tables.clone(),
        Happens::Here(table) => vec![table.clone()],
        other => panic!("{other:?}"),
    };
    let seats = |one: &yapp_bot::games::AtTable| one.people.iter().map(|p| p.seat).collect();
    tables.iter().map(|one| (one.table, seats(one))).collect()
}

fn say(table: ProgramTableId, m: &str) -> Says {
    let (to, m) = (To::Seat(1), m.to_owned());
    Says::Say { table, to, m }
}

async fn heard(ws: &mut Ws) -> Value {
    loop {
        let next = timeout(SOON, ws.next()).await.unwrap().unwrap().unwrap();
        if let Message::Text(text) = next {
            assert!(!text.contains(TOKEN));
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn it_hears_all_its_tables_at_once_and_then_each_change() {
    let mut both = Both::new().await;
    let mut ws = both.accepts().await;
    let [one, two, three] = std::array::from_fn(|_| ProgramTableId::random());
    tells(
        &mut ws,
        &[here(one, &[1]), here(two, &[1]), here(three, &[1])],
    )
    .await;
    tells(
        &mut ws,
        &[json!({"gone": {"table": two}}), here(one, &[1, 2])],
    )
    .await;
    both.nothing_happens().await;
    // One that isn't among them went meanwhile; a word it doesn't know is no harm.
    tells(&mut ws, &[json!({"later": 1}), json!({"tables": [one]})]).await;
    assert_eq!(seats(&both.next().await), [(one, vec![1, 2])]);
    let player = GamePlayerId::random();
    tells(
        &mut ws,
        &[
            here(three, &[4]),
            json!({"say": {"table": one, "from": 2, "m": {"b": 1, "a": [1.50]}}}),
            json!({"gone": {"table": one}}),
            json!({"forget": {"player": player}}),
        ],
    )
    .await;
    assert_eq!(seats(&both.next().await), [(three, vec![4])]);
    let Happens::Said { table, seat, m } = both.next().await else {
        panic!("not a word")
    };
    let m: Value = serde_json::from_str(&m).unwrap();
    assert_eq!((table, seat, m), (one, 2, json!({"b": 1, "a": [1.5]})));
    assert_eq!(both.next().await, Happens::Gone(one));
    assert_eq!(both.next().await, Happens::Forget(player));

    both.says.send(say(three, "{\"x\": 1}")).await.unwrap();
    both.says.send(say(three, "no JSON")).await.unwrap();
    both.says.send(Says::Forgot(player)).await.unwrap();
    let said = json!({"say": {"table": three, "to": {"seat": 1}, "m": {"x": 1}}});
    assert_eq!(heard(&mut ws).await, said);
    assert_eq!(heard(&mut ws).await, json!({"forgot": {"player": player}}));
}

#[tokio::test]
async fn a_silent_line_is_left_for_a_new_one_and_pings_keep_it() {
    let mut both = Both::new().await;
    let mut ws = both.accepts().await;
    tells(&mut ws, &[json!({"tables": []})]).await;
    assert_eq!(both.next().await, Happens::There(vec![]));
    for _ in 0..15 {
        ws.send(Message::Ping(Default::default())).await.unwrap();
        both.nothing_happens().await;
    }
    // Nothing more, and it isn't closed either.
    let mut next = both.accepts().await;
    assert_eq!(both.next().await, Happens::Away);
    let table = ProgramTableId::random();
    tells(&mut next, &[here(table, &[3]), json!({"tables": [table]})]).await;
    assert_eq!(seats(&both.next().await), [(table, vec![3])]);
    // One that ends before it was at its tables changes nothing.
    drop(next);
    assert_eq!(both.next().await, Happens::Away);
    let mut short = both.accepts().await;
    tells(&mut short, &[here(table, &[3])]).await;
    drop(short);
    let _last = both.accepts().await;
    both.nothing_happens().await;
}

#[tokio::test]
async fn what_comes_is_read_while_nothing_can_be_said() {
    let mut both = Both::new().await;
    let mut ws = both.accepts().await;
    let table = ProgramTableId::random();
    tells(&mut ws, &[here(table, &[1]), json!({"tables": [table]})]).await;
    both.next().await;
    // The server takes nothing for a while: at some point nothing more goes.
    let long = format!("\"{}\"", "x".repeat(15_000));
    let full = async {
        loop {
            both.says.send(say(table, &long)).await.unwrap();
        }
    };
    assert!(
        timeout(300 * MS, full).await.is_err(),
        "there's always room"
    );
    for seat in 2..60 {
        tells(&mut ws, &[here(table, &[1, seat])]).await;
        assert_eq!(seats(&both.next().await), [(table, vec![1, seat])]);
    }
}

#[tokio::test]
async fn without_a_line_nobody_waits_to_say_something() {
    let mut both = Both::new().await;
    let table = ProgramTableId::random();
    for _ in 0..50 {
        let said = both.says.send(say(table, "1"));
        timeout(SOON, said).await.unwrap().unwrap();
    }
    let mut ws = both.accepts().await;
    tells(&mut ws, &[json!({"tables": []})]).await;
    both.next().await;
    both.says.send(say(table, "2")).await.unwrap();
    // At most the few that were still on their way come, and in order.
    let mut last = Value::Null;
    for _ in 0..10 {
        last = heard(&mut ws).await["say"]["m"].clone();
        if last == 2 {
            break;
        }
    }
    assert_eq!(last, 2);
}

#[tokio::test]
async fn a_program_that_doesnt_keep_up_begins_anew() {
    let mut both = Both::new().await;
    let mut ws = both.accepts().await;
    let table = ProgramTableId::random();
    tells(&mut ws, &[json!({"tables": []})]).await;
    let word = json!({"say": {"table": table, "from": 1, "m": 1}});
    let many = vec![word; 1_000];
    for _ in 0..11 {
        tells(&mut ws, &many).await;
    }
    // No new line while all that waits: with every line there would be more of it.
    let early = timeout(300 * MS, both.listener.accept()).await;
    assert!(early.is_err(), "a new line, and no room for it");
    // What's said meanwhile goes nowhere, as whenever there's no line.
    for _ in 0..10 {
        let says = both.says.send(say(table, "1"));
        timeout(SOON, says).await.unwrap().unwrap();
    }
    let mut said = 0;
    assert_eq!(both.next().await, Happens::There(vec![]));
    loop {
        match both.next().await {
            Happens::Said { .. } => said += 1,
            Happens::Away => break,
            other => panic!("{other:?}"),
        }
    }
    assert!((9_000..=10_020).contains(&said), "{said}");
    let mut next = both.accepts().await;
    tells(&mut next, &[json!({"tables": []})]).await;
    assert_eq!(both.next().await, Happens::There(vec![]));
}

#[tokio::test]
async fn it_waits_to_be_named_and_ends_where_waiting_wouldnt_help() {
    let mut both = Both::new().await;
    for status in [403, 404, 429, 500] {
        both.refuses(status).await;
    }
    let mut ws = both.accepts().await;
    tells(&mut ws, &[json!({"tables": []})]).await;
    both.next().await;
    let bye = |code: u16| {
        Some(CloseFrame {
            code: code.into(),
            reason: "".into(),
        })
    };
    ws.close(bye(close::REVOKED)).await.unwrap();
    assert_eq!(both.next().await, Happens::Away);
    let mut ws = both.accepts().await;
    ws.close(bye(close::REPLACED)).await.unwrap();
    assert!(matches!(both.ended().await, Err(Error::Replaced)));

    let both = Both::new().await;
    both.refuses(401).await;
    assert!(matches!(both.ended().await, Err(Error::TokenRefused(_))));
    // Nobody hears it any more.
    let Both {
        happens,
        runs,
        listener,
        says,
    } = Both::new().await;
    drop(happens);
    timeout(SOON, runs).await.unwrap().unwrap().unwrap();
    drop((listener, says));
}

/// Whatever the server sends without end, the line begins anew instead of keeping it all.
#[tokio::test]
async fn what_waits_has_a_limit_whatever_it_is() {
    let many: Vec<u8> = (0..250).cycle().take(40_000).collect();
    let table = ProgramTableId::random();
    // Who sits there, again and again, before and after it's at its tables. Nobody reads it.
    for there in [false, true] {
        let mut both = Both::new().await;
        let mut ws = both.accepts().await;
        if there {
            tells(&mut ws, &[json!({"tables": []})]).await;
        }
        let word = Message::text(here(table, &many).to_string());
        let mut sent = 0;
        let full = async {
            while ws.send(word.clone()).await.is_ok() {
                sent += word.len();
            }
        };
        timeout(4 * SOON, full).await.expect("it has to end");
        assert!(sent < 16 << 20, "{sent} bytes, there: {there}");
        // Once the program has heard what waits there's room for a new line.
        while there && both.next().await != Happens::Away {}
        both.accepts().await;
    }
    // Small ones: more tables than there can be.
    let both = Both::new().await;
    let mut ws = both.accepts().await;
    for _ in 0..11 {
        let some: Vec<Value> = (0..1_000)
            .map(|_| here(ProgramTableId::random(), &[]))
            .collect();
        let lines: Vec<String> = some.iter().map(Value::to_string).collect();
        let _ = ws.send(Message::text(lines.join("\n"))).await;
    }
    both.accepts().await;
    // One message longer than any of the server's.
    let both = Both::new().await;
    let mut ws = both.accepts().await;
    tells(&mut ws, &[json!({"tables": []})]).await;
    let _ = ws.send(Message::text(" ".repeat(5 << 20))).await;
    both.accepts().await;
}

#[tokio::test]
async fn a_line_that_never_says_where_it_is_isnt_kept_by_its_pings() {
    let both = Both::new().await;
    let mut ws = both.accepts().await;
    let pings = async {
        while ws.send(Message::Ping(Default::default())).await.is_ok() {
            tokio::time::sleep(50 * MS).await;
        }
    };
    timeout(3000 * MS, pings).await.expect("a second is enough");
    both.accepts().await;
}
