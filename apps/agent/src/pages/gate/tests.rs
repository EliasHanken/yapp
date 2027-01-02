use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use yapp_bot::BotToken;
use yapp_bot::types::{
    AgentDocDto, AgentDocResponse, AgentReadersDto, DocChange, DocEditId, ErrorCode,
};
use yapp_domain::{ChannelId, UserId};

use super::*;
use crate::job_page::{Piece, Write};
use crate::own::Own;
use crate::pages::put_down;

/// What it does with a request that writes. After the first one other people see the place.
#[derive(Clone, Copy)]
enum Does {
    /// It gets no answer.
    Lost,
    /// Somebody changed the words meanwhile.
    Changed,
    /// It takes it, and never heard of who sees a page.
    TooOld,
}

/// A server that says what a page is in and who sees it, and hears what's written.
struct Server {
    at: String,
    wrote: Arc<Mutex<Vec<String>>>,
    me: Me,
    page: DocId,
}

impl Server {
    async fn new(does: Does) -> Server {
        let (place, page) = (DocId::new(), DocId::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let wrote: Arc<Mutex<Vec<String>>> = Arc::default();
        let hears = wrote.clone();
        let says = move |line: &str| -> Option<(u16, String)> {
            let mut wrote = hears.lock().unwrap();
            if line.starts_with("POST") {
                wrote.push(line.to_owned());
                return match does {
                    Does::Lost => None,
                    Does::TooOld => Some((200, r#"{"number":1}"#.to_owned())),
                    Does::Changed => {
                        let code = serde_json::to_value(ErrorCode::WordsChanged).unwrap();
                        let error = serde_json::json!({ "code": code, "message": "Changed" });
                        Some((409, serde_json::json!({ "error": error }).to_string()))
                    }
                };
            }
            if !line.contains("/readers") {
                let doc = AgentDocDto {
                    id: page,
                    title: "A weekend".to_owned(),
                    changed_at: time::OffsetDateTime::UNIX_EPOCH,
                    may_change: true,
                };
                let text = "one".to_owned();
                let doc = AgentDocResponse { doc, text };
                return Some((200, serde_json::to_string(&doc).unwrap()));
            }
            if matches!(does, Does::TooOld) {
                return Some((404, String::new()));
            }
            let of_channel = line.contains("/channels/");
            let readers = AgentReadersDto {
                people: 2,
                everyone: of_channel,
                digest: if wrote.is_empty() { "these" } else { "others" }.to_owned(),
                above: match line.contains(&page.to_string()) {
                    true => vec![place],
                    false => Vec::new(),
                },
            };
            Some((200, serde_json::to_string(&readers).unwrap()))
        };
        tokio::spawn(async move {
            while let Ok((mut to, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                    let mut some = [0; 4096];
                    match to.read(&mut some).await.unwrap() {
                        0 => break,
                        n => head.extend_from_slice(&some[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                if let Some((status, body)) = says(head.lines().next().unwrap_or_default()) {
                    let head = format!(
                        "HTTP/1.1 {status} So\r\ncontent-type: application/json\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = to.write_all((head + &body).as_bytes()).await;
                }
            }
        });
        let me = Me {
            agent: UserId::new(),
            username: "atlas-bot".to_owned(),
            owner: UserId::new(),
            owner_name: "Alice".to_owned(),
            channel: ChannelId::new(),
            partner: None,
            shows_charts: true,
            pages_in: Some(PagesIn {
                page: place,
                everyone: false,
                readers: "these".to_owned(),
                from_closed: false,
            }),
        };
        Server {
            at,
            wrote,
            me,
            page,
        }
    }

    fn client(&self) -> Client {
        let token = BotToken::new("yapp_b_test-token").unwrap();
        Client::new(&self.at, token).unwrap()
    }

    /// How many requests that write it heard.
    fn wrote(&self) -> usize {
        self.wrote.lock().unwrap().len()
    }
}

fn append() -> DocChange {
    let text = "Room 12".to_owned();
    DocChange::Append { text }
}

/// No answer came, and before the second try the place was opened to others.
#[tokio::test]
async fn it_looks_again_before_each_try() {
    let made = Made::default();
    for by in [By::Job, By::Ai(&made)] {
        for picture in [false, true] {
            let server = Server::new(Does::Lost).await;
            let (client, sent) = (server.client(), Sent::default());
            let gate = Gate {
                client: &client,
                me: &server.me,
                sent: &sent,
                by,
            };
            let request = ChangeDocRequest {
                request_id: DocEditId::new(),
                changes: vec![append()],
            };
            let came = match picture {
                true => {
                    let sent = gate.sends_picture(server.page, b"png", || true).await;
                    sent.map(|_| ())
                }
                false => gate.sends_change(server.page, &request, || true).await,
            };
            let Err(Left::Held { held, lost: true }) = came else {
                panic!("it went in");
            };
            assert_eq!((held.why, server.wrote()), (Not::OthersSeeIt, 1));
        }
    }
}

/// People typed there, so it's put another way, and meanwhile the place was opened to others.
#[tokio::test]
async fn it_looks_again_before_it_writes_another_way() {
    for (is_ours, writes) in [(false, 1), (true, 2)] {
        let server = Server::new(Does::Changed).await;
        let (client, sent, made) = (server.client(), Sent::default(), Made::default());
        let gate = Gate {
            client: &client,
            me: &server.me,
            sent: &sent,
            by: By::Ai(&made),
        };
        let piece = Piece {
            change: append(),
            or_at_the_end: None,
            is_ours,
        };
        let write = Write::Pieces(server.page, DocEditId::new(), vec![piece]);
        let came = put_down(gate, &write, || true).await;
        assert_eq!(server.wrote(), writes);
        if !is_ours {
            assert_eq!(came, Err(Not::OthersSeeIt));
        }
    }
}

/// The AI hears why, and doesn't look for a page that's there.
#[tokio::test]
async fn it_says_that_the_server_is_too_old() {
    let server = Server::new(Does::TooOld).await;
    let (client, sent, made) = (server.client(), Sent::default(), Made::default());
    let gate = Gate {
        client: &client,
        me: &server.me,
        sent: &sent,
        by: By::Ai(&made),
    };
    let held = gate.may(server.page).await.unwrap_err();
    assert_eq!(held.told, TOO_OLD);
    let nowhere = Me {
        pages_in: None,
        ..server.me.clone()
    };
    let gate = Gate {
        me: &nowhere,
        ..gate
    };
    assert!(gate.may(server.page).await.is_ok());
    // Some page of an earlier job is known, and there's no place any more.
    let mut made = Made::default();
    made.adds(DocId::new(), DocEditId::new());
    let by = By::Ai(&made);
    let held = Gate { by, ..gate }.may(server.page).await.unwrap_err();
    assert_eq!(held.told, TOO_OLD_FOR_ANY);
}

/// The list can't be read: then only what stands in the place, and fits, is written.
#[tokio::test]
async fn without_the_list_it_writes_only_in_the_place() {
    let data = tempfile::tempdir().unwrap();
    let own = Own::at(data.path().to_owned());
    std::fs::write(own.made(), "?").unwrap();
    let made = Made::before(&own);
    let server = Server::new(Does::Lost).await;
    let (client, sent) = (server.client(), Sent::default());
    let gate = |me| Gate {
        client: &client,
        me,
        sent: &sent,
        by: By::Ai(&made),
    };
    assert!(gate(&server.me).may(server.page).await.is_ok());
    let elsewhere = DocId::new();
    let held = gate(&server.me).may(elsewhere).await.unwrap_err();
    assert_eq!(held.told, LOST);
    let nowhere = Me {
        pages_in: None,
        ..server.me.clone()
    };
    let held = gate(&nowhere).may(server.page).await.unwrap_err();
    assert_eq!(held.told, LOST);
}
