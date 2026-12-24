//! Telling a whole workspace to fetch something again, a few people at a time: every
//! app asks the server the moment it hears, so all at once would be a rush.

use std::sync::Arc;
use std::time::Duration;

use yapp_domain::UserId;

use super::Hub;

/// How many people are told at once, and how long the next ones wait. A small workspace
/// hears at once; of a thousand people online, the last after twenty seconds. Each asks
/// for who is in the open channel too, which in a big workspace is the costly part.
const AT_ONCE: usize = 25;
const PAUSE: Duration = Duration::from_millis(500);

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
