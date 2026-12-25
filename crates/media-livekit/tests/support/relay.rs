//! A long way to a server on this machine: a relay on loopback that holds back all it
//! carries, each way, for half of a round trip (tests/instant_join.rs). Unlike
//! [`super::netem`] it needs no helper container, holds back both ways, and can stand in
//! front of YAPP's own server too.
//!
//! [`tls`] stands at the far end of one, as the proxy in front of a real LiveKit does. What
//! this leaves out: jitter, and lost packets but for [`Udp::lose`].

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{ServerConfig, crypto};

/// Carries TCP from an address of its own, which it returns, to `to`. A new connection's
/// first byte waits a round trip more, as for the handshake that opens it.
pub async fn tcp(to: SocketAddr, round_trip: Duration) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            tokio::spawn(async move {
                tokio::time::sleep(round_trip).await;
                let Ok(far) = TcpStream::connect(to).await else {
                    return;
                };
                let _ = (near.set_nodelay(true), far.set_nodelay(true));
                let ((near_in, near_out), (far_in, far_out)) =
                    (near.into_split(), far.into_split());
                tokio::spawn(carry(near_in, far_out, round_trip / 2));
                carry(far_in, near_out, round_trip / 2).await;
            });
        }
    });
    at
}

async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    delay: Duration,
) {
    let (held, mut due) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    tokio::spawn(async move {
        while let Some((at, bytes)) = due.recv().await {
            tokio::time::sleep_until(at).await;
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = to.shutdown().await;
    });
    let mut buffer = vec![0; 64 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buffer).await {
        let _ = held.send((Instant::now() + delay, buffer[..n].to_vec()));
    }
}

/// A certificate authority of our own.
pub struct Authority {
    issuer: Issuer<'static, KeyPair>,
    /// What a client must trust (DER).
    pub root: Vec<u8>,
}

impl Authority {
    pub fn new() -> Authority {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let called = &mut params.distinguished_name;
        called.push(DnType::CommonName, "YAPP test CA");
        let root = params.self_signed(&key).unwrap().der().to_vec();
        let issuer = Issuer::new(params, key);
        Authority { issuer, root }
    }
}

/// Takes TLS off what comes to an address of its own, which it returns, on the way to `to`:
/// as `localhost`, with a certificate from `authority`.
pub async fn tls(to: SocketAddr, authority: &Authority) -> SocketAddr {
    let key = KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    leaf.distinguished_name
        .push(DnType::CommonName, "localhost");
    let leaf = leaf.signed_by(&key, &authority.issuer).unwrap();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
    #[allow(deprecated)] // As client-core's `tls::crypto_provider`.
    let provider = Arc::new(crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let _ = near.set_nodelay(true);
                let near = acceptor.accept(near).await;
                let far = TcpStream::connect(to).await;
                if let (Ok(mut near), Ok(mut far)) = (near, far) {
                    let _ = far.set_nodelay(true);
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                }
            });
        }
    });
    at
}

/// Carries UDP between an address and a server until it is dropped.
#[must_use = "it carries nothing more once this is dropped"]
pub struct Udp {
    tasks: JoinSet<()>,
    ways: Arc<Ways>,
}

/// What the ways through a [`Udp`] do to packets, and carried.
#[derive(Default)]
struct Ways {
    /// In a thousand packets from the server, how many are lost for whoever comes now.
    lost_of_1000: AtomicU32,
    /// Bytes to the server from those who lose none.
    from_the_sound: AtomicU64,
}

impl Udp {
    /// From now on whoever comes loses this share of what the server sends them. Those here
    /// already lose nothing, nor does anyone on the way to the server.
    pub fn lose(&self, share: f64) {
        let of_1000 = (share * 1_000.0).round() as u32;
        self.ways.lost_of_1000.store(of_1000, Ordering::Relaxed);
    }

    /// Bytes carried to the server so far from those who lose nothing.
    pub fn bytes_from_the_sound(&self) -> u64 {
        self.ways.from_the_sound.load(Ordering::Relaxed)
    }

    /// Stops carrying, and lets go of the address.
    pub async fn stop(mut self) {
        self.tasks.shutdown().await;
    }
}

/// Carries UDP from `at` to `to`, and what comes back to whoever it is for.
pub async fn udp(at: SocketAddr, to: SocketAddr, round_trip: Duration) -> Udp {
    let near = Arc::new(UdpSocket::bind(at).await.unwrap());
    let mut tasks = JoinSet::new();
    let ways = Arc::new(Ways::default());
    tasks.spawn(carry_packets(near, to, round_trip / 2, ways.clone()));
    Udp { tasks, ways }
}

async fn carry_packets(near: Arc<UdpSocket>, to: SocketAddr, delay: Duration, ways: Arc<Ways>) {
    // Ends with this one.
    let mut each = JoinSet::new();
    let mut people: HashMap<SocketAddr, Person> = HashMap::new();
    let mut buffer = vec![0; 2048];
    loop {
        // An error here is the answer to an earlier packet nobody wanted: carry on.
        let Ok((n, from)) = near.recv_from(&mut buffer).await else {
            continue;
        };
        let person = match people.entry(from) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                let far = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                far.connect(to).await.unwrap();
                let (held, due) = mpsc::unbounded_channel();
                let lost_of_1000 = ways.lost_of_1000.load(Ordering::Relaxed);
                each.spawn(out(far.clone(), None, due));
                each.spawn(back(far, near.clone(), from, delay, lost_of_1000));
                new.insert(Person {
                    held,
                    sound: lost_of_1000 == 0,
                })
            }
        };
        if person.sound {
            ways.from_the_sound.fetch_add(n as u64, Ordering::Relaxed);
        }
        let _ = person
            .held
            .send((Instant::now() + delay, buffer[..n].to_vec()));
    }
}

/// Someone a [`Udp`] carries for.
struct Person {
    /// Their packets on the way to the server.
    held: mpsc::UnboundedSender<(Instant, Vec<u8>)>,
    /// They lose nothing.
    sound: bool,
}

/// Sends each packet once it is due: to `to`, or to whom `socket` is connected.
async fn out(
    socket: Arc<UdpSocket>,
    to: Option<SocketAddr>,
    mut due: mpsc::UnboundedReceiver<(Instant, Vec<u8>)>,
) {
    while let Some((at, bytes)) = due.recv().await {
        tokio::time::sleep_until(at).await;
        let _ = match to {
            Some(to) => socket.send_to(&bytes, to).await,
            None => socket.send(&bytes).await,
        };
    }
}

async fn back(
    far: Arc<UdpSocket>,
    near: Arc<UdpSocket>,
    to: SocketAddr,
    delay: Duration,
    lost_of_1000: u32,
) {
    let (held, due) = mpsc::unbounded_channel();
    // Ends with this one.
    let mut sending = JoinSet::new();
    sending.spawn(out(near, Some(to), due));
    let mut buffer = vec![0; 2048];
    loop {
        if let Ok(n) = far.recv(&mut buffer).await
            && fastrand::u32(0..1_000) >= lost_of_1000
        {
            let _ = held.send((Instant::now() + delay, buffer[..n].to_vec()));
        }
    }
}
