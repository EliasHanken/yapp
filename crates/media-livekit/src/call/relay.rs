//! What the tests put between a call and the media server's signalling, to lose or hold back
//! what it answers, have what the call says come late or not at all, or read which size of a
//! picture it asks for and which layers the server says are wanted. Sound and video don't pass here.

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

/// And one that says which layers of a picture the call sends are wanted: field 14, a
/// `SubscribedQualityUpdate`.
const LAYERS: u8 = 0x72;

/// How a message from the call begins that says how a track is wanted: field 7 of LiveKit's
/// `SignalRequest`, an `UpdateTrackSettings`.
const TRACK_SETTING: u8 = 0x3a;

/// And one that announces a track: field 4, an `AddTrackRequest`.
const ANNOUNCES: u8 = 0x22;

/// What a track the media server never heard of is called, as far as the call knows.
const UNHEARD_OF: &str = "TR_never_announced";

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
    /// The layers somebody wants, each time the server said so.
    layers: Arc<Mutex<Vec<Vec<u64>>>>,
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
    /// The next track the call announces isn't told to the server, and the call hears that it
    /// was.
    never_announced: AtomicBool,
}

impl Default for Answers {
    fn default() -> Self {
        Answers {
            lose: AtomicBool::new(false),
            held: watch::Sender::new(false),
            announced: watch::Sender::new(usize::MAX),
            announced_so_far: AtomicUsize::new(0),
            never_announced: AtomicBool::new(false),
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
        let layers = Arc::<Mutex<Vec<_>>>::default();
        let cuts = watch::Sender::new(0);
        let shut = watch::Sender::new(false);
        let all = relay(
            listener,
            server,
            answers.clone(),
            late.clone(),
            sizes.clone(),
            layers.clone(),
            cuts.clone(),
            shut.subscribe(),
        );
        yapp_client_core::spawning::spawn(all);
        Some(Relay {
            url,
            answers,
            late,
            sizes,
            layers,
            cuts,
            shut,
        })
    }

    /// The width and height of every picture asked for so far, in the order the asks came.
    /// One asked to pause isn't among them, nor one asked for by its layer.
    pub(super) fn sizes(&self) -> Vec<(u32, u32)> {
        self.sizes.lock().unwrap().clone()
    }

    /// Which layers of what a call sends somebody wants, each time the server told it, 0 the
    /// smallest: LiveKit's own word for what it holds of those who watch.
    pub(super) fn layers(&self) -> Vec<Vec<u64>> {
        self.layers.lock().unwrap().clone()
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

    /// How many the server said were announced since they were last held, let through or not.
    pub(super) fn announced_so_far(&self) -> usize {
        self.answers.announced_so_far.load(Ordering::SeqCst)
    }

    /// The next track the call announces is one the server never hears of, and the call takes
    /// it for announced: it's sent all the same.
    pub(super) fn keep_the_next_to_yourself(&self) {
        self.answers.never_announced.store(true, Ordering::SeqCst);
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
    layers: Arc<Mutex<Vec<Vec<u64>>>>,
    cuts: watch::Sender<u64>,
    mut shut: watch::Receiver<bool>,
) {
    while let Ok((call, _)) = listener.accept().await {
        let _ = shut.wait_for(|shut| !shut).await;
        let server = TcpStream::connect(&server).await.unwrap();
        let (from_call, to_call) = call.into_split();
        let (from_server, to_server) = server.into_split();
        let to_call = Arc::new(tokio::sync::Mutex::new(to_call));
        let (answers, answers_too) = (answers.clone(), answers.clone());
        let (late, sizes, answer) = (late.clone(), sizes.clone(), to_call.clone());
        let layers = layers.clone();
        let (mut cut, mut cut_too) = (cuts.subscribe(), cuts.subscribe());
        yapp_client_core::spawning::spawn(async move {
            tokio::select! {
                _ = say(from_call, to_server, &late, &sizes, &answers_too, &answer) => {}
                _ = cut.changed() => {}
            }
        });
        yapp_client_core::spawning::spawn(async move {
            tokio::select! {
                _ = pass_on(from_server, to_call, &answers, &layers) => {}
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
    answers: &Answers,
    to_call: &ToCall,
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
        for (whole, message) in said.messages(&some[..n]) {
            if message.first() == Some(&TRACK_SETTING) {
                sizes.lock().unwrap().extend(size_wanted(&message));
            }
            if message.first() == Some(&ANNOUNCES)
                && answers.never_announced.swap(false, Ordering::SeqCst)
            {
                let answer = as_if_announced(&message).unwrap();
                to_call.lock().await.write_all(&answer).await?;
                continue;
            }
            to.write_all(&whole).await?;
        }
    }
}

type ToCall = Arc<tokio::sync::Mutex<OwnedWriteHalf>>;

/// What the server would answer to an `AddTrackRequest` that it takes, as a frame.
fn as_if_announced(request: &[u8]) -> Option<Vec<u8>> {
    let mut rest = &request[1..];
    number(&mut rest)?; // How long it is: to the end.
    let mut track = text(1, UNHEARD_OF.as_bytes());
    let mut id = Vec::new();
    while !rest.is_empty() {
        let key = number(&mut rest)?;
        match (key >> 3, key & 7) {
            // Its kind, and whether it's muted: their fields in a `TrackInfo` too.
            (field, 0) => {
                let value = u8::try_from(number(&mut rest)?).ok();
                let field = match field {
                    3 => 2,
                    6 => 4,
                    8 => 9, // Where it's from.
                    _ => continue,
                };
                track.extend([field << 3, value?]);
            }
            (field, _) => {
                let length = usize::try_from(number(&mut rest)?).ok()?;
                let (value, after) = rest.split_at_checked(length)?;
                rest = after;
                match field {
                    1 => id = text(1, value),
                    2 => track.extend(text(3, value)),
                    _ => {}
                }
            }
        }
    }
    let answer = text(ANNOUNCED >> 3, &[id, text(2, &track)].concat());
    // One whole binary frame, unmasked, short enough for a length of one byte.
    let length = u8::try_from(answer.len()).ok().filter(|n| *n < 126)?;
    Some([vec![0x82, length], answer].concat())
}

/// `value` as protobuf writes what has a length, under 128 bytes, in `field`.
fn text(field: u8, value: &[u8]) -> Vec<u8> {
    let length = u8::try_from(value.len()).unwrap();
    assert!(length < 128, "too long for one byte");
    [&[field << 3 | 2, length], value].concat()
}

/// What the call said that isn't a whole message yet.
#[derive(Default)]
struct Said {
    rest: Vec<u8>,
    /// The request that opens the WebSocket is behind us.
    open: bool,
}

impl Said {
    /// What's whole with `more`, as it was sent, and what each message says. A client masks
    /// its own. The request that opens the WebSocket says nothing.
    fn messages(&mut self, more: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.rest.extend(more);
        let mut whole = Vec::new();
        if !self.open {
            let Some(end) = self.rest.windows(4).position(|four| four == b"\r\n\r\n") else {
                return whole;
            };
            whole.push((self.rest.drain(..end + 4).collect(), Vec::new()));
            self.open = true;
        }
        whole.extend(std::iter::from_fn(|| self.message()));
        whole
    }

    fn message(&mut self) -> Option<(Vec<u8>, Vec<u8>)> {
        let (long, short) = (self.rest.get(2..)?, self.rest[1] & 0x7f);
        let (length, head) = match short {
            126 => (u64::from(u16::from_be_bytes(*long.first_chunk()?)), 4),
            127 => (u64::from_be_bytes(*long.first_chunk()?), 10),
            _ => (u64::from(short), 2),
        };
        let end = head + 4 + usize::try_from(length).unwrap();
        let mask: [u8; 4] = *self.rest.get(head..end)?.first_chunk()?;
        let whole: Vec<u8> = self.rest.drain(..end).collect();
        let masked = whole[head + 4..].iter();
        let message = masked.zip(mask.iter().cycle()).map(|(b, m)| b ^ m);
        let message = message.collect();
        Some((whole, message))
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

/// The layers that a [`LAYERS`] message says somebody wants, of any codec.
fn layers_wanted(message: &[u8]) -> Option<Vec<u64>> {
    let mut rest = &message[1..];
    number(&mut rest)?; // How long it is: to the end.
    let mut wanted = Vec::new();
    for (field, _, codec) in parts(rest)? {
        // Field 2 has the same once more, without the codec.
        if field != 3 {
            continue;
        }
        for (_, _, layer) in parts(codec)?.into_iter().filter(|part| part.0 == 2) {
            let layer = parts(layer)?;
            // What is 0 isn't written.
            let is = |field| {
                layer
                    .iter()
                    .find(|part| part.0 == field)
                    .map_or(0, |part| part.1)
            };
            if is(2) != 0 {
                wanted.push(is(1));
            }
        }
    }
    Some(wanted)
}

/// The fields of a message: which one, its number, and what it holds if that says how long.
fn parts(mut rest: &[u8]) -> Option<Vec<(u64, u64, &[u8])>> {
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let (key, value) = (number(&mut rest)?, number(&mut rest)?);
        let mut held = &rest[..0];
        if key & 7 == 2 {
            (held, rest) = rest.split_at_checked(usize::try_from(value).ok()?)?;
        }
        parts.push((key >> 3, value, held));
    }
    Some(parts)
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
    to: ToCall,
    answers: &Answers,
    layers: &Mutex<Vec<Vec<u64>>>,
) -> std::io::Result<()> {
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        reply.push(from.read_u8().await?);
    }
    to.lock().await.write_all(&reply).await?;
    if !reply.starts_with(b"HTTP/1.1 101") {
        tokio::io::copy(&mut from, &mut *to.lock().await).await?;
        return Ok(());
    }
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
        if kind == Some(LAYERS) {
            layers.lock().unwrap().extend(layers_wanted(&message));
        }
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
