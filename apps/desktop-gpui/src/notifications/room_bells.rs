//! When a bell on a voice room rings: someone came into the room while it was empty. Pure,
//! as the other rules are. Nobody rings it who was there already when YAPP started,
//! reconnected or got the room back, who you blocked, or whose line only dropped; nor does
//! anyone while you're in the room, or have just left it. What is held back is not made up
//! for later.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, UserId};

use super::rules::{Notice, Post, Situation, Tag};
use super::text;

/// Someone back this soon after they left the room isn't news: their line dropped. The
/// server holds their seat for half a minute before that.
pub const GRACE: Duration = Duration::from_secs(60);

/// A room's bell rings this often, at most.
pub const AGAIN: Duration = Duration::from_secs(10 * 60);

/// Someone in a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub user: UserId,
    /// `None` until this device knows who it is.
    pub name: Option<String>,
    pub blocked: bool,
}

/// A room with a bell, and who is in it now, you too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub id: ChannelId,
    pub name: String,
    pub workspace: String,
    pub people: Vec<Person>,
    /// What joins it, if you may.
    pub joins: Option<&'static str>,
}

/// The rooms with a bell, as they were last seen.
#[derive(Debug, Default)]
pub struct RoomBells(HashMap<ChannelId, Seen>);

#[derive(Debug, Default)]
struct Seen {
    /// The word on who is in voice that this goes by.
    snapshot: Option<u64>,
    /// Who was there, and whether you had blocked them.
    there: BTreeMap<UserId, bool>,
    left: HashMap<UserId, Instant>,
    /// You got the room back without word of who is in it: whoever turns up next may have
    /// been there all along.
    unsure: bool,
    /// Someone came whose name wasn't known yet.
    unnamed: bool,
    rang: Option<Instant>,
    /// Its notification may still be up.
    showing: bool,
}

impl RoomBells {
    /// `room` as it is at `at`, by the word on who is in voice counted `snapshot`.
    pub fn look(&mut self, room: &Room, snapshot: u64, s: &Situation, at: Instant) -> Vec<Post> {
        let seen = self.0.entry(room.id).or_default();
        let now: BTreeMap<UserId, bool> = room.people.iter().map(|p| (p.user, p.blocked)).collect();
        for gone in seen.there.keys().filter(|user| !now.contains_key(user)) {
            seen.left.insert(*gone, at);
        }
        seen.left
            .retain(|_, left| at.saturating_duration_since(*left) < GRACE);
        let came: Vec<&Person> = (room.people.iter())
            .filter(|p| !seen.there.contains_key(&p.user))
            .collect();
        let fresh = seen.snapshot != Some(snapshot);
        let was_empty = seen.there.values().all(|blocked| *blocked);
        let with_you = now.contains_key(&s.me) || seen.left.contains_key(&s.me);
        let news: Vec<&Person> = match !fresh && !seen.unsure && was_empty && !with_you {
            true => (came.iter().copied())
                .filter(|p| !p.blocked && !seen.left.contains_key(&p.user))
                .collect(),
            false => Vec::new(),
        };
        // Who it is comes in a moment. Asked for once, so nobody is waited for in vain.
        let unnamed = !news.is_empty() && news.iter().all(|p| p.name.is_none());
        if unnamed && !std::mem::replace(&mut seen.unnamed, true) {
            return Vec::new();
        }
        seen.unnamed = false;
        seen.unsure &= !fresh && came.is_empty();
        seen.snapshot = Some(snapshot);
        seen.left.retain(|user, _| !now.contains_key(user));
        let over = now.contains_key(&s.me) || now.values().all(|blocked| *blocked);
        seen.there = now;
        if over {
            return seen.goes(room.id);
        }
        let looking = s.focused && s.open == Some(room.id);
        let again = (seen.rang).is_none_or(|rang| at.saturating_duration_since(rang) >= AGAIN);
        if news.is_empty() || !s.prefs.messages() || s.dnd || looking || !again {
            return Vec::new();
        }
        (seen.rang, seen.showing) = (Some(at), true);
        let names: Vec<String> = (news.iter())
            .map(|p| p.name.clone().unwrap_or_else(|| "Someone".to_owned()))
            .collect();
        vec![Post::Show(Notice {
            tag: Tag::Room(room.id),
            title: text::in_room(&names, &room.name),
            body: room.workspace.clone(),
            joins: room.joins,
        })]
    }

    /// `room` isn't in your list, as of `snapshot`: it's closed to you, or gone.
    pub fn lost(&mut self, room: ChannelId, snapshot: u64) -> Vec<Post> {
        let seen = self.0.entry(room).or_default();
        (seen.snapshot, seen.unsure) = (Some(snapshot), true);
        seen.there.clear();
        seen.goes(room)
    }

    /// Only `bells` are on: what was seen of the other rooms goes.
    pub fn keep_only(&mut self, bells: &BTreeSet<ChannelId>) -> Vec<Post> {
        let off = self.0.extract_if(|room, _| !bells.contains(room));
        off.flat_map(|(room, mut seen)| seen.goes(room)).collect()
    }
}

impl Seen {
    /// Nobody is there to join any more, or you did.
    fn goes(&mut self, room: ChannelId) -> Vec<Post> {
        match std::mem::take(&mut self.showing) {
            true => vec![Post::Dismiss(Tag::Room(room))],
            false => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::NotificationPrefs;

    use super::*;

    /// One room with a bell, and the clock.
    struct Bell {
        bells: RoomBells,
        room: Room,
        snapshot: u64,
        s: Situation,
        at: Instant,
    }

    impl Bell {
        /// On an empty room, known as such.
        fn new() -> Bell {
            let mut bell = Bell {
                bells: RoomBells::default(),
                room: Room {
                    id: ChannelId::new(),
                    name: "hangout".into(),
                    workspace: "Home".into(),
                    people: Vec::new(),
                    joins: Some("Join"),
                },
                snapshot: 1,
                s: Situation {
                    me: UserId::new(),
                    focused: false,
                    open: None,
                    dnd: false,
                    prefs: NotificationPrefs::default(),
                },
                at: Instant::now(),
            };
            assert!(bell.look().is_empty());
            bell
        }

        fn look(&mut self) -> Vec<Post> {
            (self.bells).look(&self.room, self.snapshot, &self.s, self.at)
        }

        fn after(&mut self, wait: Duration) {
            self.at += wait;
        }

        /// The titles shown once `person` is there too.
        fn comes(&mut self, person: &Person) -> Vec<String> {
            self.room.people.push(person.clone());
            let posts = self.look();
            titles(&posts)
        }

        fn leaves(&mut self, person: &Person) -> Vec<Post> {
            self.room.people.retain(|p| p.user != person.user);
            self.look()
        }

        fn you(&self) -> Person {
            Person {
                user: self.s.me,
                ..person("You")
            }
        }
    }

    fn person(name: &str) -> Person {
        Person {
            user: UserId::new(),
            name: Some(name.into()),
            blocked: false,
        }
    }

    fn titles(posts: &[Post]) -> Vec<String> {
        let title = |post: &Post| match post {
            Post::Show(notice) => Some(notice.title.clone()),
            Post::Dismiss(_) => None,
        };
        posts.iter().filter_map(title).collect()
    }

    const BOB: [&str; 1] = ["Bob is in hangout"];
    const NOTHING: [&str; 0] = [];

    #[test]
    fn the_first_to_come_rings_it_once_and_leaving_takes_that_away() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        bell.room.people.push(bob.clone());
        let tag = Tag::Room(bell.room.id);
        let notice = Notice {
            tag,
            title: BOB[0].into(),
            body: "Home".into(),
            joins: Some("Join"),
        };
        assert_eq!(bell.look(), [Post::Show(notice)]);
        assert!(bell.look().is_empty(), "he only muted");
        assert_eq!(bell.comes(&ada), NOTHING, "it isn't empty");
        assert!(bell.leaves(&bob).is_empty(), "there's still someone");
        assert_eq!(bell.leaves(&ada), [Post::Dismiss(tag)]);
        assert!(bell.look().is_empty());
    }

    #[test]
    fn two_who_come_together_are_both_named() {
        let mut bell = Bell::new();
        bell.room.people.push(person("Bob"));
        assert_eq!(bell.comes(&person("Ada")), ["Bob and Ada are in hangout"]);
    }

    #[test]
    fn not_again_within_ten_minutes_nor_made_up_for_then() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        assert_eq!(bell.comes(&bob), BOB);
        bell.leaves(&bob);
        bell.after(AGAIN - Duration::from_secs(1));
        assert_eq!(bell.comes(&ada), NOTHING);
        bell.after(AGAIN);
        assert!(bell.look().is_empty(), "she's been there a while");
        bell.leaves(&ada);
        bell.after(GRACE);
        assert_eq!(bell.comes(&bob), BOB);
    }

    #[test]
    fn a_dropped_line_doesnt_ring_but_someone_else_does() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        bell.s.dnd = true;
        assert_eq!(bell.comes(&bob), NOTHING);
        bell.s.dnd = false;
        for _ in 0..3 {
            bell.leaves(&bob);
            bell.after(GRACE - Duration::from_secs(1));
            assert_eq!(bell.comes(&bob), NOTHING, "back again");
        }
        bell.leaves(&bob);
        assert_eq!(bell.comes(&ada), ["Ada is in hangout"]);
    }

    #[test]
    fn someone_back_after_the_grace_rings() {
        let mut bell = Bell::new();
        let bob = person("Bob");
        bell.s.dnd = true;
        bell.comes(&bob);
        bell.leaves(&bob);
        bell.s.dnd = false;
        bell.after(GRACE);
        assert_eq!(bell.comes(&bob), BOB);
    }

    #[test]
    fn not_while_youre_there_or_have_just_left() {
        let mut bell = Bell::new();
        let (you, bob) = (bell.you(), person("Bob"));
        assert_eq!(bell.comes(&you), NOTHING);
        assert_eq!(bell.comes(&bob), NOTHING);
        assert!(bell.leaves(&you).is_empty());
        assert!(bell.look().is_empty(), "he was with you");

        let mut bell = Bell::new();
        let you = bell.you();
        bell.comes(&you);
        bell.leaves(&you);
        assert_eq!(bell.comes(&bob), NOTHING, "just after you");
        bell.leaves(&bob);
        bell.after(GRACE);
        assert_eq!(bell.comes(&bob), BOB);
        assert_eq!(bell.comes(&you), NOTHING);
        assert!(bell.look().is_empty());
    }

    #[test]
    fn joining_takes_its_notification_away() {
        let mut bell = Bell::new();
        bell.comes(&person("Bob"));
        let you = bell.you();
        bell.room.people.push(you);
        assert_eq!(bell.look(), [Post::Dismiss(Tag::Room(bell.room.id))]);
    }

    #[test]
    fn those_there_at_the_start_or_after_a_reconnect_dont_ring() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        bell.bells = RoomBells::default();
        assert_eq!(bell.comes(&bob), NOTHING, "there when it was first seen");
        bell.leaves(&bob);
        bell.after(GRACE);
        bell.snapshot += 1;
        assert_eq!(bell.comes(&ada), NOTHING, "came while the line was down");
        bell.leaves(&ada);
        assert_eq!(bell.comes(&bob), BOB);
    }

    /// The server started again: everyone is out, and back one by one.
    #[test]
    fn those_who_come_back_after_a_reconnect_dont_ring() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        bell.s.dnd = true;
        bell.comes(&bob);
        bell.comes(&ada);
        bell.s.dnd = false;
        bell.room.people.clear();
        bell.snapshot += 1;
        assert!(bell.look().is_empty());
        bell.after(Duration::from_secs(10));
        assert_eq!(bell.comes(&ada), NOTHING);
        assert_eq!(bell.comes(&bob), NOTHING);
    }

    #[test]
    fn those_in_a_room_you_got_back_dont_ring() {
        let mut bell = Bell::new();
        let (bob, ada) = (person("Bob"), person("Ada"));
        assert_eq!(bell.comes(&bob), BOB);
        let away = bell.bells.lost(bell.room.id, bell.snapshot);
        assert_eq!(away, [Post::Dismiss(Tag::Room(bell.room.id))]);
        bell.after(AGAIN);
        // Back on the same connection, which says nothing of those in it until they stir.
        bell.room.people.clear();
        assert!(bell.look().is_empty());
        assert_eq!(bell.comes(&bob), NOTHING, "he only muted");
        bell.leaves(&bob);
        assert_eq!(bell.comes(&ada), ["Ada is in hangout"]);
        // Back with a new connection, which does.
        bell.after(AGAIN);
        bell.bells.lost(bell.room.id, bell.snapshot);
        bell.room.people.clear();
        bell.snapshot += 1;
        assert!(bell.look().is_empty());
        assert_eq!(bell.comes(&bob), BOB);
    }

    #[test]
    fn someone_you_blocked_never_rings_it_nor_keeps_another_from_it() {
        let mut bell = Bell::new();
        let mut eve = person("Eve");
        eve.blocked = true;
        assert_eq!(bell.comes(&eve), NOTHING);
        assert_eq!(bell.comes(&person("Bob")), BOB);
        // Both at once: only the other is named.
        let mut bell = Bell::new();
        bell.room.people.push(eve.clone());
        assert_eq!(bell.comes(&person("Bob")), BOB);
        // Someone who was there, and is only not blocked any more.
        let mut bell = Bell::new();
        bell.comes(&eve);
        bell.room.people[0].blocked = false;
        assert!(bell.look().is_empty());
    }

    #[test]
    fn do_not_disturb_the_switch_and_looking_at_it_hold_it_back_for_good() {
        let held = |change: fn(&mut Bell)| {
            let mut bell = Bell::new();
            let free = bell.s;
            change(&mut bell);
            assert_eq!(bell.comes(&person("Bob")), NOTHING);
            bell.s = free;
            assert!(bell.look().is_empty(), "not made up for");
        };
        held(|bell| bell.s.dnd = true);
        held(|bell| bell.s.prefs.on = false);
        held(|bell| (bell.s.focused, bell.s.open) = (true, Some(bell.room.id)));
        // In front with something else open, it does.
        let mut bell = Bell::new();
        bell.s.focused = true;
        assert_eq!(bell.comes(&person("Bob")), BOB);
    }

    #[test]
    fn a_name_that_isnt_known_yet_is_waited_for_once() {
        let mut bell = Bell::new();
        let nobody = Person {
            name: None,
            ..person("Bob")
        };
        assert_eq!(bell.comes(&nobody), NOTHING);
        bell.room.people[0].name = Some("Bob".into());
        assert_eq!(titles(&bell.look()), BOB);

        let mut bell = Bell::new();
        assert_eq!(bell.comes(&nobody), NOTHING);
        assert_eq!(titles(&bell.look()), ["Someone is in hangout"]);
    }

    #[test]
    fn a_bell_taken_off_takes_its_notification_along() {
        let mut bell = Bell::new();
        bell.comes(&person("Bob"));
        let room = bell.room.id;
        assert!(bell.bells.keep_only(&BTreeSet::from([room])).is_empty());
        let off = bell.bells.keep_only(&BTreeSet::new());
        assert_eq!(off, [Post::Dismiss(Tag::Room(room))]);
        // On again: he's there already.
        assert!(bell.look().is_empty());
    }
}
