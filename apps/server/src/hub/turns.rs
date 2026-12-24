//! Telling a whole workspace, or a crowd in a channel, to fetch something again, a few people at a time: every
//! app asks the server the moment it hears, so all at once would be a rush.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;

use super::{Audience, Hub};

/// How many people are told at once, and how long the next ones wait. A small workspace
/// hears at once; of a thousand people online, the last after twenty seconds. Each asks
/// for who is in the open channel too, which in a big workspace is the costly part.
const AT_ONCE: usize = 25;
const PAUSE: Duration = Duration::from_millis(500);

/// The same for who's in one channel, when each only asks for a short list.
const THERE_AT_ONCE: usize = 100;

/// Call `tell` with `people`, `at_once` of them at a time and `pause` between.
async fn in_turns(people: &[UserId], at_once: usize, pause: Duration, tell: impl Fn(&[UserId])) {
    for (n, turn) in people.chunks(at_once).enumerate() {
        if n > 0 {
            tokio::time::sleep(pause).await;
        }
        tell(turn);
    }
}

impl Hub {
    /// [`Hub::directory_changed`] for a whole workspace, a few people at a time, where
    /// nobody waits for it. Returns at once. Who connects meanwhile reads the list then.
    pub fn directory_changed_in_turns(self: &Arc<Self>, users: Vec<UserId>) {
        let hub = self.clone();
        tokio::spawn(async move { hub.tell_in_turns(users).await });
    }

    /// [`Self::directory_changed_in_turns`], returning when all of them were told.
    pub(crate) async fn tell_in_turns(&self, users: Vec<UserId>) {
        let online: Vec<UserId> = {
            let inner = self.read();
            let online = |user: &UserId| inner.by_user.contains_key(user);
            users.into_iter().filter(online).collect()
        };
        in_turns(&online, AT_ONCE, PAUSE, |turn| self.directory_changed(turn)).await;
    }

    /// Those subscribed to `channel` whom `audience` admits.
    fn people_in(&self, channel: ChannelId, audience: Audience) -> BTreeSet<UserId> {
        let inner = self.read();
        let conns = inner.by_channel.get(&channel).into_iter().flatten();
        conns
            .filter(|(_, conn)| audience.admits(conn))
            .filter_map(|(id, _)| Some(inner.conns.get(id)?.user))
            .collect()
    }

    /// Whether [`Self::publish_in_turns`] takes more than one.
    pub fn is_crowd(&self, channel: ChannelId, audience: Audience) -> bool {
        let conns = (self.read().by_channel.get(&channel)).map_or(0, |conns| conns.len());
        conns > THERE_AT_ONCE && self.people_in(channel, audience).len() > THERE_AT_ONCE
    }

    /// [`Hub::publish_to`] with a `frame` that has everyone ask the server something: a few
    /// people at a time. Whoever lost the channel by their turn hears nothing.
    pub async fn publish_in_turns(
        &self,
        channel: ChannelId,
        frame: &ServerFrame,
        audience: Audience,
    ) {
        let people: Vec<UserId> = self.people_in(channel, audience).into_iter().collect();
        in_turns(&people, THERE_AT_ONCE, PAUSE, |turn| {
            self.publish_to_people(channel, turn, frame, audience);
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Instant;

    use super::*;

    #[tokio::test]
    async fn a_few_people_hear_at_a_time_and_everybody_once() {
        let people: Vec<UserId> = (0..7).map(|_| UserId::new()).collect();
        let (told, began) = (RefCell::new(Vec::new()), Instant::now());
        let pause = Duration::from_millis(20);
        in_turns(&people, 3, pause, |turn| {
            told.borrow_mut().push((turn.to_vec(), began.elapsed()));
        })
        .await;
        let told = told.into_inner();
        let sizes: Vec<usize> = told.iter().map(|(turn, _)| turn.len()).collect();
        assert_eq!(sizes, [3, 3, 1]);
        for (n, (_, at)) in (0..).zip(&told) {
            assert!(*at >= pause * n, "turn {n} at {at:?}");
        }
        let everybody: Vec<UserId> = told.into_iter().flat_map(|(turn, _)| turn).collect();
        assert_eq!(everybody, people);
    }

    #[tokio::test]
    async fn a_small_workspace_doesnt_wait() {
        let people = [UserId::new(), UserId::new()];
        let told = RefCell::new(0);
        let wait = in_turns(&people, 2, Duration::from_secs(3600), |turn| {
            *told.borrow_mut() += turn.len();
        });
        let done = tokio::time::timeout(Duration::from_secs(5), wait).await;
        assert!(done.is_ok(), "nothing follows the last turn");
        assert_eq!(told.into_inner(), 2);
    }
}
