//! A room the bot plays in, for whoever writes the bot: [`Room`] says what's wanted, and the
//! room's own task ([`crate::keeping`]) sees to it.

use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::sync::{Notify, oneshot, watch};
use yapp_bot::VoiceNews;
use yapp_domain::{
    ChannelId, MAX_PROGRAM_NAME_CHARS, ProgramName, UserId, without_hidden_characters,
};
use yapp_protocol::bot_voice::PlaceEnded;

use crate::player::{Done, Player};
use crate::sound::Source;
use crate::voice::Inner;

/// How it is with the bot in a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// On its way in.
    Entering,
    /// In the room. While nobody listens, what plays waits, unless it's live
    /// ([`Source::is_live`]).
    In { listened: bool },
    /// The last person left. What plays waits, and the bot comes back when somebody is there, if
    /// that isn't too long ([`Voice::waits_for_somebody`](crate::Voice::waits_for_somebody)).
    NobodyThere,
    /// The connection was lost. What plays waits, and the bot is coming back.
    Away,
    /// It's over for good.
    Over(Over),
}

/// Why the bot isn't in a room any more, and doesn't come back by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// It left.
    Left,
    /// Someone sent it out: it can't come back for a while.
    SentOut,
    /// It may not play there any more.
    NotAllowed,
    /// The same bot plays there from another program: two would take turns throwing each other
    /// out.
    Replaced,
    /// Nobody was in the room for too long.
    Empty,
}

/// A room the bot plays in. Cheap to clone. Dropping it changes nothing: the bot stays until
/// [`Self::leave`], or until every [`Voice`](crate::Voice) and [`Room`] is gone.
#[derive(Clone)]
pub struct Room {
    pub(crate) shared: Arc<Shared>,
    pub(crate) voice: Arc<Inner>,
}

impl Room {
    /// Which room it is.
    pub fn channel(&self) -> ChannelId {
        self.shared.channel
    }

    /// Play `sound` from now on, instead of what plays. It goes on whether or not you wait for
    /// the [`Playing`] this answers; waiting says how it ended:
    ///
    /// ```no_run
    /// # async fn run(room: yapp_bot_voice::Room, songs: Vec<yapp_bot_voice::Samples>) {
    /// use yapp_bot_voice::Done;
    /// for song in songs {
    ///     if room.play(song).await == Done::Over {
    ///         break;
    ///     }
    /// }
    /// # }
    /// ```
    pub fn play(&self, sound: impl Source) -> Playing {
        let mut wants = self.shared.wants();
        if wants.closed {
            return Playing(oneshot::channel().1);
        }
        let playing = Playing(wants.player.play(Box::new(sound)));
        drop(wants);
        self.shared.changed.notify_one();
        playing
    }

    /// Say what plays, for people to read. It's cut to 60 characters, less line breaks and hidden
    /// ones; nothing left says nothing. This returns at once and the server is told within
    /// seconds: of many in a row, the last.
    pub fn playing(&self, words: &str) {
        self.shared.say(words);
    }

    /// Hold what plays. [`Self::resume`] goes on where it was.
    pub fn pause(&self) {
        self.shared.change(|wants| wants.player.pause());
    }

    /// Go on after [`Self::pause`].
    pub fn resume(&self) {
        self.shared.change(|wants| wants.player.resume());
    }

    /// End what plays. The bot stays in the room, silent.
    pub fn stop(&self) {
        self.shared.change(|wants| wants.player.end(Done::Stopped));
    }

    /// Whether the bot paused it. That nobody listens is another thing: see [`State::In`].
    pub fn is_paused(&self) -> bool {
        self.shared.wants().player.is_paused()
    }

    /// How much of what plays now was played.
    pub fn position(&self) -> Duration {
        self.shared.wants().player.position()
    }

    /// Which of `people` are in the room now: whether someone who used a command may choose what
    /// plays, say.
    pub async fn here(&self, people: &[UserId]) -> yapp_bot::Result<Vec<UserId>> {
        self.voice.server.who_is_in(self.channel(), people).await
    }

    /// How it is now.
    pub fn state(&self) -> State {
        *self.shared.state.borrow()
    }

    /// Wait until `is` says yes to how it is, or it's over; and how it is then.
    pub async fn until(&self, mut is: impl FnMut(State) -> bool) -> State {
        let mut state = self.shared.state.subscribe();
        let found = state.wait_for(|s| matches!(s, State::Over(_)) || is(*s));
        // What says how it is lives as long as this room.
        found.await.map_or(State::Over(Over::Left), |s| *s)
    }

    /// Wait until the bot isn't in the room any more and won't come back by itself.
    pub async fn ended(&self) -> Over {
        match self.until(|_| false).await {
            State::Over(over) => over,
            _ => Over::Left,
        }
    }

    /// Leave, and wait until the bot has. What plays ends.
    pub async fn leave(&self) {
        self.shared.change(|wants| wants.leaving = true);
        self.ended().await;
    }
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room")
            .field("channel", &self.channel())
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// A sound that plays: wait for it to learn how it ended. Dropping it doesn't stop the sound.
#[derive(Debug)]
pub struct Playing(oneshot::Receiver<Done>);

impl Future for Playing {
    type Output = Done;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Done> {
        let done = Pin::new(&mut self.0).poll(cx);
        done.map(|done| done.unwrap_or(Done::Over))
    }
}

/// What the bot wants of a room and what was heard of it, for the room's task to look at.
pub(crate) struct Shared {
    pub channel: ChannelId,
    wants: Mutex<Wants>,
    /// Rings for the task when `wants` changed.
    pub changed: Notify,
    pub state: watch::Sender<State>,
    /// The room's task has ended: it asks the server for nothing any more.
    pub parted: watch::Sender<bool>,
}

#[derive(Default)]
pub(crate) struct Wants {
    pub player: Player,
    /// What plays, in words, and whether the server was told.
    pub title: Option<String>,
    pub told: bool,
    /// The bot wants to leave.
    pub leaving: bool,
    /// The server ended the place, and the task hasn't looked at it yet.
    pub ended: Option<PlaceEnded>,
    /// As the server said last, if it did.
    pub anyone: Option<bool>,
    pub listened: Option<bool>,
    /// It's over: nothing plays here any more.
    pub closed: bool,
    /// The bot comes into this room again: a goodbye the server hasn't heard is too late.
    pub comes_again: bool,
}

impl Wants {
    /// Why the bot is to go for good, if it is.
    pub fn over(&self) -> Option<Over> {
        match self.ended {
            Some(PlaceEnded::SentOut) => Some(Over::SentOut),
            Some(PlaceEnded::NotAllowed) => Some(Over::NotAllowed),
            _ => self.leaving.then_some(Over::Left),
        }
    }

    /// Whether somebody listens. A bot that wasn't told plays, rather than wait for good.
    pub fn is_listened_to(&self) -> bool {
        self.anyone != Some(false) && self.listened != Some(false)
    }
}

impl Shared {
    pub fn new(channel: ChannelId, words: &str) -> Shared {
        Shared {
            channel,
            wants: Mutex::new(Wants {
                title: title(words),
                ..Wants::default()
            }),
            changed: Notify::new(),
            state: watch::Sender::new(State::Entering),
            parted: watch::Sender::new(false),
        }
    }

    pub fn wants(&self) -> MutexGuard<'_, Wants> {
        self.wants.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn change(&self, how: impl FnOnce(&mut Wants)) {
        how(&mut self.wants());
        self.changed.notify_one();
    }

    pub fn say(&self, words: &str) {
        let title = title(words);
        self.change(|wants| {
            if wants.title != title {
                (wants.title, wants.told) = (title, false);
            }
        });
    }

    /// The server said something of this room.
    pub fn heard(&self, news: VoiceNews) {
        self.change(|wants| {
            let ended = match news {
                VoiceNews::Room {
                    allowed,
                    anyone,
                    listened,
                    ..
                } => {
                    (wants.anyone, wants.listened) = (Some(anyone), Some(listened));
                    (!allowed).then_some(PlaceEnded::NotAllowed)
                }
                VoiceNews::Ended { why, .. } => {
                    if why == PlaceEnded::Empty {
                        wants.anyone = Some(false);
                    }
                    Some(why)
                }
                VoiceNews::Connected => None,
            };
            // The first reason to go for good is the one that's told.
            if ended.is_some() && !matches!(wants.over(), Some(Over::SentOut | Over::NotAllowed)) {
                wants.ended = ended;
            }
        });
    }

    pub fn is(&self, now: State) {
        self.state.send_if_modified(|state| {
            let changed = *state != now;
            *state = now;
            changed
        });
    }

    pub fn is_over(&self) -> bool {
        matches!(*self.state.borrow(), State::Over(_))
    }
}

/// `words` as the server takes them ([`ProgramName`]): a radio station writes what it likes.
fn title(words: &str) -> Option<String> {
    let spaced = |c: char| if c.is_whitespace() { ' ' } else { c };
    let words = without_hidden_characters(&words.chars().map(spaced).collect::<String>());
    let mut words = words
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if words.chars().count() > MAX_PROGRAM_NAME_CHARS {
        words = words.chars().take(MAX_PROGRAM_NAME_CHARS - 1).collect();
        words.push('…');
    }
    // A cut can part what belongs together, and leave a hidden character at the end.
    let words = without_hidden_characters(&words);
    let name = ProgramName::parse(&words).ok()?;
    Some(name.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_becomes_what_the_server_takes() {
        assert_eq!(
            title(" Paper\nlanterns \u{202e} – Live "),
            Some("Paper lanterns – Live".into())
        );
        assert_eq!(title(" \u{200b}\n"), None);
        assert_eq!(title(&"ab".repeat(30)), Some("ab".repeat(30)));
        let long = title(&"ab".repeat(31)).unwrap();
        assert_eq!(long.chars().count(), MAX_PROGRAM_NAME_CHARS);
        assert!(long.ends_with('…'));
        // A family is one picture of several joined: the cut goes through it.
        for n in 50..60 {
            let cut = title(&format!("{}👨‍👩‍👧‍👦 and more words", "a".repeat(n)));
            assert!(cut.is_some_and(|t| ProgramName::parse(&t).is_ok()));
        }
    }
}
