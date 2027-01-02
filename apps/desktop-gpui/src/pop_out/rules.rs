//! What may be popped out of your call, and when a popped-out tile goes away by itself,
//! as plain decisions. A tile outside the app shows no more than the call view would: it
//! never outlives the call, never shows someone you blocked, and never stands where your
//! own share would send it to everyone.

use std::collections::HashSet;

use gpui::{Pixels, Size};
use yapp_client_core::call::{ShareId, TileSize};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

/// The most tiles out at once: one for each corner of a display.
pub(crate) const MOST: usize = 4;

/// What a popped-out tile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    /// Someone in your call: their camera while it's drawn, else their picture.
    Person(UserId),
    /// A screen or window they share, which you watch.
    Share(ShareId),
}

impl Target {
    pub(crate) fn user(self) -> UserId {
        match self {
            Target::Person(user) => user,
            Target::Share(share) => share.user,
        }
    }
}

/// Your call on this device, as far as these rules care.
#[derive(Debug, Clone, Default)]
pub(crate) struct CallNow {
    /// You hold a seat in a call on this device.
    pub here: bool,
    /// Who is in it is known (the server isn't away).
    pub known: bool,
    pub me: Option<UserId>,
    /// Everyone in it, you among them; empty while unknown.
    pub seats: Vec<VoiceStateDto>,
    /// The shares you watch.
    pub watched: HashSet<ShareId>,
    /// Who of those in it, or in a tile, you blocked.
    pub blocked: HashSet<UserId>,
    /// Your own share may show a window this app opens now: a whole screen, where the
    /// system can't leave this app out of it.
    pub your_share_shows_windows: bool,
}

/// Why a popped-out tile isn't there any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gone {
    /// You aren't in a call on this device any more.
    CallOver,
    /// They left your call.
    Left,
    /// They stopped sharing.
    ShareOver,
    /// You stopped watching their share.
    NotWatched,
    /// You blocked them.
    Blocked,
    /// Your own share would show it to everyone watching.
    InYourShare,
}

/// Why `target`, popped out, must go away now, if it must. While who is in the call
/// isn't known (the server is away, your call goes on) nobody is taken to have left; what
/// you did yourself, blocking them or no longer watching, is known here all the same.
pub(crate) fn gone(target: Target, now: &CallNow) -> Option<Gone> {
    if !now.here {
        return Some(Gone::CallOver);
    }
    if now.your_share_shows_windows {
        return Some(Gone::InYourShare);
    }
    let user = target.user();
    if now.blocked.contains(&user) {
        return Some(Gone::Blocked);
    }
    if now.known {
        let Some(seat) = now.seats.iter().find(|seat| seat.user_id == user) else {
            return Some(Gone::Left);
        };
        if matches!(target, Target::Share(share) if seat.share(share.slot).is_none()) {
            return Some(Gone::ShareOver);
        }
    }
    let unwatched = matches!(target, Target::Share(share) if !now.watched.contains(&share));
    unwatched.then_some(Gone::NotWatched)
}

/// Why `target` can't be popped out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// It's you: your own picture and your own share stay in the app.
    Yours,
    /// It is out already.
    Out,
    /// [`MOST`] are out.
    Full,
    /// It would go away at once.
    Gone(Gone),
    /// Who is in your call isn't known just now (the server is away): nobody new is
    /// shown outside the app on the strength of what was true a while ago.
    Unknown,
}

/// Whether `target` may be popped out, beside those `out` already.
pub(crate) fn may_pop_out(target: Target, out: &[Target], now: &CallNow) -> Result<(), Refused> {
    if now.me == Some(target.user()) {
        return Err(Refused::Yours);
    }
    if out.contains(&target) {
        return Err(Refused::Out);
    }
    if let Some(why) = gone(target, now) {
        return Err(Refused::Gone(why));
    }
    if !now.known {
        return Err(Refused::Unknown);
    }
    if out.len() >= MOST {
        return Err(Refused::Full);
    }
    Ok(())
}

/// What could be popped out now, in the stage's order: the shares you watch, then the
/// people.
pub(crate) fn could_pop_out(out: &[Target], now: &CallNow) -> Vec<Target> {
    let users = || now.seats.iter().map(|seat| seat.user_id);
    (users().flat_map(ShareId::both).map(Target::Share))
        .chain(users().map(Target::Person))
        .filter(|target| may_pop_out(*target, out, now).is_ok())
        .collect()
}

/// The size to receive the camera of a tile of `size` points at, on a display of `scale`
/// pixels a point: what it covers there, so the media server sends the smallest layer
/// that fills it and no bigger one.
pub(crate) fn asked_size(size: Size<Pixels>, scale: f32) -> TileSize {
    let pixels = |points: Pixels| (f32::from(points) * scale).round().max(2.0) as u32;
    TileSize {
        width: pixels(size.width),
        height: pixels(size.height),
    }
}

/// The people whose tiles are `out`, each with the size of its own window in pixels
/// (`None`: its window can't be seen now, so nothing is asked for it). Shares go another way:
/// theirs is one picture for everybody.
pub(crate) fn cameras_asked(
    out: impl IntoIterator<Item = (Target, Option<TileSize>)>,
) -> impl Iterator<Item = (UserId, Option<TileSize>)> {
    out.into_iter().filter_map(|(target, size)| match target {
        Target::Person(user) => Some((user, size)),
        Target::Share(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use yapp_domain::ChannelId;
    use yapp_protocol::share::{ShareDto, ShareKind};

    use super::*;

    fn seat(user: UserId, room: ChannelId, sharing: bool) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: sharing.then_some(ShareDto {
                kind: Some(ShareKind::Screen),
                since: time::OffsetDateTime::UNIX_EPOCH,
                sound: false,
            }),
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }
    }

    /// You, Ada who shares (and you watch it), and Bob.
    fn call() -> (CallNow, UserId, UserId, UserId) {
        let (me, ada, bob) = (UserId::new(), UserId::new(), UserId::new());
        let room = ChannelId::new();
        let now = CallNow {
            here: true,
            known: true,
            me: Some(me),
            seats: vec![
                seat(me, room, true),
                seat(ada, room, true),
                seat(bob, room, false),
            ],
            watched: HashSet::from([ada.into()]),
            blocked: HashSet::new(),
            your_share_shows_windows: false,
        };
        (now, me, ada, bob)
    }

    #[test]
    fn anyone_else_in_your_call_and_a_share_you_watch_can_be_popped_out() {
        let (now, me, ada, bob) = call();
        for target in [
            Target::Person(ada),
            Target::Share(ada.into()),
            Target::Person(bob),
        ] {
            assert_eq!(may_pop_out(target, &[], &now), Ok(()), "{target:?}");
        }
        for yours in [Target::Person(me), Target::Share(me.into())] {
            assert_eq!(may_pop_out(yours, &[], &now), Err(Refused::Yours));
        }
        assert_eq!(
            may_pop_out(Target::Share(bob.into()), &[], &now),
            Err(Refused::Gone(Gone::ShareOver)),
            "he shares nothing"
        );
        assert_eq!(
            could_pop_out(&[], &now),
            [
                Target::Share(ada.into()),
                Target::Person(ada),
                Target::Person(bob)
            ],
            "shares first, as on the stage"
        );
    }

    #[test]
    fn a_share_must_be_watched_first() {
        let (mut now, _, ada, _) = call();
        now.watched.clear();
        assert_eq!(
            may_pop_out(Target::Share(ada.into()), &[], &now),
            Err(Refused::Gone(Gone::NotWatched))
        );
    }

    #[test]
    fn at_most_four_are_out_and_each_only_once() {
        let (mut now, _, ada, bob) = call();
        let room = now.seats[0].channel_id;
        let more: Vec<UserId> = (0..3).map(|_| UserId::new()).collect();
        now.seats.extend(more.iter().map(|u| seat(*u, room, false)));
        let mut out = vec![
            Target::Person(ada),
            Target::Share(ada.into()),
            Target::Person(bob),
        ];
        assert_eq!(
            may_pop_out(Target::Person(ada), &out, &now),
            Err(Refused::Out),
            "a person and their share are two tiles, each out once"
        );
        assert_eq!(may_pop_out(Target::Person(more[0]), &out, &now), Ok(()));
        out.push(Target::Person(more[0]));
        assert_eq!(out.len(), MOST);
        assert_eq!(
            may_pop_out(Target::Person(more[1]), &out, &now),
            Err(Refused::Full)
        );
        assert!(could_pop_out(&out, &now).is_empty());
    }

    #[test]
    fn a_tile_goes_when_the_call_ends_or_you_leave() {
        let (mut now, _, ada, bob) = call();
        now.here = false;
        now.seats.clear();
        for target in [
            Target::Person(ada),
            Target::Share(ada.into()),
            Target::Person(bob),
        ] {
            assert_eq!(gone(target, &now), Some(Gone::CallOver));
        }
    }

    #[test]
    fn a_tile_goes_when_its_person_leaves() {
        let (mut now, _, ada, bob) = call();
        now.seats.retain(|seat| seat.user_id != ada);
        assert_eq!(gone(Target::Person(ada), &now), Some(Gone::Left));
        assert_eq!(gone(Target::Share(ada.into()), &now), Some(Gone::Left));
        assert_eq!(gone(Target::Person(bob), &now), None, "he's still here");
    }

    #[test]
    fn a_share_goes_when_it_ends_or_you_stop_watching_and_its_person_stays() {
        let (mut now, _, ada, _) = call();
        now.watched.clear();
        assert_eq!(
            gone(Target::Share(ada.into()), &now),
            Some(Gone::NotWatched)
        );
        now.seats[1].sharing = None;
        assert_eq!(gone(Target::Share(ada.into()), &now), Some(Gone::ShareOver));
        assert_eq!(gone(Target::Person(ada), &now), None);
    }

    #[test]
    fn nobody_you_blocked_floats_over_your_screen() {
        let (mut now, _, ada, _) = call();
        now.blocked.insert(ada);
        assert_eq!(gone(Target::Person(ada), &now), Some(Gone::Blocked));
        assert_eq!(gone(Target::Share(ada.into()), &now), Some(Gone::Blocked));
        assert_eq!(
            may_pop_out(Target::Person(ada), &[], &now),
            Err(Refused::Gone(Gone::Blocked))
        );
    }

    #[test]
    fn no_tile_stands_where_your_own_share_would_show_it() {
        let (mut now, _, ada, bob) = call();
        now.your_share_shows_windows = true;
        assert_eq!(gone(Target::Person(bob), &now), Some(Gone::InYourShare));
        assert_eq!(
            may_pop_out(Target::Share(ada.into()), &[], &now),
            Err(Refused::Gone(Gone::InYourShare))
        );
        assert!(could_pop_out(&[], &now).is_empty());
    }

    #[test]
    fn while_the_server_is_away_nobody_is_taken_to_have_left() {
        let (mut now, _, ada, _) = call();
        now.known = false;
        now.seats.clear();
        assert_eq!(gone(Target::Person(ada), &now), None, "your call goes on");
        assert_eq!(gone(Target::Share(ada.into()), &now), None);
        // What you did yourself is known here all the same.
        now.watched.clear();
        assert_eq!(
            gone(Target::Share(ada.into()), &now),
            Some(Gone::NotWatched)
        );
        now.blocked.insert(ada);
        assert_eq!(gone(Target::Person(ada), &now), Some(Gone::Blocked));
    }

    #[test]
    fn while_the_server_is_away_nothing_new_is_popped_out() {
        let (mut now, _, ada, _) = call();
        now.known = false;
        now.seats.clear();
        for target in [Target::Person(ada), Target::Share(ada.into())] {
            assert_eq!(may_pop_out(target, &[], &now), Err(Refused::Unknown));
        }
        assert!(could_pop_out(&[], &now).is_empty());
    }

    #[test]
    fn a_tile_asks_for_the_pixels_it_covers_and_so_for_the_layer_that_fits() {
        use crate::pop_out::placing::tile_size;
        let asked = |width: f32, scale: f32| {
            let size = asked_size(tile_size(width), scale);
            (size.width, size.height)
        };
        // The layers a camera is sent in are 320 x 180, 640 x 360 and 1280 x 720.
        assert_eq!(asked(320.0, 1.0), (320, 180), "the small layer fills it");
        assert_eq!(
            asked(320.0, 2.0),
            (640, 360),
            "the middle one, on a Retina display"
        );
        assert_eq!(asked(208.0, 1.0), (208, 117));
        assert_eq!(asked(208.0, 2.0), (416, 234));
        assert_eq!(
            asked(640.0, 2.0),
            (1280, 720),
            "the large one only at its widest"
        );
        assert_eq!(asked(640.0, 1.0), (640, 360));
    }

    #[test]
    fn people_are_asked_for_at_the_size_of_their_window_and_shares_not_here() {
        let (ada, bob, cy) = (UserId::new(), UserId::new(), UserId::new());
        let small = TileSize {
            width: 416,
            height: 234,
        };
        let asked: Vec<_> = cameras_asked([
            (Target::Person(ada), Some(small)),
            (Target::Person(bob), None),
            (Target::Share(cy.into()), Some(small)),
        ])
        .collect();
        assert_eq!(asked, [(ada, Some(small)), (bob, None)]);
    }
}
