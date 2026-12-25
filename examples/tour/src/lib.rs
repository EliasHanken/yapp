//! **Tour**: a list of things to try, on a panel, ticked when somebody did them.
//!
//! - [`list`]: reads `tour.toml`, and knows what's done.
//! - [`page`]: what the panel shows.
//! - here: the buttons, and what the bot sees by itself.
//!
//! README.md says how to run it and how to make it yours.

pub mod list;
pub mod page;

use std::collections::HashSet;
use std::sync::Arc;

use yapp_bot::types::{BotAuthorDto, ChannelId, Event, UserId};
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use list::{Done, List, Seen};

/// As the manifest calls it.
const PANEL: &str = "start";

#[derive(Clone)]
struct Tour {
    client: Client,
    panel: Panel,
    list: Arc<List>,
    /// Whose messages and reactions count; everyone's if `None`.
    by: Option<Arc<HashSet<UserId>>>,
}

/// The bot on `client`, with what's on `list`.
pub async fn bot(client: Client, list: List) -> Result<Bot> {
    let by = match &list.by {
        Some(names) => Some(Arc::new(called(&client, names).await?)),
        None => None,
    };
    let list = Arc::new(list);
    let shown = Arc::clone(&list);
    let panel = Panel::new(PANEL, move |client: Client, channel| {
        let list = Arc::clone(&shown);
        async move {
            let done: Done = client.stored(&key(channel)).await?.unwrap_or_default();
            Ok(page::page(&list, &done))
        }
    });
    let tour = Tour {
        client: client.clone(),
        panel: panel.clone(),
        list,
        by,
    };
    let (did, again, saw) = (tour.clone(), tour.clone(), tour);
    Ok(Bot::new(client)
        .panel(&panel)
        .button(page::DID, move |pressed| did.clone().did(pressed))
        .button(page::AGAIN, move |pressed| again.clone().again(pressed))
        .on_event(move |_, event| saw.clone().saw(event.event)))
}

/// The people with these usernames.
async fn called(client: &Client, names: &[String]) -> Result<HashSet<UserId>> {
    let members = client.members().await?.into_iter();
    let members = members.filter(|m| names.contains(&m.username));
    Ok(members.map(|m| m.id).collect())
}

impl Tour {
    async fn did(self, pressed: Interaction) -> Result<()> {
        let (channel, who) = (pressed.channel_id(), pressed.user().id);
        let thing = pressed.row().unwrap_or_default().to_owned();
        if self.list.has(&thing) {
            self.tick(channel, who, vec![thing]).await?;
        }
        pressed.ack().await
    }

    async fn again(self, pressed: Interaction) -> Result<()> {
        let channel = pressed.channel_id();
        self.client.forget(&key(channel)).await?;
        self.panel.changed(channel);
        pressed.ack().await
    }

    /// Something happened in a channel the bot is in.
    async fn saw(self, event: Event) -> Result<()> {
        let (channel, who, seen) = match event {
            Event::MessageCreated(e) => (e.channel_id, e.message.author, Seen::Message),
            Event::ReactionAdded(e) => (e.channel_id, e.user, Seen::Reaction),
            _ => return Ok(()),
        };
        if !self.counts(&who) || !self.has_it(channel).await? {
            return Ok(());
        }
        let done: Done = (self.client.stored(&key(channel)).await?).unwrap_or_default();
        let things = self.list.waiting(seen, &done);
        if !things.is_empty() {
            self.tick(channel, who.id, things).await?;
        }
        Ok(())
    }

    fn counts(&self, who: &BotAuthorDto) -> bool {
        !who.bot && self.by.as_ref().is_none_or(|by| by.contains(&who.id))
    }

    /// Whether the list is in `channel`: the bot hears of others too.
    async fn has_it(&self, channel: ChannelId) -> Result<bool> {
        let panels = self.client.panels().await?;
        Ok(panels.iter().any(|panel| panel.channel_id == channel))
    }

    /// `who` did these. Whoever was first stays.
    async fn tick(&self, channel: ChannelId, who: UserId, things: Vec<String>) -> Result<()> {
        let add = |done: &mut Done| {
            for thing in things {
                done.entry(thing).or_insert(who);
            }
        };
        self.client.update(&key(channel), add).await?;
        self.panel.changed(channel);
        Ok(())
    }
}

/// Where what's done in a channel is kept.
fn key(channel: ChannelId) -> String {
    format!("done:{channel}")
}
