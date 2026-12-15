//! Where the shell meets its sounds: what it sees now, as a [`Moment`], and whether a
//! new message deserves a sound.

use gpui::Context;
use yapp_domain::ChannelId;

use super::cues::{self, Arrival, Moment, Seat};
use crate::shell::Shell;

impl Shell {
    /// Voice, a call or a ring changed: play what that calls for.
    pub(crate) fn observe_sounds(&mut self, cx: &mut Context<Self>) {
        let moment = self.sound_moment();
        if self.sounds.observe(moment, &self.client) {
            // Nothing tells the caller that nobody answered: check when the server
            // would have given up.
            self.call_timeout = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(cues::RING_TIMEOUT).await;
                let _ = this.update(cx, |s, _| s.sounds.tick(&s.client));
            }));
        }
    }

    fn sound_moment(&self) -> Moment {
        let client = &self.client;
        let me = client.user().id;
        let seat = client.voice_here().map(|channel| Seat {
            channel,
            rings: self
                .directs
                .iter()
                .find(|d| d.id == channel)
                .map_or(0, |d| d.others.len()),
            others: client
                .voice_in(channel)
                .into_iter()
                .map(|s| s.user_id)
                .filter(|u| *u != me)
                .collect(),
            declined: client.declined_in(channel).into_iter().collect(),
        });
        Moment {
            ringing: client.incoming_calls().iter().map(|c| c.channel).collect(),
            seat,
            choice: client.voice_choice(),
        }
    }

    /// Messages arrived in `channel`, which had `unread_before` unread: a sound if
    /// they're for you and you're elsewhere.
    pub(crate) fn message_sound(&mut self, channel: ChannelId, unread_before: u32) {
        let more_unread = self.unread_of(channel) > unread_before;
        if self.window_active || !more_unread {
            return;
        }
        let direct = self.directs.iter().find(|d| d.id == channel);
        let muted = match direct {
            Some(d) => d.muted,
            None => (self.workspaces.iter().flat_map(|w| &w.channels))
                .find(|c| c.id == channel)
                .is_some_and(|c| c.muted),
        };
        let arrival = Arrival {
            focused: self.window_active,
            more_unread,
            direct: direct.is_some(),
            muted,
            // Only looked up when it matters: a conversation you haven't muted sounds
            // anyway.
            mentions_you: (direct.is_none() || muted) && self.unread_mention_in(channel),
        };
        if cues::message_deserves_sound(arrival) {
            self.sounds.message(&self.client);
        }
    }

    /// Whether the newest message mentioning you is in `channel`, unread, and hasn't
    /// had its sound yet.
    fn unread_mention_in(&mut self, channel: ChannelId) -> bool {
        let Ok(newest) = self.client.mentions(1) else {
            return false;
        };
        let Some(mention) = newest.into_iter().next() else {
            return false;
        };
        let read_to = self.client.read_up_to(channel).unwrap_or_default();
        let unread = mention.channel_id == channel && mention.message.seq > Some(read_to);
        unread && self.sounds.first_time_for(mention.message.local_id)
    }
}
