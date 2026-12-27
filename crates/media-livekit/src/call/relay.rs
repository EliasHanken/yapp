//! What the tests put between a call and the media server's signalling, to lose or hold back
//! what it answers, have what the call says come late, or read which size of a picture it
//! asks for. Sound and video don't pass here.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use yapp_domain::ChannelId;

use super::reconnect_tests::{livekit, pass};

/// How a message from the server begins that answers an offer: field 2 of LiveKit's
/// `SignalResponse`.
const ANSWER: u8 = 0x12;

/// And one that says that a track was announced: field 6.
const ANNOUNCED: u8 = 0x32;

/// How a message from the call begins that says how a track is wanted: field 7 of LiveKit's
/// `SignalRequest`, an `UpdateTrackSettings`.
const TRACK_SETTING: u8 = 0x3a;

/// How late a message from the call is that comes late.
const LATE: Duration = Duration::from_millis(300);

/// Between a call and the server's signalling, a WebSocket without TLS.
pub(super) struct Relay {
    pub(super) url: String,
    answers: Arc<Answers>,
    /// One message in so many from the call is [`LATE`]; none if 0.
    late: Arc<AtomicU64>,
    /// The width and height of every picture asked for, but for those asked to pause.
    sizes: Arc<Mutex<Vec<(u32, u32)>>>,
    /// Counts the times all connections were cut.
    cuts: watch::Sender<u64>,
    /// New connections wait for as long as this holds.
    shut: watch::Sender<bool>,
}

struct Answers {
    /// The next one isn't passed on.
    lose: AtomicBool,
    /// None is passed on for as long as this holds; everything else is.
    held: watch::Sender<bool>,
    /// How many of those that say that a track was announced are passed on, and how many
    /// came. More wait.
    announced: watch::Sender<usize>,
    announced_so_far: AtomicUsize,
}

impl Default for Answers {
    fn default() -> Self {
        Answers {
            lose: AtomicBool::new(false),
            held: watch::Sender::new(false),
            announced: watch::Sender::new(usize::MAX),
            announced_so_far: AtomicUsize::new(0),
        }
    }
}

impl Relay {
    /// To the LiveKit under test, if there is one.
    pub(super) async fn start() -> Option<Relay> {
        let there = livekit()?;
        let server = pass(&there, ChannelId::new(), &[]).url;
        let server = server.trim_start_matches("ws://").to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let answers = Arc::<Answers>::default();
        let late = Arc::<AtomicU64>::default();
        let sizes = Arc::<Mutex<Vec<_>>>::default();
        let cuts = watch::Sender::new(0);
        let shut = watch::Sender::new(false);
        let all = relay(
            listener,
            server,
            answers.clone(),
            late.clone(),
            sizes.clone(),
            cuts.clone(),
            shut.subscribe(),
        );
        yapp_client_core::spawning::spawn(all);
        Some(Relay {
            url,
            answers,
            late,
            sizes,
            cuts,
            shut,
        })
    }

    /// The width and height of every picture asked for so far, in the order the asks came.
    /// One asked to pause isn't among them, nor one asked for by its layer.
    pub(super) fn sizes(&self) -> Vec<(u32, u32)> {
        self.sizes.lock().unwrap().clone()
    }

    /// End every connection there is now. New ones are let through.
    pub(super) fn cut(&self) {
        self.cuts.send_modify(|cuts| *cuts += 1);
    }

    /// Have new connections wait until it's `shut` no more. Those there are go on.
    pub(super) fn shut(&self, shut: bool) {
        self.shut.send_replace(shut);
    }

    /// Have the connection take nothing new from the next offer on.
    pub(super) fn jam(&self) {
        self.answers.lose.store(true, Ordering::SeqCst);
    }

    /// Have the connection take nothing new until it's `held` no more: a slow server.
    pub(super) fn hold(&self, held: bool) {
        self.answers.held.send_replace(held);
    }

    /// From now on the call doesn't learn that a track it announced was, but for so `many`:
    /// nothing of the others is sent yet, and what else it does goes on.
    pub(super) fn hold_announced(&self, many: usize) {
        self.answers.announced_so_far.store(0, Ordering::SeqCst);
        self.answers.announced.send_replace(many);
    }

    /// So `many` of them may go on by now.
    pub(super) fn let_announced(&self, many: usize) {
        self.answers.announced.send_replace(many);
    }

    /// From now on one message in `one_in` from the call comes late, and those behind it
    /// wait, as when a packet is lost and sent again. Sound doesn't go through here, so it
    /// overtakes them.
    pub(super) fn slow_down(&self, one_in: u64) {
        self.late.store(one_in, Ordering::SeqCst);
    }
}

async fn relay(
    listener: TcpListener,
    server: String,
    answers: Arc<Answers>,
    late: Arc<AtomicU64>,
    sizes: Arc<Mutex<Vec<(u32, u32)>>>,
    cuts: watch::Sender<u64>,
    mut shut: watch::Receiver<bool>,
) {
    while let Ok((call, _)) = listener.accept().await {
        let _ = shut.wait_for(|shut| !shut).await;
        let server = TcpStream::connect(&server).await.unwrap();
        let (from_call, to_call) = call.into_split();
        let (from_server, to_server) = server.into_split();
        let answers = answers.clone();
        let (late, sizes) = (late.clone(), sizes.clone());
        let (mut cut, mut cut_too) = (cuts.subscribe(), cuts.subscribe());
        yapp_client_core::spawning::spawn(async move {
            tokio::select! {
                _ = say(from_call, to_server, &late, &sizes) => {}
                _ = cut.changed() => {}
            }
        });
        yapp_client_core::spawning::spawn(async move {
            tokio::select! {
                _ = pass_on(from_server, to_call, &answers) => {}
                _ = cut_too.changed() => {}
            }
        });
    }
}

/// What the call says, now and then late.
async fn say(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    late: &AtomicU64,
    sizes: &Mutex<Vec<(u32, u32)>>,
) -> std::io::Result<()> {
    // As much as one packet holds.
    let mut some = [0; 1_400];
    // A row of numbers with no pattern that matters here, the same every run.
    let mut seed = 23_u64;
    let mut said = Said::default();
    loop {
        let n = from.read(&mut some).await?;
        if n == 0 {
            return Ok(());
        }
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let one_in = late.load(Ordering::SeqCst);
        if one_in > 0 && (seed >> 33).is_multiple_of(one_in) {
            tokio::time::sleep(LATE).await;
        }
        for message in said.messages(&some[..n]) {
            if message.first() == Some(&TRACK_SETTING) {
                sizes.lock().unwrap().extend(size_wanted(&message));
            }
        }
        to.write_all(&some[..n]).await?;
    }
}

/// What the call said that isn't a whole message yet.
#[derive(Default)]
struct Said {
    rest: Vec<u8>,
    /// The request that opens the WebSocket is behind us.
    open: bool,
}

impl Said {
    /// The messages that are whole with `more`. A client masks its own.
    fn messages(&mut self, more: &[u8]) -> Vec<Vec<u8>> {
        self.rest.extend(more);
        if !self.open {
            let Some(end) = self.rest.windows(4).position(|four| four == b"\r\n\r\n") else {
                return Vec::new();
            };
            self.rest.drain(..end + 4);
            self.open = true;
        }
        std::iter::from_fn(|| self.message()).collect()
    }

    fn message(&mut self) -> Option<Vec<u8>> {
        let (long, short) = (self.rest.get(2..)?, self.rest[1] & 0x7f);
        let (length, head) = match short {
            126 => (u64::from(u16::from_be_bytes(*long.first_chunk()?)), 4),
            127 => (u64::from_be_bytes(*long.first_chunk()?), 10),
            _ => (u64::from(short), 2),
        };
        let end = head + 4 + usize::try_from(length).unwrap();
        let mask: [u8; 4] = *self.rest.get(head..end)?.first_chunk()?;
        let masked = self.rest.drain(..end).skip(head + 4);
        Some(
            masked
                .zip(mask.iter().cycle())
                .map(|(b, m)| b ^ m)
                .collect(),
        )
    }
}

/// The size a [`TRACK_SETTING`] asks for, if it says one and doesn't ask to pause.
fn size_wanted(message: &[u8]) -> Option<(u32, u32)> {
    let mut rest = &message[1..];
    number(&mut rest)?; // How long it is: to the end.
    let (mut paused, mut width, mut height) = (false, 0, 0);
    while !rest.is_empty() {
        let (field, value) = match number(&mut rest)? {
            key if key & 7 == 0 => (key >> 3, number(&mut rest)?),
            _ => {
                let length = usize::try_from(number(&mut rest)?).ok()?;
                rest = rest.get(length..)?;
                continue;
            }
        };
        match field {
            3 => paused = value != 0,
            5 => width = u32::try_from(value).ok()?,
            6 => height = u32::try_from(value).ok()?,
            _ => {}
        }
    }
    (!paused && width > 0).then_some((width, height))
}

/// The number `rest` begins with, as protobuf writes them, taken off it.
fn number(rest: &mut &[u8]) -> Option<u64> {
    let end = rest.iter().position(|byte| byte & 0x80 == 0)?;
    let (number, after) = rest.split_at(end + 1);
    *rest = after;
    let sevens = number.iter().rev();
    Some(sevens.fold(0, |all, byte| all << 7 | u64::from(byte & 0x7f)))
}

/// Frame by frame, after the handshake's reply; the server's aren't masked.
async fn pass_on(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    answers: &Answers,
) -> std::io::Result<()> {
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        reply.push(from.read_u8().await?);
    }
    to.write_all(&reply).await?;
    if !reply.starts_with(b"HTTP/1.1 101") {
        tokio::io::copy(&mut from, &mut to).await?;
        return Ok(());
    }
    let to = Arc::new(tokio::sync::Mutex::new(to));
    loop {
        let mut frame = vec![from.read_u8().await?, from.read_u8().await?];
        let more = match frame[1] {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let mut long = [0; 8];
        from.read_exact(&mut long[8 - more..]).await?;
        frame.extend(&long[8 - more..]);
        let length = match more {
            0 => usize::from(frame[1]),
            _ => u64::from_be_bytes(long) as usize,
        };
        let mut message = vec![0; length];
        from.read_exact(&mut message).await?;
        let kind = message.first().copied();
        let is_answer = kind == Some(ANSWER);
        frame.extend(message);
        if is_answer && answers.lose.swap(false, Ordering::SeqCst) {
            continue;
        }
        let mut announced = answers.announced.subscribe();
        if kind == Some(ANNOUNCED) {
            let before = answers.announced_so_far.fetch_add(1, Ordering::SeqCst);
            let to = to.clone();
            if *announced.borrow() <= before {
                yapp_client_core::spawning::spawn(async move {
                    let _ = announced.wait_for(|many| before < *many).await;
                    to.lock().await.write_all(&frame).await
                });
                continue;
            }
        }
        let mut held = answers.held.subscribe();
        if is_answer && *held.borrow() {
            let to = to.clone();
            yapp_client_core::spawning::spawn(async move {
                let _ = held.wait_for(|held| !held).await;
                to.lock().await.write_all(&frame).await
            });
            continue;
        }
        to.lock().await.write_all(&frame).await?;
    }
}
