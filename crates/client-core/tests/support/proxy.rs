//! A TCP proxy that can cut connections, refuse new ones, forget those there are, or silently
//! drop the server→client direction (to lose responses after the server committed).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub struct FaultProxy {
    addr: SocketAddr,
    state: Arc<State>,
}

struct State {
    blackhole_downstream: AtomicBool,
    /// While true, server→client bytes wait (nothing is lost): answers come late.
    holding_downstream: tokio::sync::watch::Sender<bool>,
    /// Likewise, but only what the gateway says.
    holding_gateway: tokio::sync::watch::Sender<bool>,
    /// While set, answers to requests with this text wait, and nothing else does.
    holding_answers: tokio::sync::watch::Sender<Option<String>>,
    /// While set, requests with this text wait, before the server hears of them.
    holding_requests: tokio::sync::watch::Sender<Option<String>>,
    accepting: AtomicBool,
    /// How often the connections there were have been forgotten.
    forgotten: tokio::sync::watch::Sender<u64>,
    conns: Mutex<Vec<Conn>>,
    /// All that clients sent.
    asked: std::sync::Mutex<Vec<u8>>,
}

/// A connection that's open, or was.
#[derive(Clone, Default)]
struct Conn {
    cut: CancellationToken,
    /// The first the client sent on it.
    opened: Arc<std::sync::Mutex<Vec<u8>>>,
    /// What the client sent since the last answer it got.
    unanswered: Arc<std::sync::Mutex<Vec<u8>>>,
    /// The server has answered, and that waits here.
    answer_held: Arc<AtomicBool>,
}

impl Conn {
    fn waits_for(&self, text: &str) -> bool {
        has(&self.unanswered.lock().unwrap(), text)
    }
}

fn has(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

impl FaultProxy {
    pub async fn start(upstream: SocketAddr) -> FaultProxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State {
            blackhole_downstream: AtomicBool::new(false),
            holding_downstream: tokio::sync::watch::Sender::new(false),
            holding_gateway: tokio::sync::watch::Sender::new(false),
            holding_answers: tokio::sync::watch::Sender::new(None),
            holding_requests: tokio::sync::watch::Sender::new(None),
            accepting: AtomicBool::new(true),
            forgotten: tokio::sync::watch::Sender::new(0),
            conns: Mutex::new(Vec::new()),
            asked: Default::default(),
        });
        let st = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    return;
                };
                if !st.accepting.load(Ordering::SeqCst) {
                    drop(client);
                    continue;
                }
                let Ok(server) = TcpStream::connect(upstream).await else {
                    continue;
                };
                let conn = Conn::default();
                {
                    // Cut while it was connecting upstream (refused, then `cut_all`
                    // drained the list before it was in): it's cut too. Checked under
                    // the lock `cut_all` drains with, so it's either drained or sees it.
                    let mut conns = st.conns.lock().await;
                    if !st.accepting.load(Ordering::SeqCst) {
                        continue;
                    }
                    conns.push(conn.clone());
                }
                let st2 = st.clone();
                tokio::spawn(async move { pipe(client, server, conn, st2).await });
            }
        });
        FaultProxy { addr, state }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// How often clients sent `text`, such as a request's method and path.
    pub fn asked_for(&self, text: &str) -> usize {
        let asked = self.state.asked.lock().unwrap();
        let text = text.as_bytes();
        asked.windows(text.len()).filter(|w| *w == text).count()
    }

    /// What every request was for, as a proxy's log keeps it: its method and address.
    pub fn addresses(&self) -> Vec<String> {
        let asked = self.state.asked.lock().unwrap();
        let asked = String::from_utf8_lossy(&asked);
        let lines = asked.split("\r\n");
        let first = lines.filter_map(|line| line.strip_suffix(" HTTP/1.1"));
        // A body has no line end of its own, so it may stand before the next first line.
        let bare = first.filter_map(|line| line.rsplit('}').next());
        bare.map(str::to_owned).collect()
    }

    /// Drop every open connection.
    pub async fn cut_all(&self) {
        for conn in self.state.conns.lock().await.drain(..) {
            conn.cut.cancel();
        }
    }

    /// Drop the connections on which a request with `text`, such as a method and path, waits
    /// for its answer: the client knows at once that none will come. The others go on. False
    /// if there are none.
    pub async fn cut_unanswered(&self, text: &str) -> bool {
        let conns = self.state.conns.lock().await;
        let asking = conns.iter().filter(|c| !c.cut.is_cancelled());
        let asking: Vec<_> = asking.filter(|c| c.waits_for(text)).collect();
        asking.iter().for_each(|conn| conn.cut.cancel());
        !asking.is_empty()
    }

    /// Drop the connections that were opened with `text`, such as a line's path. The others go
    /// on. False if there are none.
    pub async fn cut_opened(&self, text: &str) -> bool {
        let conns = self.state.conns.lock().await;
        let open = conns.iter().filter(|c| !c.cut.is_cancelled());
        let open: Vec<_> = open
            .filter(|c| has(&c.opened.lock().unwrap(), text))
            .collect();
        open.iter().for_each(|conn| conn.cut.cancel());
        !open.is_empty()
    }

    /// Whether the server has answered a request with `text`, and that's held back here.
    pub async fn holds_answer(&self, text: &str) -> bool {
        let conns = self.state.conns.lock().await;
        let mut held = conns
            .iter()
            .filter(|c| !c.cut.is_cancelled() && c.answer_held.load(Ordering::SeqCst));
        held.any(|conn| conn.waits_for(text))
    }

    /// Nothing gets through any more on the connections there are, and neither end is told, as
    /// when a device changes networks or its router starts anew. New ones work.
    pub fn forget_all(&self) {
        self.state.forgotten.send_modify(|times| *times += 1);
    }

    /// Refuse (close immediately) new connections while false.
    pub fn set_accepting(&self, on: bool) {
        self.state.accepting.store(on, Ordering::SeqCst);
    }

    /// Forward client→server but hold server→client bytes back while true; they're
    /// delivered, in order, once it's false again.
    pub fn set_holding_downstream(&self, on: bool) {
        self.state.holding_downstream.send_replace(on);
    }

    /// Likewise, but only what the gateway says: requests are answered, so an answer comes
    /// before what the server said over the gateway until then.
    pub fn hold_gateway(&self, on: bool) {
        self.state.holding_gateway.send_replace(on);
    }

    /// Hold back the answers to requests with `text` from here on, such as a method and path,
    /// until this is `None`. The gateway and other requests go on.
    pub fn hold_answers(&self, text: Option<&str>) {
        self.state
            .holding_answers
            .send_replace(text.map(str::to_owned));
    }

    /// Likewise the requests themselves: the server doesn't hear of them until then.
    pub fn hold_requests(&self, text: Option<&str>) {
        self.state
            .holding_requests
            .send_replace(text.map(str::to_owned));
    }

    /// Forward client→server but discard server→client bytes while true.
    pub fn set_blackhole_downstream(&self, on: bool) {
        self.state.blackhole_downstream.store(on, Ordering::SeqCst);
    }
}

async fn pipe(client: TcpStream, server: TcpStream, conn: Conn, st: Arc<State>) {
    let (mut cr, mut cw) = client.into_split();
    let (mut sr, mut sw) = server.into_split();
    let mut forgotten = st.forgotten.subscribe();
    // The last request on this connection is one whose answer waits.
    let answer_waits = AtomicBool::new(false);
    let is_gateway = AtomicBool::new(false);
    let up = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match cr.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            st.asked.lock().unwrap().extend(&buf[..n]);
            {
                let mut opened = conn.opened.lock().unwrap();
                if opened.is_empty() {
                    opened.extend(&buf[..n]);
                }
            }
            conn.unanswered.lock().unwrap().extend(&buf[..n]);
            let waits =
                (st.holding_answers.borrow().as_deref()).is_some_and(|text| has(&buf[..n], text));
            answer_waits.store(waits, Ordering::SeqCst);
            if has(&buf[..n], "Upgrade: websocket") {
                is_gateway.store(true, Ordering::SeqCst);
            }
            let mut held = st.holding_requests.subscribe();
            let goes = |text: &Option<String>| text.as_ref().is_none_or(|t| !has(&buf[..n], t));
            if held.wait_for(goes).await.is_err() {
                return;
            }
            if sw.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    };
    let down = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match sr.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            if st.blackhole_downstream.load(Ordering::SeqCst) {
                continue;
            }
            conn.answer_held.store(true, Ordering::SeqCst);
            let mut held = st.holding_downstream.subscribe();
            if held.wait_for(|on| !*on).await.is_err() {
                return;
            }
            if is_gateway.load(Ordering::SeqCst) {
                let mut held = st.holding_gateway.subscribe();
                if held.wait_for(|on| !*on).await.is_err() {
                    return;
                }
            }
            if answer_waits.load(Ordering::SeqCst) {
                let mut held = st.holding_answers.subscribe();
                if held.wait_for(Option::is_none).await.is_err() {
                    return;
                }
            }
            conn.answer_held.store(false, Ordering::SeqCst);
            conn.unanswered.lock().unwrap().clear();
            if cw.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = up => {}
        () = down => {}
        () = conn.cut.cancelled() => {}
        // Both ends stay open: they're never told.
        _ = forgotten.changed() => conn.cut.cancelled().await,
    }
}
