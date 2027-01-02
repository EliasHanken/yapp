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
//! In a game with a program, the page that comes back to a table has to be to the program who it
//! was before. If a yes to being known was said or taken back since, another page starts.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_util::sync::{CancellationToken, DropGuard};
use yapp_domain::{AppId, GameId, GameTableId};
use yapp_protocol::game_tables::{TableHello, TableHere, close as table_close};
use yapp_protocol::gateway::close;
use yapp_protocol::version::PROTOCOL_VERSION;
use yapp_web_game::link::talk::Somebody;
use yapp_web_game::waits::Waits;

use super::seats::Seated;
use super::talk::{Ears, Heard, Said, Table, Tables, To};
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
            game,
            sh,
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
    game: GameId,
    sh: Arc<Shared>,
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
    /// The page was told last that it has no table as nobody is at this computer.
    left_alone: bool,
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
        // For your line in the channel, not for the table: it takes no connection to one.
        if let Said::Score { text } = &said {
            let sh = &self.line.sh;
            let stay = sh.game_seats.stay_of(self.game);
            return sh.game_scores.says(self.game, stay, text);
        }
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
            Said::Score { .. } | Said::Listens => return,
        };
        if kept.is_err() {
            now.waits = None;
        }
        self.line.something.notify_one();
    }
}

/// Where the page last was. A table's id never comes back, and a number there not before 255
/// others sat down: it's the same seat, and so long as it's held, the same person to the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    table: GameTableId,
    seat: u8,
    /// The game's, as listed when the page came there.
    program: Option<AppId>,
}

impl Line {
    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Called with the lock held, so that what's told last is how it is.
    ///
    /// A page without a table hears that the game's program is there if the seat was given up as
    /// nobody is at this computer: the line holds, and it sits down again by itself.
    fn tell_who_is_here(&self, now: &mut Now) {
        now.left_alone = now.here.is_none() && self.is_left_alone();
        self.ears.hear(match &now.here {
            Some(here) => without_accounts(here),
            None => Heard::Here {
                me: None,
                lead: None,
                people: Vec::new(),
                program: now.left_alone,
            },
        });
    }

    fn is_left_alone(&self) -> bool {
        let left = *self.sh.game_seats.left_alone().borrow();
        left == Some(self.game) && super::has_program(&self.sh, self.game)
    }

    /// Say it anew when only the reason changes why the page is at no table. With the seat back
    /// nothing is said: the table is on its way.
    async fn tells_why(&self) {
        let mut left = self.sh.game_seats.left_alone();
        while left.changed().await.is_ok() {
            let comes = self.sh.game_seats.sits_at(self.game);
            let mut now = self.lock();
            let is = self.is_left_alone();
            if now.here.is_none() && is != now.left_alone && (is || !comes) {
                self.tell_who_is_here(&mut now);
            }
        }
    }

    async fn run(&self, game: GameId) {
        self.wanted.notified().await;
        tokio::select! {
            () = self.talks(game) => {}
            () = self.tells_why() => {}
        }
    }

    async fn talks(&self, game: GameId) {
        let mut seat = self.sh.game_seats.seated();
        let mut again = AGAIN_FIRST;
        let mut was_there = None;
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
                // It said that nobody is at this computer, and that isn't why any more.
                let other = now.left_alone && !self.is_left_alone();
                if now.here.take().is_some() || other {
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
    async fn talk(&self, at: Seated, was_there: &mut Option<Place>) -> End {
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
            page: super::page_of_the_servers(sh, at.game),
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
            // The seat it had before is the server's to end: whoever still has it is to the
            // program who they were, whatever they said since.
            let mut asks_who = super::has_program(sh, at.game);
            let mut began = false;
            loop {
                match timeout(sh.link_check * 2, from.next()).await {
                    Ok(Some(Ok(Message::Text(text)))) => {
                        // Once for each line, and before it's asked who this is: the list may
                        // name another program any time after that.
                        let place = match began {
                            true => None,
                            false => self.place_in(at, &text),
                        };
                        let still = place.is_some() && place == *was_there;
                        if std::mem::take(&mut asks_who) && !still {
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
                            .for_each(|line| self.heard(at.game, line, was_there.is_some()));
                        if place.is_some() && self.lock().here.is_some() {
                            (began, *was_there) = (true, place);
                        }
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
        }
    }

    /// The place that `text` gives at the table of `at`.
    fn place_in(&self, at: Seated, text: &str) -> Option<Place> {
        let here = text.split('\n').find_map(TableHere::read)?;
        Some(Place {
            table: at.table,
            seat: here.me,
            program: super::program_of(&self.sh, at.game),
        })
    }

    /// A line of the server's. One this app doesn't know is passed over.
    fn heard(&self, game: GameId, line: &str, was_there: bool) {
        if let Some(here) = TableHere::read(line) {
            if here.program && !super::has_program(&self.sh, game) {
                return super::got_a_program(&self.sh, game);
            }
            super::waits_for_room(&self.sh, game, false);
            let mut now = self.lock();
            if now.here.is_none() {
                now.waits = Some(Waits::new(MOST_WAITS));
                if was_there {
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

/// Who is here, as a page may know it: a seat and a name.
fn without_accounts(here: &TableHere) -> Heard {
    let people = here.people.iter().map(|person| {
        // A name is one line on the way to the page.
        let name: String = person.name.chars().filter(|c| !c.is_control()).collect();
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
    use yapp_protocol::game_tables::TablePersonDto;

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
        let line = without_accounts(&here).to_line();
        let right = r#"{"here":{"me":1,"lead":3,"people":[{"seat":3,"name":"Player 3"},{"seat":1,"name":"Bo"},{"seat":7,"name":"Cy"}],"program":true}}"#;
        assert_eq!(line, right);
        // The window reads it as strictly as anything else.
        assert!(Heard::read(&line).is_some());
    }
}
