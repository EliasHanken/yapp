//! Sign-up ceilings for workspace sign-up links (beta slice 4, T51, T60): at most so many
//! accounts an hour by all workspaces' links together, and fewer by any one workspace's,
//! from any address: a raid from many addresses meets them even though each address is
//! limited too, and one busy workspace can't use up the hour for the others. The
//! operator's own invites (`issued_as = 'instance'`) count against neither, so a workspace
//! link can never lock the operator out of inviting.
//!
//! Only sign-ups that worked count: a place is held while one is attempted, and only once
//! the invite has been found usable, and given back unless it's kept, so a stranger
//! sending bad codes can't use up the hour for everyone else.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yapp_domain::WorkspaceId;

use crate::auth::RetryAfter;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The ceilings for workspace sign-up links.
#[derive(Debug)]
pub struct SignUpCeilings {
    all: Arc<SignUpCeiling>,
    per_workspace: usize,
    /// One per workspace whose link was found usable: only workspaces an instance admin
    /// allowed get here, so this stays as small as that list.
    each: Mutex<HashMap<WorkspaceId, Arc<SignUpCeiling>>>,
}

/// Places held for one sign-up by a workspace's link.
#[must_use]
pub struct Places([Held; 2]);

impl SignUpCeilings {
    /// At most `all` sign-ups an hour by every workspace's links together, and at most
    /// `per_workspace` by any one workspace's.
    pub fn new(all: usize, per_workspace: usize) -> SignUpCeilings {
        SignUpCeilings {
            all: SignUpCeiling::new(all, HOUR),
            per_workspace,
            each: Mutex::new(HashMap::new()),
        }
    }

    /// Hold a place for a sign-up by `workspace`'s link, or say how long until one frees
    /// up. Its own ceiling first, so a workspace at its limit takes no place from others.
    pub fn hold(&self, workspace: WorkspaceId) -> Result<Places, RetryAfter> {
        let own = Arc::clone(
            self.each
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(workspace)
                .or_insert_with(|| SignUpCeiling::new(self.per_workspace, HOUR)),
        );
        let own = own.hold()?;
        Ok(Places([own, self.all.hold()?]))
    }
}

impl Places {
    /// The sign-up worked: its places count for the rest of the hour.
    pub fn keep(self) {
        let [own, all] = self.0;
        own.keep();
        all.keep();
    }
}

#[derive(Debug)]
pub struct SignUpCeiling {
    max: usize,
    window: Duration,
    /// When each counted or held place was taken.
    taken: Mutex<VecDeque<(Instant, u64)>>,
    next: Mutex<u64>,
}

/// A place held for one sign-up: given back when dropped, unless [`Held::keep`] counts it.
#[must_use]
pub struct Held {
    ceiling: Arc<SignUpCeiling>,
    id: u64,
}

impl SignUpCeiling {
    pub fn new(max: usize, window: Duration) -> Arc<SignUpCeiling> {
        Arc::new(SignUpCeiling {
            max,
            window,
            taken: Mutex::new(VecDeque::new()),
            next: Mutex::new(0),
        })
    }

    /// Hold a place for a sign-up, or say how long until one frees up.
    pub fn hold(self: &Arc<Self>) -> Result<Held, RetryAfter> {
        let now = Instant::now();
        let mut taken = self.lock();
        while taken
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) >= self.window)
        {
            taken.pop_front();
        }
        if taken.len() >= self.max {
            let oldest = taken.front().map_or(now, |(t, _)| *t);
            let wait = self.window.saturating_sub(now.duration_since(oldest));
            return Err(RetryAfter(wait.as_secs().max(1)));
        }
        let id = {
            let mut next = self.next.lock().unwrap_or_else(|p| p.into_inner());
            *next += 1;
            *next
        };
        taken.push_back((now, id));
        Ok(Held {
            ceiling: Arc::clone(self),
            id,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(Instant, u64)>> {
        self.taken.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Held {
    /// The sign-up worked: its place counts for the rest of the window.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut taken = self.ceiling.lock();
        taken.retain(|(_, id)| *id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn only_kept_places_count() {
        let c = SignUpCeiling::new(2, HOUR);
        for _ in 0..10 {
            drop(c.hold().unwrap());
        }
        c.hold().unwrap().keep();
        c.hold().unwrap().keep();
        assert!(c.hold().is_err(), "two made this hour");
    }

    #[test]
    fn a_workspace_at_its_limit_takes_no_place_from_others() {
        let c = SignUpCeilings::new(3, 1);
        let (a, b) = (WorkspaceId::new(), WorkspaceId::new());
        c.hold(a).unwrap().keep();
        for _ in 0..5 {
            assert!(c.hold(a).is_err(), "a has had its one");
        }
        c.hold(b).unwrap().keep();
        c.hold(WorkspaceId::new()).unwrap().keep();
        assert!(c.hold(WorkspaceId::new()).is_err(), "three in all");
    }

    #[test]
    fn places_held_at_once_count_until_given_back() {
        let c = SignUpCeiling::new(1, HOUR);
        let first = c.hold().unwrap();
        assert!(c.hold().is_err(), "the one place is held");
        drop(first);
        assert!(c.hold().is_ok());
    }
}
