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
    /// While set, answers to requests with this text wait, and nothing else does.
    holding_answers: tokio::sync::watch::Sender<Option<String>>,
    accepting: AtomicBool,
    /// How often the connections there were have been forgotten.
    forgotten: tokio::sync::watch::Sender<u64>,
    conns: Mutex<Vec<CancellationToken>>,
    /// All that clients sent.
    asked: std::sync::Mutex<Vec<u8>>,
}

impl FaultProxy {
    pub async fn start(upstream: SocketAddr) -> FaultProxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State {
            blackhole_downstream: AtomicBool::new(false),
            holding_downstream: tokio::sync::watch::Sender::new(false),
            holding_answers: tokio::sync::watch::Sender::new(None),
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
                let token = CancellationToken::new();
                {
                    // Cut while it was connecting upstream (refused, then `cut_all`
                    // drained the list before it was in): it's cut too. Checked under
                    // the lock `cut_all` drains with, so it's either drained or sees it.
                    let mut conns = st.conns.lock().await;
                    if !st.accepting.load(Ordering::SeqCst) {
                        continue;
                    }
                    conns.push(token.clone());
                }
                let st2 = st.clone();
                tokio::spawn(async move { pipe(client, server, token, st2).await });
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

    /// Drop every open connection.
    pub async fn cut_all(&self) {
        for t in self.state.conns.lock().await.drain(..) {
            t.cancel();
        }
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

    /// Hold back the answers to requests with `text` from here on, such as a method and path,
    /// until this is `None`. The gateway and other requests go on.
    pub fn hold_answers(&self, text: Option<&str>) {
        self.state
            .holding_answers
            .send_replace(text.map(str::to_owned));
    }

    /// Forward client→server but discard server→client bytes while true.
    pub fn set_blackhole_downstream(&self, on: bool) {
        self.state.blackhole_downstream.store(on, Ordering::SeqCst);
    }
}

async fn pipe(client: TcpStream, server: TcpStream, token: CancellationToken, st: Arc<State>) {
    let (mut cr, mut cw) = client.into_split();
    let (mut sr, mut sw) = server.into_split();
    let mut forgotten = st.forgotten.subscribe();
    // The last request on this connection is one whose answer waits.
    let answer_waits = AtomicBool::new(false);
    let up = async {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match cr.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            st.asked.lock().unwrap().extend(&buf[..n]);
            let waits = (st.holding_answers.borrow().as_deref())
                .is_some_and(|text| buf[..n].windows(text.len()).any(|w| w == text.as_bytes()));
            answer_waits.store(waits, Ordering::SeqCst);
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
            let mut held = st.holding_downstream.subscribe();
            if held.wait_for(|on| !*on).await.is_err() {
                return;
            }
            if answer_waits.load(Ordering::SeqCst) {
                let mut held = st.holding_answers.subscribe();
                if held.wait_for(Option::is_none).await.is_err() {
                    return;
                }
            }
            if cw.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = up => {}
        () = down => {}
        () = token.cancelled() => {}
        // Both ends stay open: they're never told.
        _ = forgotten.changed() => token.cancelled().await,
    }
}
