//! A game's own program at its tables (`games.program.v1`): the line is a WebSocket the bot
//! opens to `GET /v1/bot/games`. The words that go over it, and what it's told of people and
//! what not, are in [`yapp_protocol::game_program`].
//!
//! - **In.** The token goes in the `Authorization: Bearer` header, never in a word. The app
//!   needs the right `games`, and whoever runs the server must have named it in the game's note.
//!   Until both are so the server says `403`, and [`run`] asks again now and then: the game may
//!   be approved after the bot was added.
//! - **At its tables.** First comes [`Happens::There`] with every table the program is at. One
//!   it knew before and isn't in there is over, or somebody sits there alone and it comes later
//!   with a [`Happens::Here`] of its own. Then each change, in order. [`Happens::Away`] says
//!   that the line is gone, and the next `There` begins anew.
//! - **A dead line.** The server pings every five seconds. After [`Options::silent_for`]
//!   without a word or a ping it's gone, and the next one takes its place.
//! - **Both ways at once.** While something can't be sent yet, what comes is read on. If the
//!   program doesn't keep up with it, the line begins anew too: what it missed could have been
//!   anything. That one waits until the program has heard all there was: with every line there
//!   would be more of it. What's said while there's no line goes nowhere.
//! - **Not without end,** whatever the server is: what waits is counted, all its text too, also
//!   the tables of a line that isn't at them all yet.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::stream::SplitStream;
use futures_util::{Sink, SinkExt as _, Stream, StreamExt as _};
use serde_json::value::RawValue;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use yapp_domain::GameLabel;
use yapp_protocol::bot_gateway::close;
use yapp_protocol::game_program::ProgramHears;

pub use yapp_domain::{GamePlayerId, ProgramTableId};
pub use yapp_protocol::game_program::{ProgramPersonDto as Person, ProgramTo as To};

use crate::api::Client;
use crate::error::{Error, Result};
use crate::gateway::{Backoff, opening_request};

/// How [`run`] waits.
#[derive(Debug, Clone)]
pub struct Options {
    /// The first wait before connecting again.
    pub min_backoff: Duration,
    /// The longest wait: people sit at a table meanwhile.
    pub max_backoff: Duration,
    /// Between two tries while the server says that this app is no game's program: up to a
    /// quarter less or more, so that all a server's bots don't ask in the same moment.
    pub not_yet: Duration,
    /// How long nothing may come before the line counts as dead. Connecting may take as long,
    /// and hearing of all its tables after that.
    pub silent_for: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            min_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(15),
            not_yet: Duration::from_secs(60),
            silent_for: Duration::from_secs(12),
        }
    }
}

/// A table and who is there, whoever has been there the longest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtTable {
    pub table: ProgramTableId,
    /// The game's name, for a program of several.
    pub game: GameLabel,
    pub people: Vec<Person>,
}

/// What happens at the program's tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happens {
    /// The line is there, and the program is at these tables and no other.
    There(Vec<AtTable>),
    /// The line is gone.
    Away,
    /// Who is at a table changed, or it's a new one.
    Here(AtTable),
    /// Everybody left it, or it's not the program's any more.
    Gone(ProgramTableId),
    /// Somebody's page said `m`, which is JSON as the page wrote it.
    Said {
        table: ProgramTableId,
        seat: u8,
        m: String,
    },
    /// This player took their yes back: delete all there is about them, then say
    /// [`Says::Forgot`]. Until then it comes again with each new line.
    Forget(GamePlayerId),
}

/// What the program says. `m` is JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Says {
    /// Arrives, in order.
    Say {
        table: ProgramTableId,
        to: To,
        m: String,
    },
    /// To everybody there. Only the newest counts.
    Now {
        table: ProgramTableId,
        m: String,
    },
    Forgot(GamePlayerId),
}

impl Says {
    /// `None`: `m` isn't JSON.
    fn to_text(&self) -> Option<String> {
        use yapp_protocol::game_program::ProgramSays;
        let raw = |m: &str| RawValue::from_string(m.to_owned()).ok();
        let says = match self {
            Says::Say { table, to, m } => ProgramSays::Say {
                table: *table,
                to: *to,
                m: raw(m)?,
            },
            Says::Now { table, m } => ProgramSays::Now {
                table: *table,
                m: raw(m)?,
            },
            Says::Forgot(player) => ProgramSays::Forgot { player: *player },
        };
        serde_json::to_string(&says).ok()
    }
}

/// How much may wait for the program: words, and all their text.
const MOST_WAIT: usize = 10_000;
const MOST_WAITS_BYTES: usize = 4 << 20;
/// The longest message. The server's are a quarter of that.
const LONGEST: usize = 4 << 20;

/// How a line ended.
enum End {
    /// Try again. `good`: it had been at its tables.
    Retry {
        good: bool,
        why: String,
    },
    /// The server doesn't take it as a game's program, for now.
    NotYet,
    Fatal(Error),
}

fn retry(good: bool, why: impl Into<String>) -> End {
    let why = why.into();
    End::Retry { good, why }
}

/// Keep a line to the tables: tell `happens`, and say what comes from `says`. It ends when
/// nobody hears `happens` any more, or, with an error, when connecting again can't help: the
/// token is refused, or another connection took over.
pub async fn run(
    client: &Client,
    options: &Options,
    happens: mpsc::Sender<Happens>,
    mut says: mpsc::Receiver<Says>,
) -> Result<()> {
    let (wait, mut waiting) = mpsc::unbounded_channel();
    let waits = Waits {
        to: wait,
        count: AtomicUsize::new(0),
        bytes: AtomicUsize::new(0),
        none: Notify::new(),
    };
    let passes_on = async {
        while let Some((what, size)) = waiting.recv().await {
            if happens.send(what).await.is_err() {
                return;
            }
            waits.bytes.fetch_sub(size, Ordering::Relaxed);
            if waits.count.fetch_sub(1, Ordering::Relaxed) == 1 {
                waits.none.notify_one();
            }
        }
    };
    tokio::select! {
        () = passes_on => Ok(()),
        () = happens.closed() => Ok(()),
        e = stay(client, options, &waits, &mut says) => Err(e),
    }
}

/// What came and isn't with the program yet.
struct Waits {
    to: mpsc::UnboundedSender<(Happens, usize)>,
    count: AtomicUsize,
    bytes: AtomicUsize,
    /// Nothing waits any more, or did so a moment ago.
    none: Notify,
}

impl Waits {
    /// Whether there was room for it. It came as so many bytes.
    fn push(&self, what: Happens, size: usize) -> bool {
        let count = self.count.fetch_add(1, Ordering::Relaxed);
        let bytes = self.bytes.fetch_add(size, Ordering::Relaxed);
        // The program is gone, and `run` ends with it.
        let _ = self.to.send((what, size));
        count < MOST_WAIT && bytes < MOST_WAITS_BYTES
    }

    /// Returns once the program has all of it.
    async fn nothing(&self) {
        while self.count.load(Ordering::Relaxed) > 0 {
            self.none.notified().await;
        }
    }
}

async fn stay(
    client: &Client,
    options: &Options,
    waits: &Waits,
    says: &mut mpsc::Receiver<Says>,
) -> Error {
    let mut backoff = Backoff::new(options.min_backoff, options.max_backoff);
    loop {
        let (end, was_there) = line(client, options, waits, says).await;
        if was_there {
            waits.push(Happens::Away, 0);
        }
        let wait = match end {
            End::Fatal(e) => return e,
            End::NotYet => {
                tracing::info!("games: this app isn't a game's program here yet");
                options.not_yet.mul_f64(0.75 + fastrand::f64() / 2.0)
            }
            End::Retry { good, why } => {
                if good {
                    backoff.reset();
                }
                let wait = backoff.next_wait();
                let wait_ms = wait.as_millis() as u64;
                tracing::info!(why, wait_ms, "games: connecting again");
                wait
            }
        };
        nowhere(says, tokio::time::sleep(wait)).await;
        nowhere(says, waits.nothing()).await;
    }
}

/// `until` it's done, whatever is said goes nowhere: nobody has to wait for a line.
async fn nowhere<T>(says: &mut mpsc::Receiver<Says>, until: impl Future<Output = T>) -> T {
    let drops = async {
        while says.recv().await.is_some() {}
        std::future::pending::<std::convert::Infallible>().await
    };
    tokio::select! {
        biased;
        done = until => done,
        never = drops => match never {},
    }
}

/// One line, from connecting until it ends, and whether the program was at its tables.
async fn line(
    client: &Client,
    options: &Options,
    waits: &Waits,
    says: &mut mpsc::Receiver<Says>,
) -> (End, bool) {
    let request = match opening_request(client, client.games_url()) {
        Ok(request) => request,
        Err(e) => return (End::Fatal(e), false),
    };
    let connector = tokio_tungstenite::Connector::Rustls(client.tls());
    let limits = WebSocketConfig::default()
        .max_message_size(Some(LONGEST))
        .max_frame_size(Some(LONGEST));
    let connecting = tokio_tungstenite::connect_async_tls_with_config(
        request,
        Some(limits),
        false,
        Some(connector),
    );
    let connected = nowhere(says, timeout(options.silent_for, connecting)).await;
    let end = match connected {
        Ok(Ok((ws, _))) => {
            let (to, mut from) = ws.split();
            let mut reads = Reads {
                waits,
                silent_for: options.silent_for,
                there: false,
                first: Vec::new(),
                first_bytes: 0,
            };
            let end = tokio::select! {
                end = reads.all(&mut from) => end,
                end = writes(to, says) => end,
            };
            let there = reads.there;
            let end = match end {
                End::Retry { why, .. } => retry(there, why),
                other => other,
            };
            return (end, there);
        }
        Ok(Err(WsError::Http(answer))) => match answer.status().as_u16() {
            401 => End::Fatal(Error::TokenRefused("unknown token")),
            // An older server has no such line.
            403 | 404 => End::NotYet,
            other => retry(false, format!("the server answered {other}")),
        },
        // Never the request itself: it holds the token.
        Ok(Err(e)) => retry(false, format!("can't connect: {e}")),
        Err(_) => retry(false, "can't connect: no answer in time"),
    };
    (end, false)
}

/// Say what there is to say, in order.
async fn writes(
    mut to: impl Sink<Frame, Error = WsError> + Unpin,
    says: &mut mpsc::Receiver<Says>,
) -> End {
    while let Some(word) = says.recv().await {
        let Some(text) = word.to_text() else {
            tracing::error!("games: a word that isn't JSON wasn't said");
            continue;
        };
        if let Err(e) = to.send(Frame::text(text)).await {
            return retry(true, format!("can't say something: {e}"));
        }
    }
    // Nothing more to say, but to hear.
    std::future::pending().await
}

struct Reads<'a> {
    waits: &'a Waits,
    silent_for: Duration,
    /// It was told all its tables.
    there: bool,
    /// What it was told before that, and how much that was. The last word of a table counts;
    /// `None`: it's gone.
    first: Vec<(ProgramTableId, Option<AtTable>)>,
    first_bytes: usize,
}

impl Reads<'_> {
    async fn all<S>(&mut self, from: &mut SplitStream<S>) -> End
    where
        S: Stream<Item = std::result::Result<Frame, WsError>> + Unpin,
        SplitStream<S>: Stream<Item = std::result::Result<Frame, WsError>> + Unpin,
    {
        let first_by = Instant::now() + self.silent_for;
        loop {
            // Pings alone don't keep one that never says where it is.
            let by = match self.there {
                true => Instant::now() + self.silent_for,
                false => first_by,
            };
            let frame = match timeout_at(by, from.next()).await {
                Ok(Some(Ok(frame))) => frame,
                Ok(Some(Err(e))) => return retry(true, format!("the line is lost: {e}")),
                Ok(None) => return retry(true, "the line is closed"),
                Err(_) => return retry(true, "nothing came for too long"),
            };
            match frame {
                Frame::Text(text) => {
                    if !text.lines().all(|line| self.hears(line)) {
                        return retry(true, "the program doesn't keep up");
                    }
                }
                Frame::Close(frame) => {
                    return match frame.map(|frame| u16::from(frame.code)) {
                        // Its token may be a new one, or the game's note names another app: the
                        // answer to the next try says which.
                        Some(close::REVOKED) => End::NotYet,
                        Some(close::REPLACED) => End::Fatal(Error::Replaced),
                        code => retry(true, format!("closed by the server ({code:?})")),
                    };
                }
                _ => {}
            }
        }
    }

    /// Whether there was room for a word that came before it's at its tables.
    fn before(&mut self, table: ProgramTableId, at: Option<AtTable>, size: usize) -> bool {
        self.first.push((table, at));
        self.first_bytes += size;
        self.first.len() <= MOST_WAIT && self.first_bytes <= MOST_WAITS_BYTES
    }

    /// Whether there was room for it.
    fn hears(&mut self, line: &str) -> bool {
        let heard = match serde_json::from_str::<ProgramHears<Box<RawValue>>>(line) {
            Ok(heard) => heard,
            // A newer server's word, perhaps.
            Err(e) => {
                tracing::debug!(error = %e, "games: skipped a word it doesn't know");
                return true;
            }
        };
        let mut size = line.len();
        let what = match heard {
            ProgramHears::Here {
                table,
                game,
                people,
            } => {
                let at = AtTable {
                    table,
                    game,
                    people,
                };
                if !self.there {
                    return self.before(table, Some(at), line.len());
                }
                Happens::Here(at)
            }
            ProgramHears::Tables(all) => {
                let mut all: HashSet<_> = all.into_iter().collect();
                let mut tables = std::mem::take(&mut self.first);
                // From the last to the first, as only the last word of each counts.
                tables.reverse();
                tables.retain(|(table, _)| all.remove(table));
                tables.reverse();
                let tables = tables.into_iter().filter_map(|(_, at)| at).collect();
                self.there = true;
                size += std::mem::take(&mut self.first_bytes);
                Happens::There(tables)
            }
            ProgramHears::Gone { table } if !self.there => {
                return self.before(table, None, line.len());
            }
            ProgramHears::Gone { table } => Happens::Gone(table),
            ProgramHears::Say { table, from, m } => Happens::Said {
                table,
                seat: from,
                m: m.get().to_owned(),
            },
            ProgramHears::Forget { player } => Happens::Forget(player),
        };
        self.waits.push(what, size)
    }
}
