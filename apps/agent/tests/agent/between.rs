//! Somebody between the agent and its server, who writes down what's sent and can put other words in its
//! place.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use yapp_agent::config::Config;

use crate::worker::Work;

/// What was sent to the server: over which connection, and what.
pub type Sent = Arc<Mutex<Vec<(usize, Vec<u8>)>>>;

/// Text that's put in the place of another, which is as long.
pub type Swaps = (&'static str, &'static str);

/// Passes on what goes between the agent and the server.
pub struct Between {
    at: SocketAddr,
    sent: Sent,
    pub swaps: watch::Sender<Swaps>,
    shut: watch::Sender<bool>,
}

impl Between {
    async fn new(server: SocketAddr, swaps: Swaps) -> Between {
        let swaps = watch::Sender::new(swaps);
        let swapped = swaps.subscribe();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let (sent, shut) = (Sent::default(), watch::Sender::new(false));
        let (keeps, shuts) = (Arc::clone(&sent), shut.clone());
        tokio::spawn(async move {
            for n in 0.. {
                let Ok((agent, _)) = listener.accept().await else {
                    return;
                };
                let mut is_shut = shuts.subscribe();
                if *is_shut.borrow_and_update() {
                    continue;
                }
                let Ok(server) = TcpStream::connect(server).await else {
                    continue;
                };
                let (from_agent, to_agent) = agent.into_split();
                let (from_server, to_server) = server.into_split();
                let (keeps, swapped) = (Arc::clone(&keeps), swapped.clone());
                tokio::spawn(async move {
                    tokio::select! {
                        () = passes_on(from_agent, to_server, &swapped, Some((n, keeps))) => {}
                        () = passes_on(from_server, to_agent, &swapped, None) => {}
                        _ = is_shut.changed() => {}
                    }
                });
            }
        });
        Between {
            at,
            sent,
            swaps,
            shut,
        }
    }

    /// The server can't be reached, or can be again.
    pub fn is_shut(&self, shut: bool) {
        self.shut.send_replace(shut);
    }

    pub fn sent(&self) -> Vec<(usize, String)> {
        let sent = self.sent.lock().unwrap();
        let text = |(n, bytes): &(usize, Vec<u8>)| (*n, String::from_utf8_lossy(bytes).into());
        sent.iter().map(text).collect()
    }

    /// How many parts of what was sent have `text` in them.
    pub fn sent_with(&self, text: &str) -> usize {
        let sent = self.sent();
        sent.iter().filter(|(_, part)| part.contains(text)).count()
    }
}

async fn passes_on(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    swaps: &watch::Receiver<Swaps>,
    keeps: Option<(usize, Sent)>,
) {
    let mut part = vec![0; 64 * 1024];
    while let Ok(n @ 1..) = from.read(&mut part).await {
        if let Some((by, sent)) = &keeps {
            sent.lock().unwrap().push((*by, part[..n].to_vec()));
        }
        let mut passes = part[..n].to_vec();
        let (is, becomes) = *swaps.borrow();
        assert_eq!(is.len(), becomes.len());
        for at in 0..n {
            if passes[at..].starts_with(is.as_bytes()) {
                passes[at..at + is.len()].copy_from_slice(becomes.as_bytes());
            }
        }
        if to.write_all(&passes).await.is_err() {
            return;
        }
    }
}

/// From here on the agent of `work` reaches its server only that way.
pub async fn listens_in(work: &mut Work, swaps: Swaps) -> Between {
    let between = Between::new(work.env.address(), swaps).await;
    work.cut_off();
    let mut config = Config::read(&work.own).unwrap();
    config.server = format!("http://{}", between.at).parse().unwrap();
    config.keep(&work.own).unwrap();
    work.start().await;
    between
}
