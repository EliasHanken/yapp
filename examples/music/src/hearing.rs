//! What the server says of voice rooms goes to the voice kit, and the page is drawn again once
//! others see a room than before: it may have to stop naming it, or may begin to.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use yapp_bot::types::ChannelId;
use yapp_bot::{HearsVoice, Panel, VoiceNews};
use yapp_bot_voice::Voice;

#[derive(Clone)]
pub struct Hearing {
    voice: Voice,
    panel: Panel,
    seen: Arc<Mutex<Seen>>,
}

/// Whether everybody sees each room, as it was told last.
#[derive(Default)]
struct Seen(HashMap<ChannelId, bool>);

impl Hearing {
    pub fn new(voice: &Voice, panel: &Panel) -> Hearing {
        Hearing {
            voice: voice.clone(),
            panel: panel.clone(),
            seen: Arc::default(),
        }
    }
}

impl HearsVoice for Hearing {
    fn heard(&self, news: VoiceNews) {
        self.voice.heard(news);
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.changes(news) {
            self.panel.changed_everywhere();
        }
    }
}

impl Seen {
    /// Whether the page may be another after `news`.
    fn changes(&mut self, news: VoiceNews) -> bool {
        match news {
            // Each room is told anew, and one that's gone isn't.
            VoiceNews::Connected => {
                self.0.clear();
                true
            }
            VoiceNews::Room {
                channel, everyone, ..
            } => self.0.insert(channel, everyone) != Some(everyone),
            VoiceNews::Ended { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_drawn_again_when_others_see_a_room_and_not_when_somebody_listens() {
        let channel = ChannelId::new();
        let room = |listened, everyone| VoiceNews::Room {
            channel,
            allowed: true,
            anyone: true,
            listened,
            everyone,
        };
        let mut seen = Seen::default();
        let told = [
            (VoiceNews::Connected, true),
            (room(false, true), true),
            (room(true, true), false),
            (room(true, false), true),
            (room(false, false), false),
            (room(false, true), true),
            // Away meanwhile: what it was before doesn't count.
            (VoiceNews::Connected, true),
            (room(false, true), true),
        ];
        for (n, (news, changes)) in told.into_iter().enumerate() {
            assert_eq!(seen.changes(news), changes, "{n}");
        }
    }
}
