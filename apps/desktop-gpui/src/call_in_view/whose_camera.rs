//! Whose camera the call's small picture shows: whoever talks, without jumping (issue #1026).
//!
//! It goes to someone else once they've talked for [`TALKS`], pauses between words and all,
//! while the one it shows is quiet, and at most every [`STAYS`]. While it's quiet, whoever
//! spoke last stays. A camera that goes off leaves its person's face there for [`FACE_FOR`].

use std::time::{Duration, Instant};

use yapp_domain::UserId;

/// How long someone talks before the picture goes to them: a cough or a "yes" is shorter.
const TALKS: Duration = Duration::from_millis(1500);
/// A pause no longer than this is part of talking. Client-core adds 0.3 s of its own.
const PAUSE: Duration = Duration::from_millis(700);
/// The least the picture stays with someone.
const STAYS: Duration = Duration::from_secs(4);
/// How long there's a face where a camera went off, in case it comes back.
const FACE_FOR: Duration = Duration::from_secs(3);

/// What the picture is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Camera(UserId),
    /// Their camera went off just now.
    Face(UserId),
}

/// The others in the call, without those you blocked.
#[derive(Debug, Default)]
pub(super) struct Others {
    pub there: Vec<UserId>,
    /// Those of them with their camera on, as the room lists them.
    pub on: Vec<UserId>,
}

#[derive(Debug)]
struct Talk {
    user: UserId,
    began: Instant,
    /// Since when they're quiet, if they are.
    quiet: Option<Instant>,
}

impl Talk {
    fn goes_on(&self, now: Instant) -> bool {
        self.quiet.is_none_or(|quiet| now < quiet + PAUSE)
    }
}

#[derive(Debug)]
struct Shown {
    user: UserId,
    since: Instant,
    /// When their camera went off, if it did.
    off: Option<Instant>,
}

#[derive(Debug, Default)]
pub(super) struct WhoseCamera {
    talks: Vec<Talk>,
    shown: Option<Shown>,
}

impl WhoseCamera {
    /// `speaking` speak now, and nobody else.
    pub(super) fn hear(&mut self, speaking: &[UserId], now: Instant) {
        for talk in &mut self.talks {
            match speaking.contains(&talk.user) {
                true if talk.goes_on(now) => talk.quiet = None,
                true => (talk.began, talk.quiet) = (now, None),
                false => {
                    talk.quiet.get_or_insert(now);
                }
            }
        }
        for user in speaking {
            if !self.talks.iter().any(|talk| talk.user == *user) {
                self.talks.push(Talk {
                    user: *user,
                    began: now,
                    quiet: None,
                });
            }
        }
    }

    /// The picture isn't there. Who talks is heard on.
    pub(super) fn rest(&mut self) {
        self.shown = None;
    }

    /// In no call any more, or another one.
    pub(super) fn forget(&mut self) {
        *self = WhoseCamera::default();
    }

    /// Since when it's the one it shows.
    pub(super) fn since(&self) -> Option<Instant> {
        self.shown.as_ref().map(|shown| shown.since)
    }

    /// What it shows from `now` on. `still`: nobody sees it now, so it goes to nobody else
    /// because they talk.
    pub(super) fn look(&mut self, others: &Others, still: bool, now: Instant) -> Option<Look> {
        self.talks.retain(|talk| others.there.contains(&talk.user));
        if let Some(shown) = &mut self.shown {
            let user = shown.user;
            if others.on.contains(&user) {
                shown.off = None;
                let next = (!still).then(|| self.takes_over(others, now)).flatten();
                return self.goes_to(next.unwrap_or(user), now);
            }
            let off = *shown.off.get_or_insert(now);
            if others.there.contains(&user) && now < off + FACE_FOR {
                return Some(Look::Face(user));
            }
            self.shown = None;
        }
        self.goes_to(self.first(others, now)?, now)
    }

    fn goes_to(&mut self, user: UserId, now: Instant) -> Option<Look> {
        if self.shown.as_ref().is_none_or(|shown| shown.user != user) {
            self.shown = Some(Shown {
                user,
                since: now,
                off: None,
            });
        }
        Some(Look::Camera(user))
    }

    /// Who it begins with: whoever has talked longest now, else spoke last, else the first.
    fn first(&self, others: &Others, now: Instant) -> Option<UserId> {
        let with = self.talks.iter().filter(|t| others.on.contains(&t.user));
        let last = with.max_by_key(|talk| {
            let ago = now.saturating_duration_since(talk.began);
            // Later is more, and among those who talk now, longer is.
            (talk.quiet.is_none(), talk.quiet, ago)
        });
        last.map(|talk| talk.user)
            .or_else(|| others.on.first().copied())
    }

    /// Who may take it over from the one it shows, and from when on, if nothing changes.
    fn waiting(&self, others: &Others) -> impl Iterator<Item = (UserId, Instant)> {
        let shown = self.shown.as_ref().filter(|shown| shown.off.is_none());
        // While the one it shows talks too, it stays.
        let free = shown.and_then(|shown| {
            let talk = self.talks.iter().find(|talk| talk.user == shown.user);
            let quiet = match talk {
                Some(talk) => talk.quiet? + PAUSE,
                None => shown.since,
            };
            Some((shown.user, quiet.max(shown.since + STAYS)))
        });
        free.into_iter().flat_map(move |(user, free)| {
            let talks = self.talks.iter().filter(move |talk| {
                talk.quiet.is_none() && talk.user != user && others.on.contains(&talk.user)
            });
            talks.map(move |talk| (talk.user, free.max(talk.began + TALKS)))
        })
    }

    /// Of several, whoever began first.
    fn takes_over(&self, others: &Others, now: Instant) -> Option<UserId> {
        let ready = self.waiting(others).filter(|(_, from)| *from <= now);
        let began = |user: &UserId| {
            let talk = self.talks.iter().find(|talk| talk.user == *user);
            talk.map(|talk| talk.began)
        };
        ready.map(|(user, _)| user).min_by_key(began)
    }

    /// When to look again, if nobody says anything new.
    pub(super) fn next(&self, others: &Others) -> Option<Instant> {
        let off = self.shown.as_ref().and_then(|shown| shown.off);
        let over = self.waiting(others).map(|(_, from)| from).min();
        off.map(|off| off + FACE_FOR).or(over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What happens, and when, in tenths of a second.
    enum Does {
        /// These speak from now on, and nobody else.
        Speak(&'static [usize]),
        /// These have their camera on.
        On(&'static [usize]),
        /// These are in the call.
        There(&'static [usize]),
        /// The picture isn't there, for a share is.
        Share,
        /// And is again.
        NoShare,
    }
    use Does::*;

    /// `C(0)`: the camera of the first; `F(0)`: their face.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Sees {
        C(usize),
        F(usize),
        Nothing,
    }
    use Sees::*;

    /// Whether what's seen after `does` is `sees`, for each time in it: from one to the next
    /// it's the same. It's looked at only when something happens, and when `next` says.
    fn plays(name: &str, does: &[(u64, Does)], sees: &[(u64, Sees)]) {
        let users: Vec<UserId> = (0..4).map(|_| UserId::new()).collect();
        let named = |these: &[usize]| these.iter().map(|n| users[*n]).collect::<Vec<_>>();
        let start = Instant::now();
        let mut others = Others {
            there: users.clone(),
            on: users[..3].to_vec(),
        };
        let mut whose = WhoseCamera::default();
        let mut share = false;
        let mut wakes = Some(start);
        let mut shown = Nothing;
        for tenth in 0..=sees.last().unwrap().0 {
            let now = start + Duration::from_millis(tenth * 100);
            let mut news = wakes.is_some_and(|wakes| wakes <= now);
            for (_, does) in does.iter().filter(|(at, _)| *at == tenth) {
                news = true;
                match does {
                    Speak(these) => whose.hear(&named(these), now),
                    On(these) => others.on = named(these),
                    There(these) => {
                        others.there = named(these);
                        others.on.retain(|user| others.there.contains(user));
                    }
                    Share => share = true,
                    NoShare => share = false,
                }
            }
            if news {
                let nth = |user| users.iter().position(|u| *u == user).unwrap();
                shown = match share {
                    true => {
                        whose.rest();
                        Nothing
                    }
                    false => match whose.look(&others, false, now) {
                        Some(Look::Camera(user)) => C(nth(user)),
                        Some(Look::Face(user)) => F(nth(user)),
                        None => Nothing,
                    },
                };
                wakes = whose.next(&others);
                assert!(wakes.is_none_or(|wakes| wakes > now), "{name}: at {tenth}");
            }
            let from = sees.iter().rev().find(|(at, _)| *at <= tenth);
            assert_eq!(shown, from.unwrap().1, "{name}: at {tenth}");
        }
    }

    #[test]
    fn it_goes_to_whoever_talks_and_doesnt_jump() {
        plays("nobody speaks: the first", &[], &[(0, C(0)), (99, C(0))]);
        plays(
            "someone speaks at once: theirs",
            &[(0, Speak(&[2]))],
            &[(0, C(2)), (99, C(2))],
        );
        plays(
            "another one talks for a while",
            &[(50, Speak(&[1]))],
            &[(0, C(0)), (65, C(1)), (200, C(1))],
        );
        plays(
            "a cough, and a short yes",
            &[
                (50, Speak(&[1])),
                (54, Speak(&[])),
                (80, Speak(&[2])),
                (90, Speak(&[])),
            ],
            &[(0, C(0)), (200, C(0))],
        );
        plays(
            "coughs with long pauses never add up",
            &[
                (50, Speak(&[1])),
                (58, Speak(&[])),
                (68, Speak(&[1])),
                (76, Speak(&[])),
                (86, Speak(&[1])),
                (94, Speak(&[])),
            ],
            &[(0, C(0)), (200, C(0))],
        );
        plays(
            "pauses between words are part of talking",
            &[
                (50, Speak(&[1])),
                (56, Speak(&[])),
                (60, Speak(&[1])),
                (80, Speak(&[])),
            ],
            &[(0, C(0)), (65, C(1)), (300, C(1))],
        );
        plays(
            "not back at once, but after four seconds",
            &[(50, Speak(&[1])), (70, Speak(&[0]))],
            &[(0, C(0)), (65, C(1)), (105, C(0)), (200, C(0))],
        );
        plays(
            "two talk over each other: it stays",
            &[(50, Speak(&[0, 1])), (150, Speak(&[1]))],
            // Once the first is quiet for longer than a pause.
            &[(0, C(0)), (157, C(1)), (300, C(1))],
        );
        // By turns within a second: with short turns one of them gets it and keeps it, and
        // with longer ones nobody talks for long enough.
        let turns = |each: u64| {
            let who: [&[usize]; 2] = [&[1], &[2]];
            let turn = move |n: u64| (50 + n * each, Speak(who[(n % 2) as usize]));
            (0..20).map(turn).collect::<Vec<_>>()
        };
        plays(
            "two by turns, half a second each",
            &turns(5),
            &[(0, C(0)), (70, C(1)), (150, C(1))],
        );
        plays(
            "two by turns, nine tenths each",
            &turns(9),
            &[(0, C(0)), (230, C(0))],
        );
        plays(
            "two others talk over each other: whoever began, and no change after",
            &[(50, Speak(&[2])), (52, Speak(&[1, 2]))],
            &[(0, C(0)), (65, C(2)), (300, C(2))],
        );
        plays(
            "who talks has no camera: the last one stays",
            &[(50, Speak(&[3]))],
            &[(0, C(0)), (200, C(0))],
        );
        plays(
            "and it's theirs once they turn it on",
            &[(50, Speak(&[3])), (100, On(&[0, 1, 2, 3]))],
            &[(0, C(0)), (100, C(3)), (200, C(3))],
        );
    }

    #[test]
    fn it_goes_on_when_a_camera_or_its_person_goes() {
        plays(
            "a camera goes off: their face, then who spoke last",
            &[(10, Speak(&[2])), (15, Speak(&[])), (50, On(&[1, 2]))],
            &[(0, C(0)), (50, F(0)), (80, C(2)), (200, C(2))],
        );
        plays(
            "it comes back in time",
            &[(50, On(&[1, 2])), (70, On(&[0, 1, 2]))],
            &[(0, C(0)), (50, F(0)), (70, C(0)), (200, C(0))],
        );
        plays(
            "the last camera goes off: their face, then nothing",
            &[(50, On(&[]))],
            &[(0, C(0)), (50, F(0)), (80, Nothing), (200, Nothing)],
        );
        plays(
            "someone leaves, or you block them: gone at once",
            &[(50, There(&[1, 2, 3]))],
            &[(0, C(0)), (50, C(1)), (200, C(1))],
        );
        plays(
            "blocked with the camera off already",
            &[(50, On(&[1])), (60, There(&[1, 2, 3]))],
            &[(0, C(0)), (50, F(0)), (60, C(1)), (200, C(1))],
        );
        plays(
            "nobody has a camera on, then one does",
            &[(0, On(&[])), (50, On(&[1]))],
            &[(0, Nothing), (50, C(1)), (200, C(1))],
        );
        plays(
            "a share begins and ends: then whoever spoke last",
            &[
                (30, Share),
                (50, Speak(&[1])),
                (54, Speak(&[])),
                (90, NoShare),
            ],
            &[(0, C(0)), (30, Nothing), (90, C(1)), (200, C(1))],
        );
    }

    /// Hidden or under a dialog it waits, but doesn't keep someone who's gone.
    #[test]
    fn unseen_it_stays_with_who_it_has() {
        let (a, b) = (UserId::new(), UserId::new());
        let mut others = Others {
            there: vec![a, b],
            on: vec![a, b],
        };
        let start = Instant::now();
        let later = start + Duration::from_secs(20);
        let mut whose = WhoseCamera::default();
        assert_eq!(whose.look(&others, true, start), Some(Look::Camera(a)));
        whose.hear(&[b], start);
        assert_eq!(whose.look(&others, true, later), Some(Look::Camera(a)));
        assert_eq!(whose.look(&others, false, later), Some(Look::Camera(b)));
        others.there = vec![a];
        others.on = vec![a];
        assert_eq!(whose.look(&others, true, later), Some(Look::Camera(a)));
    }
}
