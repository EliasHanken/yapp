//! Where the shell meets its sounds: what it sees now, as a [`Moment`], and whether a
//! new message deserves a sound.

use gpui::Context;
use yapp_client_core::cache::MentionScope;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::http::UserDto;

use super::cues::{self, Arrival, Moment, Seat};
use crate::shell::Shell;

impl Shell {
    /// Voice, a call or a ring changed: play what that calls for.
    pub(crate) fn observe_sounds(&mut self, cx: &mut Context<Self>) {
        let moment = self.sound_moment();
        self.sounds.observe(moment, &self.client);
        self.schedule_sound_tick(cx);
    }

    /// Nothing tells the caller when to ring back or that nobody answered: wake up
    /// when the sounds next have something to do.
    fn schedule_sound_tick(&mut self, cx: &mut Context<Self>) {
        let Some(when) = self.sounds.next_tick() else {
            self.call_timeout = None;
            return;
        };
        let wait = when.saturating_duration_since(std::time::Instant::now());
        self.call_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                s.sounds.tick(&s.client);
                s.schedule_sound_tick(cx);
            });
        }));
    }

    fn sound_moment(&self) -> Moment {
        let client = &self.client;
        let me = client.user().id;
        let seat = client.voice_here().map(|channel| Seat {
            channel,
            rings: (self.directs.iter().find(|d| d.id == channel))
                .map_or(0, |d| rung(&d.others, |u| client.is_blocked(u))),
            // After the server restarted they come back one by one: nobody left, or joined.
            others: client.voice_complete().then(|| {
                (client.voice_in(channel).into_iter())
                    .map(|s| s.user_id)
                    .filter(|u| *u != me)
                    .collect()
            }),
            declined: client.declined_in(channel).into_iter().collect(),
        });
        Moment {
            ringing: client.incoming_calls().iter().map(|c| c.channel).collect(),
            seat,
            moved: client.moved_you().is_some(),
            left_unseen: !self.window_active && client.left_alone().is_some(),
            choice: client.voice_choice(),
        }
    }

    /// Messages arrived in `channel`, which had `unread_before` unread: a sound if
    /// they're for you and you're elsewhere.
    pub(crate) fn message_sound(&mut self, channel: ChannelId, unread_before: u32) {
        let more_unread = self.unread_of(channel) > unread_before;
        if !self.sounds.is_audible() || self.window_active || !more_unread {
            return;
        }
        let (direct, muted) = self.direct_and_muted(channel);
        let arrival = Arrival {
            focused: self.window_active,
            more_unread,
            direct,
            muted,
            // Only looked up when it matters: a conversation you haven't muted sounds
            // anyway.
            mentions_you: (!direct || muted) && self.unread_mention_in(channel),
            silent: self.newest_is_silent(channel),
            unfollowed_thread: false,
        };
        if cues::message_deserves_sound(arrival) {
            self.sounds.message(&self.client);
        }
    }

    /// After the thread under `root` in `channel` changed, which had `unread_before`
    /// unread replies: a sound if a followed thread has a new reply for you.
    pub(crate) fn thread_sound(&mut self, channel: ChannelId, root: MessageId, unread_before: u32) {
        let more_unread = self.followed.of(root) > unread_before;
        if !self.sounds.is_audible() || self.window_active || !more_unread {
            return;
        }
        let (direct, muted) = self.direct_and_muted(channel);
        let newest = (self.client.open_thread(channel, root).ok())
            .and_then(|v| v.rows(v.len().saturating_sub(1)..v.len()).ok())
            .and_then(|rows| rows.into_iter().next());
        let arrival = Arrival {
            focused: self.window_active,
            more_unread,
            direct,
            muted,
            mentions_you: (!direct || muted) && self.new_mention_in_thread(root),
            silent: newest.is_some_and(|m| m.silent),
            unfollowed_thread: !self.followed.follows(root),
        };
        if cues::message_deserves_sound(arrival) {
            self.sounds.message(&self.client);
        }
    }

    /// Whether the newest reply mentioning you in the thread under `root` is news: not
    /// noted before nor seen.
    fn new_mention_in_thread(&mut self, root: MessageId) -> bool {
        let newest = self.client.newest_mention_in(MentionScope::Thread(root));
        let Some(mention) = newest.ok().flatten() else {
            return false;
        };
        self.sounds.note_mention(Some(mention.message.local_id))
    }

    /// Whether `channel` is a direct or group conversation, and whether you muted it.
    fn direct_and_muted(&self, channel: ChannelId) -> (bool, bool) {
        match self.directs.iter().find(|d| d.id == channel) {
            Some(d) => (true, d.muted),
            None => {
                let muted = (self.workspaces.iter().flat_map(|w| &w.channels))
                    .find(|c| c.id == channel)
                    .is_some_and(|c| c.muted);
                (false, muted)
            }
        }
    }

    /// Whether the newest of others' unread messages in `channel` was sent silently.
    fn newest_is_silent(&self, channel: ChannelId) -> bool {
        let read_to = self.client.read_up_to(channel).unwrap_or_default();
        (self.client.others_messages_after(channel, read_to, 1).ok())
            .and_then(|newest| newest.into_iter().next())
            .is_some_and(|m| m.silent)
    }

    /// Whether the newest message mentioning you in `channel` (its own messages) is
    /// unread and news: not noted before nor seen (see [`Self::note_mentions_seen`]).
    fn unread_mention_in(&mut self, channel: ChannelId) -> bool {
        // The channel's own newest: a newer one in a thread doesn't hide it.
        let newest = self
            .client
            .newest_mention_in(MentionScope::Channel(channel));
        let Some(mention) = newest.ok().flatten() else {
            return false;
        };
        let read_to = self.client.read_up_to(channel).unwrap_or_default();
        let unread = mention.message.seq > Some(read_to);
        unread && self.sounds.note_mention(Some(mention.message.local_id))
    }

    /// Leaving the window: mentions so far were seen (or could have been), so only
    /// later ones get a sound.
    pub(crate) fn note_mentions_seen(&mut self) {
        if !self.sounds.is_audible() {
            return;
        }
        let newest = self.newest_mention().map(|m| m.message.local_id);
        self.sounds.mentions_seen_up_to(newest);
    }

    fn newest_mention(&self) -> Option<yapp_client_core::cache::Mention> {
        self.client.mentions(1).ok()?.into_iter().next()
    }
}

/// How many of a conversation's `others` its call rings: not those you blocked, as
/// the server doesn't ring them and their declines don't reach you.
fn rung(others: &[UserDto], blocked: impl Fn(UserId) -> bool) -> usize {
    others.iter().filter(|u| !blocked(u.id)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.into(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn a_call_rings_everyone_but_those_you_blocked() {
        let people = [person("a"), person("b"), person("c")];
        let blocked = people[1].id;
        assert_eq!(rung(&people, |u| u == blocked), 2);
        assert_eq!(rung(&people, |_| false), 3);
    }
}
