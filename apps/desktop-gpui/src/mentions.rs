//! Mentions in the desktop app: who can read the open channel, fetched for the `@`
//! suggestions in the composer (matched by the composer's action engine, see
//! `suggestions.rs`) and for the people on apps' cards (`app_nodes.rs`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::Context;
use yapp_domain::{ChannelId, UserId};

use crate::shell::Shell;

/// How often people a card names and we don't know may have us fetch the list again.
const ASK_EVERY: Duration = Duration::from_secs(30);

/// The fetches of who can read each channel. One at a time for a channel, so an older
/// answer never replaces a newer one, whoever asks and however often.
#[derive(Default)]
pub(crate) struct PeopleFetches(HashMap<ChannelId, Fetch>);

#[derive(Default)]
struct Fetch {
    running: bool,
    /// Asked for while one was running, whose answer may be from before that.
    again: bool,
    /// People we didn't know, asked about since the list last changed: asking again for
    /// the same ones would change nothing.
    asked: HashSet<UserId>,
    asked_at: Option<Instant>,
}

impl PeopleFetches {
    /// `channel`'s people are wanted: whether to fetch them now. If a fetch is running,
    /// another follows it.
    fn wanted(&mut self, channel: ChannelId) -> bool {
        let fetch = self.0.entry(channel).or_default();
        fetch.again = fetch.running;
        !std::mem::replace(&mut fetch.running, true)
    }

    /// A card in `channel` names `unknown`, whom our list doesn't have; they may have
    /// joined since. Whether to fetch it now.
    fn unknown_named(&mut self, channel: ChannelId, unknown: &[UserId], now: Instant) -> bool {
        let fetch = self.0.entry(channel).or_default();
        let lately = |at| now.duration_since(at) < ASK_EVERY;
        if fetch.running
            || fetch.asked_at.is_some_and(lately)
            || unknown.iter().all(|id| fetch.asked.contains(id))
        {
            return false;
        }
        fetch.asked.extend(unknown);
        fetch.asked_at = Some(now);
        fetch.running = true;
        true
    }

    /// `channel`'s fetch is over: whether to start another.
    fn done(&mut self, channel: ChannelId) -> bool {
        let fetch = self.0.entry(channel).or_default();
        fetch.running = false;
        std::mem::take(&mut fetch.again)
    }

    /// Who can read what may have changed: people we asked about in vain may be there now.
    fn changed(&mut self) {
        for fetch in self.0.values_mut() {
            fetch.asked.clear();
        }
    }
}

impl Shell {
    /// Fetch who can read `channel`, for suggestions. Kept from the last fetch meanwhile;
    /// without it there are no suggestions.
    pub(crate) fn load_channel_people(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if !self.fixture && self.people_fetches.wanted(channel) {
            self.fetch_channel_people(channel, cx);
        }
    }

    /// A card in `channel` names `unknown`, whom our list doesn't have.
    pub(crate) fn unknown_people_named(
        &mut self,
        channel: ChannelId,
        unknown: &[UserId],
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if !self.fixture && self.people_fetches.unknown_named(channel, unknown, now) {
            self.fetch_channel_people(channel, cx);
        }
    }

    /// Who can read a channel may have changed: ask again, so a card doesn't name someone
    /// who left.
    pub(crate) fn channel_people_changed(&mut self, cx: &mut Context<Self>) {
        self.people_fetches.changed();
        if let Some(channel) = self.channel {
            self.load_channel_people(channel, cx);
        }
    }

    fn fetch_channel_people(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.channel_members(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(people)) => {
                        this.channel_people.insert(channel, people);
                        // A card may show some of them.
                        cx.notify();
                    }
                    Ok(Err(e)) => log::warn!("loading who can read a channel: {e}"),
                    Err(e) => log::warn!("loading who can read a channel: {e}"),
                }
                if this.people_fetches.done(channel) {
                    this.load_channel_people(channel, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channels_people_are_fetched_one_at_a_time() {
        let mut fetches = PeopleFetches::default();
        let (a, b) = (ChannelId::new(), ChannelId::new());
        assert!(fetches.wanted(a));
        assert!(fetches.wanted(b), "each channel on its own");
        assert!(!fetches.wanted(a), "one is on its way");
        assert!(!fetches.wanted(a));
        assert!(fetches.done(a), "that answer may be too old: once more");
        assert!(fetches.wanted(a));
        assert!(!fetches.done(a), "and no more");
    }

    /// A bot may change its card every second, with other ids each time.
    #[test]
    fn new_ids_on_a_card_fetch_the_people_at_most_every_half_minute() {
        let mut fetches = PeopleFetches::default();
        let (channel, start) = (ChannelId::new(), Instant::now());
        let mut fetched = 0;
        for second in 0..60 {
            let now = start + Duration::from_secs(second);
            if fetches.unknown_named(channel, &[UserId::new()], now) {
                fetched += 1;
                assert!(!fetches.unknown_named(channel, &[UserId::new()], now));
                assert!(!fetches.done(channel), "it isn't owed another");
            }
            // Others joining and leaving doesn't lift the limit.
            fetches.changed();
        }
        assert_eq!(fetched, 2);
    }

    #[test]
    fn someone_whos_nobody_here_is_asked_about_once() {
        let mut fetches = PeopleFetches::default();
        let (channel, nobody) = (ChannelId::new(), UserId::new());
        let start = Instant::now();
        assert!(fetches.unknown_named(channel, &[nobody], start));
        fetches.done(channel);
        let later = start + 10 * ASK_EVERY;
        assert!(!fetches.unknown_named(channel, &[nobody], later));
        // Until who can read the channel changed.
        fetches.changed();
        assert!(fetches.unknown_named(channel, &[nobody], later));
    }
}
