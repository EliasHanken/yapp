//! The table a game's page talks at (`games.table.v1`,
//! docs/plans/2026-12-25-networked-games.md): a connection of its own to the server, for as
//! long as this device holds a seat there ([`super::seats`]) and the page talks. One that never
//! says or hears anything costs nobody a connection.
//!
//! The page is told seats and names ([`Heard::Here`]), and never an account. Everybody's page at
//! a table is told the same names, and a block changes none of it: a page that knew one name
//! less could tell the others who blocked whom. While there's no table it's told that nobody is
//! there, and what it says goes nowhere. After a line that dropped it hears that it missed
//! something before it hears the rest: the server keeps nothing for anybody.
//!
//! In a game with a program the server calls everybody "Guest 3" to every page: what a page knows,
//! its maker's program can learn. Only a page that comes with the server hears names from this
//! app ([`super::comes_with_server`]), as page, program and server are one party. It's to keep
//! them from its program all the same.
//!
//! In a game with a program, the page that comes back to a table has to be to the program who it
//! was before. If a yes to being known was said or taken back since, another page starts.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::{CancellationToken, DropGuard};
use yapp_domain::GameId;
use yapp_protocol::game_tables::{TableHello, TableHere, TablePersonDto, close as table_close};
use yapp_protocol::gateway::close;
use yapp_protocol::version::PROTOCOL_VERSION;
use yapp_web_game::link::talk::Somebody;
use yapp_web_game::waits::Waits;

use super::seats::Seated;
use super::talk::{Ears, Heard, Said, Table, Tables, To};
use crate::ClientEvent;
use crate::engine::Shared;

/// What may wait for a slow line. More than that, and it's opened anew.
const MOST_WAITS: usize = 512 * 1024;
/// How much the server says in one message at most, with room for more.
const LONGEST_MESSAGE: usize = 256 * 1024;
/// How much is taken at once of what waits.
const AT_ONCE: usize = 32 * 1024;
/// Waits before connecting again, doubling up to the longest; a line that held for as long as
/// [`HELD`] starts over. The server takes 20 a minute.
const AGAIN_FIRST: Duration = Duration::from_millis(500);
const AGAIN_LONGEST: Duration = Duration::from_secs(30);
const HELD: Duration = Duration::from_secs(10);
/// When as many games go on as the server carries, it's asked again after this.
const NO_ROOM_AGAIN: Duration = Duration::from_secs(60);

/// The server's tables.
pub(super) struct AtTheServer(pub(super) Arc<Shared>);

impl Tables for AtTheServer {
    fn open(&self, game: GameId, ears: Ears) -> Box<dyn Table> {
        let sh = self.0.clone();
        let line = Arc::new(Line {
            sh,
            game,
            ears,
            now: Mutex::default(),
            wanted: Notify::new(),
            something: Notify::new(),
        });
        let over = CancellationToken::new();
        let (ends, talks) = (over.clone(), line.clone());
        crate::spawning::spawn(async move {
            tokio::select! {
                () = ends.cancelled() => {}
                () = talks.run(game) => {}
            }
        });
        Box::new(Talks {
            game,
            line,
            _over: over.drop_guard(),
        })
    }
}

/// The page's end of it. Dropped, the connection is closed.
struct Talks {
    game: GameId,
    line: Arc<Line>,
    _over: DropGuard,
}

struct Line {
    sh: Arc<Shared>,
    game: GameId,
    ears: Ears,
    now: Mutex<Now>,
    /// The page said its first word: somebody there wants to talk.
    wanted: Notify,
    /// Something waits to be sent.
    something: Notify,
}

/// `None`, both: not at a table.
#[derive(Default)]
struct Now {
    here: Option<TableHere>,
    waits: Option<Waits<()>>,
    /// Who the page heard last is here.
    told: Option<Heard>,
}

/// Why a connection is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// This device has no seat at that table, as far as the server knows.
    NotYours,
    /// As many games go on as the server carries.
    NoRoom,
    Lost,
}

impl Table for Talks {
    fn said(&mut self, said: Said) {
        self.line.wanted.notify_one();
        // One that has a program now, and hadn't as it opened, closes in a moment ([`Line::heard`]).
        let to_program = matches!(
            said,
            Said::Say {
                to: To::Program,
                ..
            }
        );
        if to_program && !super::has_program(&self.line.sh, self.game) {
            return;
        }
        let mut now = self.line.lock();
        let Some(waits) = &mut now.waits else {
            // It's told again who is there, which is nobody.
            if said == Said::Afresh {
                self.line.tell_who_is_here(&mut now);
            }
            return;
        };
        let line = said.to_line().into();
        let kept = match said {
            Said::Say { .. } => waits.say(line),
            Said::Now { .. } => waits.now((), line),
            Said::Afresh => return self.line.tell_who_is_here(&mut now),
            Said::Listens => return,
        };
        if kept.is_err() {
            now.waits = None;
        }
        self.line.something.notify_one();
    }
}

impl Line {
    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Called with the lock held, so that what's told last is how it is.
    fn tell_who_is_here(&self, now: &mut Now) {
        let here = self.who_is_here(now);
        now.told = Some(here.clone());
        self.ears.hear(here);
    }

    fn who_is_here(&self, now: &Now) -> Heard {
        match &now.here {
            Some(here) if super::comes_with_server(&self.sh, self.game) => {
                crate::voice::learn_unknown(&self.sh, here.people.iter().map(|p| p.user_id));
                without_accounts(here, |person| {
                    let who = self.sh.cache.user(person.user_id).ok().flatten();
                    who.map(|who| who.display_name)
                })
            }
            Some(here) => without_accounts(here, |_| None),
            None => Heard::Here {
                me: None,
                lead: None,
                people: Vec::new(),
                program: false,
            },
        }
    }

    /// Somebody new to this app is a guest to the page until their name is there.
    async fn tell_new_names(&self) {
        let mut events = self.sh.events.subscribe();
        loop {
            match events.recv().await {
                Ok(ClientEvent::UserChanged { .. } | ClientEvent::VoiceChanged)
                | Err(RecvError::Lagged(_)) => {}
                Ok(_) => continue,
                Err(RecvError::Closed) => return std::future::pending().await,
            }
            let mut now = self.lock();
            if now.here.is_some() && now.told.as_ref() != Some(&self.who_is_here(&now)) {
                self.tell_who_is_here(&mut now);
            }
        }
    }

    async fn run(&self, game: GameId) {
        self.wanted.notified().await;
        let mut seat = self.sh.game_seats.seated();
        let mut again = AGAIN_FIRST;
        let mut was_there = false;
        loop {
            let here = |seated: &Option<Seated>| seated.is_some_and(|s| s.game == game);
            let Ok(Some(at)) = seat.wait_for(here).await.map(|seated| *seated) else {
                return;
            };
            let began = Instant::now();
            let moved = gone(seat.clone(), at);
            let end = tokio::select! {
                end = self.talk(at, &mut was_there) => Some(end),
                // Another answer about the same table changes nothing.
                () = moved => None,
            };
            {
                let mut now = self.lock();
                now.waits = None;
                if now.here.take().is_some() {
                    self.tell_who_is_here(&mut now);
                }
            }
            if began.elapsed() >= HELD {
                again = AGAIN_FIRST;
            }
            super::waits_for_room(&self.sh, game, end == Some(End::NoRoom));
            let wait = match end {
                None => continue,
                // Until the server says anew that there's a seat.
                Some(End::NotYours) => {
                    if seat.wait_for(|now| *now != Some(at)).await.is_err() {
                        return;
                    }
                    continue;
                }
                Some(End::NoRoom) => NO_ROOM_AGAIN,
                Some(End::Lost) => {
                    let wait = again;
                    again = (again * 2).min(AGAIN_LONGEST);
                    wait
                }
            };
            // Not all at the same moment, after a restart of the server.
            let wait = sleep(wait.mul_f32(0.5 + fastrand::f32() / 2.0));
            tokio::select! {
                () = wait => {}
                () = gone(seat.clone(), at) => {}
            }
        }
    }

    /// Talk at the table of `at` until that ends.
    async fn talk(&self, at: Seated, was_there: &mut bool) -> End {
        let sh = &self.sh;
        let config = WebSocketConfig::default()
            .max_message_size(Some(LONGEST_MESSAGE))
            .max_frame_size(Some(LONGEST_MESSAGE));
        let url = sh.api.table_url();
        let tls = tokio_tungstenite::Connector::Rustls(sh.api.tls());
        let connect = tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            Some(config),
            true,
            Some(tls),
        );
        let Ok(Ok((mut ws, _))) = timeout(sh.request_timeout, connect).await else {
            return End::Lost;
        };
        let hello = TableHello {
            protocol: PROTOCOL_VERSION,
            token: sh.api.token().expose().to_owned(),
            table: at.table,
        };
        let hello = Message::Text(hello.to_line().into());
        if !matches!(timeout(sh.link_check, ws.send(hello)).await, Ok(Ok(()))) {
            return End::Lost;
        }
        let (mut to, mut from) = ws.split();
        let writes = async {
            // The server answers each ping, so a line that's alive says something in between.
            let mut check = tokio::time::interval(sh.link_check);
            check.tick().await;
            loop {
                let mut next: Vec<Message> = tokio::select! {
                    () = self.something.notified() => Vec::new(),
                    _ = check.tick() => vec![Message::Ping(Default::default())],
                };
                loop {
                    if next.is_empty() {
                        let mut now = self.lock();
                        if let Some(waits) = &mut now.waits {
                            let lines = waits.take(AT_ONCE).into_iter();
                            next = lines.map(|l| Message::Text((*l).into())).collect();
                        } else if now.here.is_some() {
                            // Too much waited: this line is of no use any more.
                            return End::Lost;
                        }
                    }
                    if next.is_empty() {
                        break;
                    }
                    for message in next.drain(..) {
                        let sent = timeout(sh.link_check, to.send(message)).await;
                        if !matches!(sent, Ok(Ok(()))) {
                            return End::Lost;
                        }
                    }
                }
            }
        };
        let reads = async {
            // The seat is taken now, and until it's known who sits there to the game's program,
            // the page doesn't hear that it's there, and nothing it says goes out.
            let mut asks_who = super::has_program(sh, at.game);
            loop {
                match timeout(sh.link_check * 2, from.next()).await {
                    Ok(Some(Ok(Message::Text(text)))) => {
                        if std::mem::take(&mut asks_who) {
                            match super::is_who_it_was(sh, at.game).await {
                                Ok(true) => {}
                                Ok(false) => {
                                    super::starts_afresh(sh, at.game);
                                    return End::NotYours;
                                }
                                Err(e) => {
                                    tracing::debug!(error = %e, "asking who knows you failed");
                                    return End::Lost;
                                }
                            }
                        }
                        text.split('\n')
                            .for_each(|line| self.heard(at.game, line, was_there));
                    }
                    Ok(Some(Ok(Message::Close(frame)))) => {
                        return match frame.map(|f| u16::from(f.code)) {
                            Some(
                                table_close::NOT_YOUR_SEAT
                                | close::AUTH_FAILED
                                | close::SESSION_REVOKED,
                            ) => End::NotYours,
                            Some(table_close::TOO_MANY_GAMES) => End::NoRoom,
                            code => {
                                tracing::debug!(?code, "a game's table was closed");
                                End::Lost
                            }
                        };
                    }
                    // Pings are answered while reading; pongs answer ours.
                    Ok(Some(Ok(_))) => {}
                    Ok(Some(Err(_)) | None) | Err(_) => return End::Lost,
                }
            }
        };
        tokio::select! {
            end = reads => end,
            end = writes => end,
            () = self.tell_new_names() => End::Lost,
        }
    }

    /// A line of the server's. One this app doesn't know is passed over.
    fn heard(&self, game: GameId, line: &str, was_there: &mut bool) {
        if let Some(here) = TableHere::read(line) {
            if here.program && !super::has_program(&self.sh, game) {
                return super::got_a_program(&self.sh, game);
            }
            super::waits_for_room(&self.sh, game, false);
            let mut now = self.lock();
            if now.here.is_none() {
                now.waits = Some(Waits::new(MOST_WAITS));
                if std::mem::replace(was_there, true) {
                    self.ears.hear(Heard::Missed);
                }
            }
            now.here = Some(here);
            return self.tell_who_is_here(&mut now);
        }
        // Not before the server said who is there, and nothing that only the app may say.
        let said = Heard::read(line).filter(|h| matches!(h, Heard::Say { .. } | Heard::Now { .. }));
        if let Some(said) = said
            && self.lock().here.is_some()
        {
            self.ears.hear(said);
        }
    }
}

/// Returns once the seat isn't at `at`'s table any more.
async fn gone(mut seat: watch::Receiver<Option<Seated>>, at: Seated) {
    let there =
        |now: &Option<Seated>| now.is_some_and(|now| (now.game, now.table) == (at.game, at.table));
    let _ = seat.wait_for(|now| !there(now)).await;
}

/// Who is here, as a page may know it: a seat and a name. The server's, or what they're `called`.
fn without_accounts(here: &TableHere, called: impl Fn(&TablePersonDto) -> Option<String>) -> Heard {
    let people = here.people.iter().map(|person| {
        // A name is one line on the way to the page.
        let name = called(person).unwrap_or_else(|| person.name.clone());
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        Somebody {
            seat: person.seat,
            name: match name.is_empty() {
                true => format!("Player {}", person.seat),
                false => name,
            },
        }
    });
    Heard::Here {
        me: Some(here.me),
        lead: Some(here.lead),
        people: people.collect(),
        program: here.program,
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;

    #[test]
    fn a_page_is_told_seats_and_names_and_nothing_else() {
        let [ada, bo, cy] = [(); 3].map(|()| UserId::new());
        let people = [(3, ada, "\u{85}"), (1, bo, "Bo"), (7, cy, "C\u{85}y\n")];
        let here = TableHere {
            me: 1,
            lead: 3,
            people: Vec::from(people.map(|(seat, user_id, name)| TablePersonDto {
                seat,
                user_id,
                name: name.into(),
            })),
            program: true,
        };
        let line = without_accounts(&here, |_| None).to_line();
        let right = r#"{"here":{"me":1,"lead":3,"people":[{"seat":3,"name":"Player 3"},{"seat":1,"name":"Bo"},{"seat":7,"name":"Cy"}],"program":true}}"#;
        assert_eq!(line, right);
        // The window reads it as strictly as anything else.
        assert!(Heard::read(&line).is_some());
    }
}
