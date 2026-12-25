//! Who of the made-up people is online while somebody looks: about half of each place, with
//! somebody away and somebody who doesn't want to be disturbed. Whoever does something comes
//! online first, and now and then somebody else comes by; then the one who was quiet the
//! longest leaves.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::Presence;

use crate::api::Session;
use crate::story::{Person, Story};

/// How long until a lost connection is tried again.
const AGAIN: Duration = Duration::from_secs(5);

/// Who's in a place right now.
struct Place {
    /// Those who say how they're doing: they stay.
    stay: Vec<String>,
    /// The others, who did something last at the front. The first `seats` are online.
    others: VecDeque<String>,
    seats: usize,
}

impl Place {
    fn of(story: &Story) -> Place {
        let owner = &story.owner().name;
        let people = story.people.iter().filter(|p| p.name != *owner);
        let (others, stay): (Vec<_>, Vec<_>) = people.partition(|p| p.presence == Presence::Online);
        let half = (others.len() + stay.len()) / 2;
        let name = |p: &Person| p.name.clone();
        Place {
            seats: half.saturating_sub(stay.len()),
            stay: stay.into_iter().map(name).collect(),
            others: others.into_iter().map(name).collect(),
        }
    }

    fn online(&self) -> impl Iterator<Item = &String> {
        self.stay.iter().chain(self.others.iter().take(self.seats))
    }

    /// `name` does something here. Whoever is online already keeps their seat.
    fn comes(&mut self, name: &str) {
        if let Some(at) = self.others.iter().position(|other| other == name) {
            self.others.remove(at);
            self.others.push_front(name.to_owned());
        }
    }

    /// Whoever was away the longest comes by.
    fn next(&mut self) {
        self.others.rotate_right(1);
    }
}

/// The people of all places, and the connections of those who are online.
pub struct Online {
    places: Vec<Place>,
    connected: HashMap<String, JoinHandle<()>>,
}

impl Online {
    pub fn new(stories: &[Story]) -> Online {
        Online {
            places: stories.iter().map(Place::of).collect(),
            connected: HashMap::new(),
        }
    }

    pub fn comes(&mut self, name: &str) {
        self.places.iter_mut().for_each(|place| place.comes(name));
    }

    /// In place number `turn`, somebody comes by.
    pub fn comes_by(&mut self, turn: usize) {
        let places = self.places.len().max(1);
        if let Some(place) = self.places.get_mut(turn % places) {
            place.next();
        }
    }

    /// Who should be online and isn't yet.
    pub fn missing(&self) -> Vec<String> {
        let online = self.places.iter().flat_map(Place::online);
        let missing = online.filter(|name| !self.connected.contains_key(*name));
        missing.cloned().collect()
    }

    /// Whoever isn't here any more leaves.
    pub fn leave(&mut self) {
        let here: Vec<&String> = self.places.iter().flat_map(Place::online).collect();
        self.connected.retain(|name, connection| {
            let stays = here.contains(&name);
            if !stays {
                connection.abort();
            }
            stays
        });
    }

    /// `name`, signed in as `who`, is online from now on.
    pub fn connect(&mut self, name: String, who: &Session) -> Result<()> {
        let (gateway, hello) = who.hello(&[])?;
        let connection = tokio::spawn(stay_connected(gateway, hello));
        self.connected.insert(name, connection);
        Ok(())
    }

    /// Nobody looks: nobody is there.
    pub fn everyone_leaves(&mut self) {
        self.connected.drain().for_each(|(_, open)| open.abort());
    }
}

async fn stay_connected(gateway: String, hello: String) {
    loop {
        // Whatever ended it: the server restarting, mostly.
        let _ = listen(&gateway, &hello).await;
        tokio::time::sleep(AGAIN).await;
    }
}

/// Say hello, and answer pings until the connection ends: being connected is all it's for.
async fn listen(gateway: &str, hello: &str) -> Result<()> {
    let (mut socket, _) = connect_async(gateway).await?;
    socket.send(Message::text(hello)).await?;
    while let Some(frame) = socket.next().await {
        frame.context("the gateway")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::story::STORIES;

    use super::*;

    fn stories() -> Vec<Story> {
        let all = STORIES.iter().map(|(name, _)| Story::called(name).unwrap());
        all.collect()
    }

    #[test]
    fn about_half_of_each_place_is_online_one_away_and_one_busy() {
        let mut all = 0;
        for story in stories() {
            let place = Place::of(&story);
            let here: Vec<&String> = place.online().collect();
            let half = story.people.len() / 2;
            assert!((half - 1..=half).contains(&here.len()), "{here:?}");
            assert!(!here.contains(&&story.owner().name), "that's who looks");
            let shown = |presence| {
                let people = story.people.iter().filter(|p| here.contains(&&p.name));
                people.filter(|p| p.presence == presence).count()
            };
            assert_eq!(shown(Presence::Idle), 1);
            assert_eq!(shown(Presence::DoNotDisturb), 1);
            let busy = story.people.iter();
            let busy = busy.filter(|p| p.presence == Presence::DoNotDisturb);
            assert!(busy.clone().all(|p| p.status.is_some()));
            all += here.len();
        }
        assert!(all <= 10, "{all} connections");
    }

    #[test]
    fn whoever_does_something_is_online_and_the_quietest_leaves() {
        let mut place = Place::of(&stories()[0]);
        let online = |place: &Place| place.online().cloned().collect::<Vec<_>>();
        let before = online(&place);
        let quiet = before[place.stay.len() + place.seats - 1].clone();
        assert!(!before.contains(&"wren".to_owned()));
        place.comes("wren");
        let after = online(&place);
        assert_eq!(after.len(), before.len());
        assert!(after.contains(&"wren".to_owned()) && !after.contains(&quiet));
        // Again, and nothing changes.
        place.comes("wren");
        assert_eq!(online(&place), after);
        // In the end everyone was there.
        let mut seen = after;
        for _ in 0..place.others.len() {
            place.next();
            seen.extend(online(&place));
        }
        let others = place.others.iter();
        assert!(others.clone().all(|name| seen.contains(name)));
    }
}
