//! A media server that isn't there, for the tests of a bot (feature `testing`): [`Ears`] keeps
//! what the bot sent. The YAPP server is still a real one, or one the test makes up.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yapp_bot::Client;
use yapp_protocol::bot_voice::SpeakPass;

use crate::media::{Connected, Line, LineNews, Loss, Media};
use crate::sound::Frame;
use crate::voice::Voice;

/// Hears everything the bot sends.
#[derive(Clone, Default)]
pub struct Ears {
    heard: Arc<Mutex<Heard>>,
}

// Some of it is for the kit's own tests.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Default)]
pub(crate) struct Heard {
    pub frames: Vec<(Instant, Frame)>,
    /// Connections made so far, and those that are open.
    pub connected: usize,
    pub open: usize,
    /// The most that were open at once.
    pub most: usize,
    /// What the next connections come to; after these, they work.
    pub next: Vec<Next>,
    news: Option<mpsc::UnboundedSender<LineNews>>,
}

// The kit's own tests make these.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Next {
    Fails(String),
    Hangs,
}

impl Ears {
    /// The bot's voice, heard by these ears instead of a room.
    pub fn voice(&self, client: &Client) -> Voice {
        Voice::with(Arc::new(client.clone()), Arc::new(self.clone()))
    }

    /// All that was sent so far: 48 kHz stereo. While nothing plays, nothing is.
    pub fn heard(&self) -> Vec<i16> {
        let heard = self.lock();
        heard.frames.iter().flat_map(|(_, frame)| *frame).collect()
    }

    /// How many times the bot connected.
    pub fn connected(&self) -> usize {
        self.lock().connected
    }

    /// Lose the bot's connection.
    pub fn lose(&self) {
        self.tell(LineNews::Lost(Loss::Broken));
    }

    pub(crate) fn tell(&self, news: LineNews) {
        if let Some(to) = &self.lock().news {
            let _ = to.send(news);
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Ears {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_struct("Ears")
            .field("frames", &self.lock().frames.len()))
        .finish()
    }
}

#[async_trait]
impl Media for Ears {
    async fn connect(&self, _: &SpeakPass) -> Result<Connected, String> {
        let next = {
            let mut heard = self.lock();
            match heard.next.is_empty() {
                true => None,
                false => Some(heard.next.remove(0)),
            }
        };
        match next {
            Some(Next::Fails(why)) => return Err(why),
            Some(Next::Hangs) => std::future::pending().await,
            None => {}
        }
        let (tell, news) = mpsc::unbounded_channel();
        let mut heard = self.lock();
        heard.connected += 1;
        heard.open += 1;
        heard.most = heard.most.max(heard.open);
        heard.news = Some(tell);
        let line = Box::new(Listening(self.clone()));
        Ok(Connected { line, news })
    }
}

struct Listening(Ears);

#[async_trait]
impl Line for Listening {
    fn send(&mut self, frame: &Frame) {
        self.0.lock().frames.push((Instant::now(), *frame));
    }

    async fn close(self: Box<Self>) {}
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.lock().open -= 1;
    }
}
