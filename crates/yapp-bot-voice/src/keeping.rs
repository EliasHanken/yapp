//! A room's own task: it takes the place, sends what plays, and comes back when the connection
//! is lost, until it's over. There's one for a room, and it does one thing after the other: an
//! old connection is closed before there's a new one, and a request that changes the place is
//! never given up halfway, so none can arrive after a later one. If the server didn't hear the
//! goodbye, the task goes on saying it after it's over, until the bot comes in again.

use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};
use yapp_bot::types::{ErrorCode, PlaceResponse};
use yapp_domain::ChannelId;
use yapp_protocol::bot_voice::{PlaceEnded, SpeakPass};

use crate::clock::{AHEAD, Clock};
use crate::media::{Connected, LineNews, Loss, Media};
use crate::player::Done;
use crate::room::{Over, Shared, State, Wants};
use crate::server::Server;
use crate::voice::JoinError;

/// How long connecting to the media server may take, and saying goodbye to it.
const CONNECT: Duration = Duration::from_secs(20);
const GOODBYE: Duration = Duration::from_secs(5);
/// How long a connection may try to come back by itself. The server keeps the place for about
/// 30 seconds; a new connection takes some of that.
const COMES_BACK_IN: Duration = Duration::from_secs(15);
/// Waits before entering again double from the first of these to the second.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// A connection that ends sooner is no sign that the next one holds.
const LASTED: Duration = Duration::from_secs(60);
/// The server takes 20 changes of words a minute.
const TELL_EVERY: Duration = Duration::from_secs(4);
/// How long the gateway may be behind the media server with why the bot was taken out.
const WHY: Duration = Duration::from_secs(2);
/// How often to try an empty room whose news may not come: the gateway could be down, or the
/// bot may not have been given its [`Voice`](crate::Voice).
const LOOK_AGAIN: Duration = Duration::from_secs(60);

pub(crate) struct Keeping {
    pub shared: Arc<Shared>,
    pub server: Arc<dyn Server>,
    pub media: Arc<dyn Media>,
    /// How long to wait for somebody in an empty room.
    pub waits: Duration,
}

/// Why the bot isn't in the room.
enum Not {
    Over(Over),
    NobodyThere,
    /// It may not: what the server said.
    Allowed(String),
    Full,
    TooManyRooms,
    /// Worth trying again, not before this long.
    Now(JoinError, Duration),
}

/// How a stay in the room ended.
enum Stay {
    Over(Over),
    Empty,
    /// Come back.
    Again,
}

impl Keeping {
    /// Enter, say so through `entered`, and stay until it's over.
    pub(crate) async fn run(self, entered: oneshot::Sender<Result<(), JoinError>>) {
        let _parted = Parted(Arc::clone(&self.shared));
        let (over, heard) = match self.enter().await {
            Ok(connected) => {
                let listened = self.shared.wants().is_listened_to();
                self.shared.is(State::In { listened });
                // Whoever asked may have given up: then it's told to leave.
                let _ = entered.send(Ok(()));
                let over = self.keep(connected).await;
                (over, self.finish(over, over == Over::Left).await)
            }
            Err(not) => {
                // A place it took, or may have taken, is given back.
                let (over, has_place) = match not {
                    Not::Over(over) => (over, over == Over::Left),
                    Not::Allowed(_) => (Over::NotAllowed, false),
                    Not::NobodyThere | Not::Full | Not::TooManyRooms => (Over::Left, false),
                    Not::Now(..) => (Over::Left, true),
                };
                let heard = self.finish(over, has_place).await;
                let _ = entered.send(Err(not.into()));
                (over, heard)
            }
        };
        tracing::debug!(room = %self.channel(), ?over, "not in the voice room any more");
        if !heard {
            self.go_on_saying_goodbye().await;
        }
    }

    /// In the room or on its way back to it, until it's over.
    async fn keep(&self, mut connected: Connected) -> Over {
        let mut tries = 0;
        loop {
            let since = Instant::now();
            let stay = self.stay(connected).await;
            if since.elapsed() >= LASTED {
                tries = 0;
            }
            let mut empty = match stay {
                Stay::Over(over) => return over,
                Stay::Empty => true,
                Stay::Again => false,
            };
            let mut at_least = Duration::ZERO;
            // A look into the room that finds nobody doesn't begin this anew.
            let mut empty_since = None;
            connected = loop {
                let waited = match empty {
                    true => {
                        let since: &mut Instant = empty_since.get_or_insert_with(Instant::now);
                        self.until_somebody(since.checked_add(self.waits)).await
                    }
                    false => {
                        empty_since = None;
                        let wait = wait(tries).max(at_least);
                        tries = tries.saturating_add(1);
                        self.shared.is(State::Away);
                        self.unless_over(sleep(wait)).await
                    }
                };
                if let Err(over) = waited {
                    return over;
                }
                (empty, at_least) = (false, Duration::ZERO);
                match self.enter().await {
                    Ok(connected) => break connected,
                    Err(Not::Over(over)) => return over,
                    Err(Not::Allowed(why)) => {
                        tracing::info!(room = %self.channel(), why, "may not play there any more");
                        return Over::NotAllowed;
                    }
                    Err(Not::NobodyThere) => empty = true,
                    Err(Not::Full | Not::TooManyRooms) => at_least = LONGEST_WAIT,
                    Err(Not::Now(e, wait)) => {
                        tracing::info!(room = %self.channel(), error = %e, "can't come back yet");
                        at_least = wait;
                    }
                }
            };
        }
    }

    /// Take the place, or keep it, and connect to the media server with a new pass.
    async fn enter(&self) -> Result<Connected, Not> {
        let mut title = {
            let mut wants = self.shared.wants();
            if let Some(over) = wants.over() {
                return Err(Not::Over(over));
            }
            // Of the place before this one.
            (wants.ended, wants.told) = (None, true);
            wants.title.clone()
        };
        let place = loop {
            let place = self
                .server
                .enter(self.channel(), title.as_deref(), true)
                .await;
            if let Some(over) = self.shared.wants().over() {
                return Err(Not::Over(over));
            }
            match place {
                Ok(place) => break place,
                // Its words aren't a reason to stay out.
                Err(e) if title.is_some() && is_about_words(&e) => title = None,
                Err(e) => return Err(why_not(e)),
            }
        };
        let trouble = |why: String| Not::Now(JoinError::Media(why), Duration::ZERO);
        let Some(pass) = place.pass else {
            return Err(trouble("the server gave no pass".into()));
        };
        let connecting = timeout(CONNECT, self.media.connect(&pass));
        match self.unless_over(connecting).await.map_err(Not::Over)? {
            Ok(Ok(connected)) => Ok(connected),
            Ok(Err(why)) => Err(trouble(without_pass(&why, &pass))),
            Err(_) => Err(trouble("it didn't answer in time".into())),
        }
    }

    /// Send what plays until the connection or the place is lost, or it's over.
    async fn stay(&self, connected: Connected) -> Stay {
        let Connected { mut line, mut news } = connected;
        let mut clock = Clock::default();
        let mut down: Option<Instant> = None;
        // The server is being told what plays.
        let mut telling: Option<BoxFuture<'_, yapp_bot::Result<PlaceResponse>>> = None;
        let mut tell_at = Instant::now() + TELL_EVERY;
        let stay = loop {
            let now = Instant::now();
            let (going, untold) = {
                let mut wants = self.shared.wants();
                if let Some(stay) = place_ended(&mut wants) {
                    break stay;
                }
                let listened = wants.is_listened_to();
                wants.player.reaches(listened && down.is_none());
                self.shared.is(match down {
                    Some(_) => State::Away,
                    None => State::In { listened },
                });
                if !wants.told && telling.is_none() && now >= tell_at {
                    wants.told = true;
                    let title = wants.title.clone();
                    telling = Some(Box::pin(async move {
                        (self.server.enter(self.channel(), title.as_deref(), false)).await
                    }));
                }
                (wants.player.is_going(), !wants.told)
            };
            tokio::select! {
                biased;
                () = self.shared.changed.notified() => {}
                heard = news.recv() => match heard {
                    Some(LineNews::Down) => down = Some(now),
                    Some(LineNews::Up) => down = None,
                    Some(LineNews::Lost(Loss::Replaced)) => break Stay::Over(Over::Replaced),
                    Some(LineNews::Lost(Loss::TakenOut)) => break self.why_taken_out().await,
                    Some(LineNews::Lost(Loss::Broken)) | None => break Stay::Again,
                },
                () = sleep_until(clock.next(now)), if going => {
                    let (frame, goes_on) = {
                        let mut wants = self.shared.wants();
                        (wants.player.next(), wants.player.is_going())
                    };
                    // One that's thrown away takes its 10 ms too.
                    if frame.is_some() || goes_on {
                        clock.sent(Instant::now());
                    }
                    if let Some(frame) = frame && down.is_none() {
                        line.send(&frame);
                    }
                }
                told = finished(&mut telling), if telling.is_some() => {
                    telling = None;
                    tell_at = Instant::now() + TELL_EVERY;
                    match self.was_told(told) {
                        Told::Yes => {}
                        Told::Later(wait) => tell_at += wait,
                        Told::NoPlace => break Stay::Again,
                    }
                }
                () = sleep_until(tell_at), if untold && telling.is_none() => {}
                () = sleep_until(down.unwrap_or(now) + COMES_BACK_IN), if down.is_some() => {
                    break Stay::Again;
                }
            }
        };
        self.shared.is(match stay {
            Stay::Empty => State::NobodyThere,
            _ => State::Away,
        });
        let last = {
            let mut wants = self.shared.wants();
            match stay {
                Stay::Over(_) => {
                    wants.player.end(Done::Over);
                    wants.player.next()
                }
                _ => {
                    wants.player.reaches(false);
                    None
                }
            }
        };
        if let Some(last) = last
            && matches!(stay, Stay::Over(Over::Left))
        {
            line.send(&last);
            // Until it's out, or the goodbye would cut it.
            sleep(2 * AHEAD).await;
        }
        if timeout(GOODBYE, line.close()).await.is_err() {
            tracing::debug!("the media server didn't answer the goodbye");
        }
        if let Some(telling) = telling {
            let _ = telling.await;
        }
        stay
    }

    fn was_told(&self, told: yapp_bot::Result<PlaceResponse>) -> Told {
        let e = match told {
            // It had no place any more, and has a new one: it needs a new connection, too.
            Ok(place) if place.pass.is_some() => return Told::NoPlace,
            Ok(_) => return Told::Yes,
            Err(e) => e,
        };
        if is_about_words(&e) {
            tracing::info!(room = %self.channel(), error = %e, "the server didn't take the words");
            return Told::Yes;
        }
        let wait = match &e {
            yapp_bot::Error::Network(_) => Duration::ZERO,
            yapp_bot::Error::Api {
                code: ErrorCode::RateLimited,
                retry_after,
                ..
            } => retry_after.unwrap_or_default(),
            yapp_bot::Error::Api { status: 500.., .. } => Duration::ZERO,
            // Entering again says what it is.
            _ => return Told::NoPlace,
        };
        self.shared.wants().told = false;
        Told::Later(wait)
    }

    /// The media server took the bot out. The gateway says why in a moment, or entering again
    /// does.
    async fn why_taken_out(&self) -> Stay {
        self.shared.is(State::Away);
        let why = timeout(WHY, self.until(place_ended)).await;
        why.unwrap_or(Stay::Again)
    }

    /// Until it's worth a look whether somebody is there. After `give_up` it's over:
    /// never, if there's none.
    async fn until_somebody(&self, give_up: Option<Instant>) -> Result<(), Over> {
        self.shared.is(State::NobodyThere);
        let somebody = self.until(|wants| match wants.over() {
            Some(over) => Some(Err(over)),
            None => (wants.anyone == Some(true)).then_some(Ok(())),
        });
        let look = Instant::now() + LOOK_AGAIN;
        let gives_up = give_up.filter(|give_up| *give_up <= look);
        match timeout_at(gives_up.unwrap_or(look), somebody).await {
            Ok(found) => found,
            Err(_) if gives_up.is_none() => Ok(()),
            Err(_) => Err(Over::Empty),
        }
    }

    /// What comes of `doing`, unless it's over before: then `doing` is given up.
    async fn unless_over<T>(&self, doing: impl Future<Output = T>) -> Result<T, Over> {
        tokio::select! {
            biased;
            over = self.until(|wants| wants.over()) => Err(over),
            done = doing => Ok(done),
        }
    }

    /// Look at what's wanted each time it changes, until `look` finds something.
    async fn until<T>(&self, mut look: impl FnMut(&mut Wants) -> Option<T>) -> T {
        loop {
            let found = look(&mut self.shared.wants());
            if let Some(found) = found {
                return found;
            }
            self.shared.changed.notified().await;
        }
    }

    /// It's over: nothing plays any more, and the place is given back if it's still the bot's.
    /// Whether the server has heard that, or needn't.
    async fn finish(&self, over: Over, has_place: bool) -> bool {
        {
            let mut wants = self.shared.wants();
            wants.closed = true;
            wants.player.end(Done::Over);
        }
        let mut heard = true;
        if has_place {
            heard = self.said_goodbye().await;
            if !heard {
                sleep(FIRST_WAIT).await;
                heard = self.said_goodbye().await;
            }
        }
        // Whoever waits for this doesn't wait for a server that's gone.
        self.shared.is(State::Over(over));
        heard
    }

    /// Until the server has heard it, as long as the program runs: until then the place, and what
    /// the bot may do in the room, could still hold. It ends once the bot comes in again, which
    /// waits for that: a late goodbye would end the new place.
    async fn go_on_saying_goodbye(&self) {
        for tries in 1.. {
            let again = self.until(|wants| wants.comes_again.then_some(()));
            if timeout(wait(tries), again).await.is_ok() || self.said_goodbye().await {
                return;
            }
        }
    }

    /// Whether the server heard it, or says something that asking again won't change.
    async fn said_goodbye(&self) -> bool {
        let Err(e) = self.server.leave(self.channel()).await else {
            return true;
        };
        tracing::warn!(room = %self.channel(), error = %e, "couldn't say goodbye");
        match &e {
            yapp_bot::Error::Api { status, code, .. } => {
                *status < 500 && *code != ErrorCode::RateLimited
            }
            _ => false,
        }
    }

    fn channel(&self) -> ChannelId {
        self.shared.channel
    }
}

/// Says that the room's task has ended, however it did.
struct Parted(Arc<Shared>);

impl Drop for Parted {
    fn drop(&mut self) {
        self.0.parted.send_replace(true);
    }
}

/// What came of telling the server what plays.
enum Told {
    Yes,
    /// Not yet: again, this much later than usual.
    Later(Duration),
    /// The place isn't the bot's any more.
    NoPlace,
}

/// How the stay ended, if the server ended it or the bot leaves.
fn place_ended(wants: &mut Wants) -> Option<Stay> {
    if let Some(over) = wants.over() {
        return Some(Stay::Over(over));
    }
    wants.ended.take().map(|why| match why {
        PlaceEnded::Empty => Stay::Empty,
        _ => Stay::Again,
    })
}

/// What it means for the bot that the server didn't let it in.
fn why_not(e: yapp_bot::Error) -> Not {
    use yapp_bot::Error;
    match &e {
        // A server on 0.0.15 says `conflict` for all three reasons. This is the one to wait for,
        // and to try again after.
        Error::Api {
            code: ErrorCode::RoomEmpty | ErrorCode::Conflict,
            ..
        } => Not::NobodyThere,
        Error::Api {
            code: ErrorCode::BotsFull,
            ..
        } => Not::Full,
        Error::Api {
            code: ErrorCode::TooManyRooms,
            ..
        } => Not::TooManyRooms,
        Error::Api {
            code: ErrorCode::RateLimited,
            retry_after,
            ..
        } => {
            let wait = retry_after.unwrap_or_default();
            Not::Now(JoinError::Server(e), wait)
        }
        Error::Network(_) | Error::Decode(_) | Error::Api { status: 500.., .. } => {
            Not::Now(JoinError::Server(e), Duration::ZERO)
        }
        _ => Not::Allowed(e.to_string()),
    }
}

/// The server refused the words, and not the bot.
fn is_about_words(e: &yapp_bot::Error) -> bool {
    e.is(ErrorCode::InvalidRequest) || e.is(ErrorCode::Filtered)
}

/// `why` goes to logs, and it's others' code that wrote it.
fn without_pass(why: &str, pass: &SpeakPass) -> String {
    match pass.token.is_empty() {
        true => why.to_owned(),
        false => why.replace(&pass.token, "<redacted>"),
    }
}

/// How long to wait before the next try after `tries`: somewhere in the upper half of it, so
/// that not all bots of a server that restarted come back at once.
fn wait(tries: u32) -> Duration {
    let wait = (FIRST_WAIT * 2u32.pow(tries.min(5))).min(LONGEST_WAIT);
    wait.mul_f64(0.5 + fastrand::f64() / 2.0)
}

/// What comes of `doing`; never, if there's nothing.
async fn finished<T>(doing: &mut Option<BoxFuture<'_, T>>) -> T {
    match doing {
        Some(doing) => doing.await,
        None => pending().await,
    }
}

impl From<Not> for JoinError {
    fn from(not: Not) -> JoinError {
        match not {
            Not::Over(Over::Left | Over::Replaced) => JoinError::Left,
            Not::Over(Over::SentOut) => JoinError::NotAllowed("it was sent out".into()),
            Not::Over(Over::NotAllowed) => {
                JoinError::NotAllowed("it's not allowed there any more".into())
            }
            Not::Allowed(why) => JoinError::NotAllowed(why),
            Not::NobodyThere | Not::Over(Over::Empty) => JoinError::NobodyThere,
            Not::Full => JoinError::Full,
            Not::TooManyRooms => JoinError::TooManyRooms,
            Not::Now(e, _) => e,
        }
    }
}
