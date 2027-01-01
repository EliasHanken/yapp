//! [`Voice`]: a bot's voice rooms.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::oneshot;
use yapp_bot::{Client, HearsVoice, VoiceNews};
use yapp_domain::ChannelId;
use yapp_protocol::bot_voice::{MAX_BOTS_IN_ROOM, MAX_ROOMS_OF_BOT};

use crate::keeping::Keeping;
use crate::livekit::LiveKit;
use crate::media::Media;
use crate::player::Done;
use crate::room::{Room, Shared, State};
use crate::server::Server;
use crate::sound::{Fill, Frame, Samples, Source};

/// How long a short sound waits for somebody to listen: who pressed Listen in this room before
/// does so by itself, once the app sees that the bot is there.
const SOMEBODY_LISTENS: Duration = Duration::from_secs(5);
/// How long the bot waits for an empty room to fill again, if nobody says otherwise.
const WAITS_FOR_SOMEBODY: Duration = Duration::from_secs(5 * 60);
/// Silence before a short sound, while the listeners' apps begin to receive it, and after it,
/// while what's on its way to them is heard: half a second each.
const QUIET_FRAMES: u32 = 50;

/// Why a bot couldn't enter a voice room.
#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    /// An admin didn't let the bot play in this room, it can't see it or may not speak there, or
    /// it was sent out a short while ago. With what the server said.
    #[error("the bot may not play in this voice room: {0}")]
    NotAllowed(String),
    /// A bot plays only where somebody is.
    #[error("nobody is in this voice room")]
    NobodyThere,
    /// As many bots play there as may.
    #[error("{MAX_BOTS_IN_ROOM} bots play in this voice room already")]
    Full,
    /// This one plays in as many rooms as it may: it must leave one first.
    #[error("the bot plays in {MAX_ROOMS_OF_BOT} voice rooms already")]
    TooManyRooms,
    /// It was told to leave before it was in.
    #[error("the bot left before it was in the voice room")]
    Left,
    /// The media server couldn't be reached.
    #[error("no connection to the media server: {0}")]
    Media(String),
    /// The YAPP server couldn't be reached, or had trouble.
    #[error(transparent)]
    Server(yapp_bot::Error),
}

/// The voice rooms a bot plays in. Cheap to clone and share between handlers. Give it to
/// [`Bot::voice`](yapp_bot::Bot::voice) as well: that's how it hears whether anybody listens,
/// and that the bot was sent out.
#[derive(Clone)]
pub struct Voice {
    inner: Arc<Inner>,
    waits: Duration,
}

pub(crate) struct Inner {
    pub server: Arc<dyn Server>,
    media: Arc<dyn Media>,
    rooms: Mutex<HashMap<ChannelId, Known>>,
}

/// A room that something was heard of, or that the bot was in.
#[derive(Default)]
struct Known {
    /// Whoever enters holds this meanwhile, so that two never do at once.
    entering: Arc<tokio::sync::Mutex<()>>,
    shared: Option<Arc<Shared>>,
    /// What the gateway said last.
    news: Option<VoiceNews>,
}

impl Voice {
    /// For the bot of `client`.
    pub fn new(client: &Client) -> Voice {
        Voice::with(Arc::new(client.clone()), Arc::new(LiveKit))
    }

    pub(crate) fn with(server: Arc<dyn Server>, media: Arc<dyn Media>) -> Voice {
        Voice {
            inner: Arc::new(Inner {
                server,
                media,
                rooms: Mutex::default(),
            }),
            waits: WAITS_FOR_SOMEBODY,
        }
    }

    /// For how long the bot comes back to a room that the last person left, once somebody is
    /// there: five minutes if you don't say. After that it's over ([`Over::Empty`]), and it plays
    /// there again only when it's told to. It holds for the rooms entered through this one and
    /// its clones. [`Duration::MAX`] is for ever.
    ///
    /// [`Over::Empty`]: crate::Over::Empty
    pub fn waits_for_somebody(mut self, at_most: Duration) -> Voice {
        self.waits = at_most;
        self
    }

    /// Enter a voice room, and stay in it until [`Room::leave`]. If the bot is in it already, or
    /// on its way, it's that same [`Room`]. Giving up on this halfway leaves again.
    pub async fn join(&self, channel: ChannelId) -> Result<Room, JoinError> {
        self.enter(channel, "").await.map(|(room, _)| room)
    }

    /// The room `channel`, if the bot is in it, or coming back to it.
    pub fn room(&self, channel: ChannelId) -> Option<Room> {
        let shared = self.shared(channel)?;
        let room = self.handle(shared);
        (!matches!(room.state(), State::Entering | State::Over(_))).then_some(room)
    }

    /// Play a short sound to those who listen to the bot in this room: enter, say what it is,
    /// play it and leave. Whether it was played: `false` if nobody listened within a few seconds,
    /// or the bot plays something there already, which goes on.
    ///
    /// Only those hear it who pressed Listen, so it's no alarm.
    pub async fn notice(
        &self,
        channel: ChannelId,
        words: &str,
        sound: Samples,
    ) -> Result<bool, JoinError> {
        let (room, came) = self.enter(channel, words).await?;
        if !came && room.shared.wants().player.is_busy() {
            return Ok(false);
        }
        // Also if this is given up halfway.
        let _leaves = came.then(|| LeavesWhenDropped(Some(Arc::clone(&room.shared))));
        room.playing(words);
        let listens = room.until(|state| state == State::In { listened: true });
        let listened = tokio::time::timeout(SOMEBODY_LISTENS, listens).await;
        let played = match listened {
            Ok(State::In { .. }) => room.play(Quietly::around(sound)).await == Done::Played,
            _ => false,
        };
        if came {
            room.leave().await;
        }
        Ok(played)
    }

    /// Leave every room, and wait until the bot has: before the program ends. The connections are
    /// closed then. If the server can't be reached, it's told as soon as it can be, if the
    /// program still runs.
    pub async fn leave_all(&self) {
        let shared: Vec<_> = (self.inner.rooms().values())
            .filter_map(|known| known.shared.clone())
            .collect();
        for shared in &shared {
            shared.change(|wants| wants.leaving = true);
        }
        for shared in shared {
            self.handle(shared).ended().await;
        }
    }

    /// The room, and whether the bot came in just now.
    async fn enter(&self, channel: ChannelId, words: &str) -> Result<(Room, bool), JoinError> {
        let entering = {
            let mut rooms = self.inner.rooms();
            Arc::clone(&rooms.entry(channel).or_default().entering)
        };
        let _entering = entering.lock().await;
        if let Some(shared) = self.shared(channel) {
            if !shared.wants().leaving && !shared.is_over() {
                return Ok((self.handle(shared), false));
            }
            // Its goodbye comes before the next hello.
            shared.change(|wants| wants.comes_again = true);
            let _ = shared.parted.subscribe().wait_for(|parted| *parted).await;
        }
        let shared = Arc::new(Shared::new(channel, words));
        {
            let mut rooms = self.inner.rooms();
            let known = rooms.entry(channel).or_default();
            if let Some(VoiceNews::Room {
                anyone, listened, ..
            }) = known.news
            {
                let mut wants = shared.wants();
                (wants.anyone, wants.listened) = (Some(anyone), Some(listened));
            }
            known.shared = Some(Arc::clone(&shared));
        }
        let mut leaves = LeavesWhenDropped(Some(Arc::clone(&shared)));
        let (tell, entered) = oneshot::channel();
        let keeping = Keeping {
            shared: Arc::clone(&shared),
            server: Arc::clone(&self.inner.server),
            media: Arc::clone(&self.inner.media),
            waits: self.waits,
        };
        // On its own: the bot stays in the room when whoever asked is long gone.
        tokio::spawn(keeping.run(tell));
        entered.await.unwrap_or(Err(JoinError::Left))?;
        leaves.0 = None;
        Ok((self.handle(shared), true))
    }

    fn shared(&self, channel: ChannelId) -> Option<Arc<Shared>> {
        self.inner.rooms().get(&channel)?.shared.clone()
    }

    fn handle(&self, shared: Arc<Shared>) -> Room {
        Room {
            shared,
            voice: Arc::clone(&self.inner),
        }
    }
}

impl HearsVoice for Voice {
    fn heard(&self, news: VoiceNews) {
        let mut rooms = self.inner.rooms();
        let channel = match news {
            // Each room is told anew; what isn't told isn't so any more.
            VoiceNews::Connected => {
                rooms.values_mut().for_each(|known| known.news = None);
                return;
            }
            VoiceNews::Room { channel, .. } => {
                rooms.entry(channel).or_default().news = Some(news);
                channel
            }
            VoiceNews::Ended { channel, .. } => channel,
        };
        let shared = rooms.get(&channel).and_then(|known| known.shared.as_ref());
        if let Some(shared) = shared {
            shared.heard(news);
        }
    }
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rooms = self.inner.rooms();
        let states = rooms.iter().filter_map(|(channel, known)| {
            let shared = known.shared.as_ref()?;
            Some((*channel, *shared.state.borrow()))
        });
        f.debug_struct("Voice")
            .field("rooms", &states.collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Inner {
    fn rooms(&self) -> MutexGuard<'_, HashMap<ChannelId, Known>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Nobody can reach the bot's rooms any more: it leaves them.
impl Drop for Inner {
    fn drop(&mut self) {
        for known in self.rooms().values() {
            if let Some(shared) = &known.shared {
                shared.change(|wants| wants.leaving = true);
            }
        }
    }
}

/// Leaves the room when it's dropped, unless it was emptied before.
struct LeavesWhenDropped(Option<Arc<Shared>>);

impl Drop for LeavesWhenDropped {
    fn drop(&mut self) {
        if let Some(shared) = &self.0 {
            shared.change(|wants| wants.leaving = true);
        }
    }
}

/// A short sound with a little silence before and after.
struct Quietly {
    before: u32,
    sound: Option<Samples>,
    after: u32,
}

impl Quietly {
    fn around(sound: Samples) -> Quietly {
        Quietly {
            before: QUIET_FRAMES,
            sound: Some(sound),
            after: QUIET_FRAMES,
        }
    }
}

impl Source for Quietly {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        if self.before > 0 {
            self.before -= 1;
            return Fill::Full;
        }
        if let Some(sound) = &mut self.sound {
            match sound.fill(frame) {
                Fill::End => self.sound = None,
                filled => return filled,
            }
        }
        if self.after > 0 {
            self.after -= 1;
            return Fill::Full;
        }
        Fill::End
    }
}
