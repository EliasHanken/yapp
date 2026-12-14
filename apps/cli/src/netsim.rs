//! `yapp-cli dev netsim`: a loopback TCP proxy that makes the network worse on purpose
//! (delay, jitter, a bandwidth cap, going offline, cut connections, lost replies), for
//! trying the apps against a bad connection. HTTP and the gateway WebSocket share the
//! server origin, so pointing a client's server address at the proxy covers both.
//! Development only: it is not part of any app.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// How bad the network is. Changes apply to data sent from then on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// Added round-trip time: half is added in each direction.
    pub rtt_ms: u64,
    /// Up to this much extra delay per chunk, per direction, at random.
    pub jitter_ms: u64,
    /// Bandwidth cap per direction and connection, in kilobits per second.
    pub kbps: Option<u64>,
    /// Refuse new connections; going offline also cuts the open ones.
    pub offline: bool,
    /// Drop everything the server sends (requests arrive; replies never do).
    pub lose_replies: bool,
}

impl Conditions {
    pub const SLOW: Conditions = Conditions {
        rtt_ms: 400,
        jitter_ms: 150,
        kbps: Some(512),
        offline: false,
        lose_replies: false,
    };
    pub const AWFUL: Conditions = Conditions {
        rtt_ms: 1200,
        jitter_ms: 600,
        kbps: Some(64),
        offline: false,
        lose_replies: false,
    };
}

impl std::fmt::Display for Conditions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.offline {
            return f.write_str("OFFLINE");
        }
        write!(f, "rtt +{} ms, jitter {} ms, ", self.rtt_ms, self.jitter_ms)?;
        match self.kbps {
            Some(k) => write!(f, "{k} kbit/s")?,
            None => f.write_str("no bandwidth cap")?,
        }
        if self.lose_replies {
            f.write_str(", LOSING REPLIES")?;
        }
        Ok(())
    }
}

pub struct NetSim {
    addr: SocketAddr,
    state: Arc<State>,
}

struct State {
    conditions: Mutex<Conditions>,
    /// Bumped to cut every open connection.
    cut: watch::Sender<u64>,
}

impl State {
    fn conditions(&self) -> Conditions {
        *self.conditions.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl NetSim {
    pub async fn start(
        listen: SocketAddr,
        upstream: SocketAddr,
        conditions: Conditions,
    ) -> std::io::Result<NetSim> {
        let listener = TcpListener::bind(listen).await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(State {
            conditions: Mutex::new(conditions),
            cut: watch::channel(0).0,
        });
        let st = state.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                if st.conditions().offline {
                    continue; // dropped: the client sees the connection close
                }
                tokio::spawn(relay(client, upstream, st.clone()));
            }
        });
        Ok(NetSim { addr, state })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn conditions(&self) -> Conditions {
        self.state.conditions()
    }

    pub fn set(&self, c: Conditions) {
        let was_offline = std::mem::replace(
            &mut *self
                .state
                .conditions
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            c,
        )
        .offline;
        if c.offline && !was_offline {
            self.cut();
        }
    }

    /// Close every open connection now, as a network drop would.
    pub fn cut(&self) {
        self.state.cut.send_modify(|n| *n += 1);
    }
}

async fn relay(client: TcpStream, upstream: SocketAddr, state: Arc<State>) {
    let Ok(server) = TcpStream::connect(upstream).await else {
        return;
    };
    let _ = client.set_nodelay(true);
    let _ = server.set_nodelay(true);
    let (client_r, client_w) = client.into_split();
    let (server_r, server_w) = server.into_split();
    let up = pipe(client_r, server_w, state.clone(), false);
    let down = pipe(server_r, client_w, state.clone(), true);
    let mut cut = state.cut.subscribe();
    tokio::select! {
        _ = async { tokio::join!(up, down) } => {}
        _ = cut.changed() => {} // dropping both pipes closes both sockets
    }
}

/// Copy one direction, delaying each chunk by half the RTT plus jitter while keeping
/// order, then pacing it to the bandwidth cap.
async fn pipe(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, state: Arc<State>, replies: bool) {
    let (tx, mut rx) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let reader = {
        let state = state.clone();
        async move {
            let mut buf = vec![0u8; 16 * 1024];
            let mut last = Instant::now();
            let mut rng = Jitter::seeded();
            loop {
                let n = match from.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let c = state.conditions();
                let delay = c.rtt_ms / 2 + rng.below(c.jitter_ms);
                last = last.max(Instant::now() + Duration::from_millis(delay));
                if tx.send((last, buf[..n].to_vec())).is_err() {
                    break;
                }
            }
            // Dropping `tx` lets the writer finish what is queued, then close.
        }
    };
    let writer = async move {
        while let Some((due, bytes)) = rx.recv().await {
            tokio::time::sleep_until(due).await;
            let c = state.conditions();
            if replies && c.lose_replies {
                continue;
            }
            if to.write_all(&bytes).await.is_err() {
                return;
            }
            if let Some(kbps) = c.kbps.filter(|k| *k > 0) {
                let secs = (bytes.len() * 8) as f64 / (kbps * 1000) as f64;
                tokio::time::sleep(Duration::from_secs_f64(secs)).await;
            }
        }
        let _ = to.shutdown().await;
    };
    tokio::join!(reader, writer);
}

/// Cheap randomness for jitter (xorshift); not for anything that matters.
struct Jitter(u64);

impl Jitter {
    fn seeded() -> Jitter {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() as u64);
        Jitter(nanos | 1)
    }

    fn below(&mut self, max: u64) -> u64 {
        if max == 0 {
            return 0;
        }
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % (max + 1)
    }
}

/// What a line typed at the netsim prompt asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Set(Conditions),
    Cut,
    Help,
    Quit,
}

pub const HELP: &str = "  o            toggle offline (refuse and cut connections)
  x            cut open connections once (clients reconnect)
  r            toggle losing replies (requests arrive, answers vanish)
  fast | slow | awful   presets (slow: +400 ms, ±150, 512 kbit/s; awful: +1200 ms, ±600, 64 kbit/s)
  rtt N | jitter N      milliseconds
  kbps N | kbps off     bandwidth cap
  q            quit";

/// Parse one prompt line against the current conditions.
pub fn parse_command(line: &str, now: Conditions) -> Result<Command, String> {
    let mut words = line.split_whitespace();
    let (Some(cmd), arg) = (words.next(), words.next()) else {
        return Ok(Command::Help);
    };
    let number = |what: &str| -> Result<u64, String> {
        arg.and_then(|a| a.parse().ok())
            .ok_or_else(|| format!("`{what}` needs a number, e.g. `{what} 300`"))
    };
    let mut c = now;
    match cmd {
        "o" | "offline" => c.offline = !c.offline,
        "r" | "replies" => c.lose_replies = !c.lose_replies,
        "x" | "cut" => return Ok(Command::Cut),
        "fast" => c = Conditions::default(),
        "slow" => c = Conditions::SLOW,
        "awful" => c = Conditions::AWFUL,
        "rtt" => c.rtt_ms = number("rtt")?,
        "jitter" => c.jitter_ms = number("jitter")?,
        "kbps" if arg == Some("off") => c.kbps = None,
        "kbps" => c.kbps = Some(number("kbps")?),
        "q" | "quit" | "exit" => return Ok(Command::Quit),
        "?" | "h" | "help" => return Ok(Command::Help),
        other => return Err(format!("unknown command `{other}`; `?` for help")),
    }
    Ok(Command::Set(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upstream that echoes every byte back.
    async fn echo_server() -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        addr
    }

    async fn sim(c: Conditions) -> NetSim {
        NetSim::start("127.0.0.1:0".parse().unwrap(), echo_server().await, c)
            .await
            .unwrap()
    }

    /// Send `ping` and wait up to `wait` for the echo; `None` if the connection closed
    /// or nothing came back in time.
    async fn ping(s: &mut TcpStream, wait: Duration) -> Option<Duration> {
        let start = Instant::now();
        s.write_all(b"ping").await.ok()?;
        let mut buf = [0u8; 4];
        match tokio::time::timeout(wait, s.read_exact(&mut buf)).await {
            Ok(Ok(_)) => Some(start.elapsed()),
            _ => None,
        }
    }

    /// Long enough that a busy CI runner's pause can't pass for a lost reply. Only a
    /// test that fails waits this long.
    const ARRIVES: Duration = Duration::from_secs(10);

    /// The quickest of a few round trips: one sample can catch the runner mid-pause
    /// (2.5 s once on Windows), the fastest of three shows what the simulator adds.
    async fn fastest(s: &mut TcpStream) -> Duration {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            best = best.min(ping(s, ARRIVES).await.expect("a reply"));
        }
        best
    }

    #[tokio::test]
    async fn round_trips_take_the_added_rtt() {
        let net = sim(Conditions {
            rtt_ms: 200,
            ..Conditions::default()
        })
        .await;
        let mut s = TcpStream::connect(net.addr()).await.unwrap();
        let rtt = fastest(&mut s).await;
        assert!(
            rtt >= Duration::from_millis(200) && rtt < Duration::from_millis(600),
            "{rtt:?}"
        );
        net.set(Conditions::default());
        let rtt = fastest(&mut s).await;
        assert!(rtt < Duration::from_millis(100), "back to fast: {rtt:?}");
    }

    #[tokio::test]
    async fn going_offline_cuts_open_connections_and_refuses_new_ones() {
        let net = sim(Conditions::default()).await;
        let mut open = TcpStream::connect(net.addr()).await.unwrap();
        assert!(ping(&mut open, ARRIVES).await.is_some());

        net.set(Conditions {
            offline: true,
            ..Conditions::default()
        });
        assert!(ping(&mut open, Duration::from_millis(300)).await.is_none());
        let mut late = TcpStream::connect(net.addr()).await.unwrap();
        assert!(ping(&mut late, Duration::from_millis(300)).await.is_none());

        net.set(Conditions::default());
        let mut back = TcpStream::connect(net.addr()).await.unwrap();
        assert!(ping(&mut back, ARRIVES).await.is_some());
    }

    #[tokio::test]
    async fn lost_replies_never_arrive_but_the_connection_stays_open() {
        let net = sim(Conditions {
            lose_replies: true,
            ..Conditions::default()
        })
        .await;
        let mut s = TcpStream::connect(net.addr()).await.unwrap();
        assert!(ping(&mut s, Duration::from_millis(300)).await.is_none());
        net.set(Conditions::default());
        assert!(ping(&mut s, ARRIVES).await.is_some());
    }

    #[test]
    fn prompt_commands_change_the_conditions() {
        let now = Conditions::default();
        assert_eq!(
            parse_command("slow", now),
            Ok(Command::Set(Conditions::SLOW))
        );
        let Ok(Command::Set(c)) = parse_command("rtt 250", now) else {
            panic!()
        };
        assert_eq!(c.rtt_ms, 250);
        let Ok(Command::Set(c)) = parse_command("o", now) else {
            panic!()
        };
        assert!(c.offline);
        let Ok(Command::Set(c)) = parse_command("kbps off", Conditions::SLOW) else {
            panic!()
        };
        assert_eq!(c.kbps, None);
        assert!(parse_command("rtt fast", now).is_err());
        assert!(parse_command("teleport", now).is_err());
        assert_eq!(parse_command("x", now), Ok(Command::Cut));
    }
}
