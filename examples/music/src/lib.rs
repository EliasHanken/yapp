//! **Music**: plays songs and radio in a voice room, from the computer of whoever runs it.
//!
//! - [`settings`]: the owner's folder and stations.
//! - [`library`]: finds the songs in the folder. [`sound`] reads them, [`radio`] the stations.
//! - [`jukebox`]: what plays in each room, and what's next.
//! - `asking`: who is in a room, without asking the server too often.
//! - [`page`]: the card in the chat, and the page beside it.
//! - `hearing`: has the page drawn again once others see a room than before.
//! - here: the commands and buttons, and who may use them. What's said of a room stays in its own
//!   chat, or is for the one who asked; only the page is elsewhere, if the owner says so and
//!   everybody sees the room.
//!
//! It never listens: `yapp-bot-voice` can't. README.md says how to run it.

mod asking;
mod hearing;
pub mod jukebox;
pub mod library;
pub mod page;
pub mod radio;
pub mod settings;
pub mod sound;
mod words;

use std::sync::{Arc, OnceLock};

use yapp_bot::types::{ChannelId, UserId};
use yapp_bot::{Bot, Client, Interaction, Panel, Result};
use yapp_bot_voice::Voice;

use asking::{Asking, Whether};
use hearing::Hearing;
use jukebox::{Chosen, Jukebox, MOST_OF_ONE, Tune, WeakJukebox};
use library::Library;
use page::Choice;
use settings::Settings;

#[cfg(test)]
mod tests;

/// As the manifest calls it.
const PANEL: &str = "music";
/// The most to choose from on the page.
const CHOICES: usize = 12;
/// How many names `/songs` says at most.
const NAMES: usize = 20;
/// The page while it has no room to show. The same for every reason: that the owner named a
/// private one is nobody's business here.
const SETUP: &str = "To show a voice room here, the bot's owner names it as `room` in music.toml, \
                     once Music is turned on for it. Only a room that everybody in this community \
                     can see is shown.";
const PLAY_WHAT: &str = "What shall I play? Write a name or some words after /play. /songs says \
                         what there is.";
const NOTHING: &str = "Nothing plays here. Write /play to begin.";

/// What there is to play, and the room whose music the page shows.
struct Shelf {
    library: Library,
    stations: Vec<Arc<settings::Station>>,
    room: Option<String>,
}

#[derive(Clone)]
struct Music {
    client: Client,
    jukebox: Jukebox,
    shelf: Arc<Shelf>,
    asking: Arc<Asking>,
}

/// The bot on `client`, which plays with `voice`; and what it plays, to end that well.
pub fn bot(client: Client, voice: &Voice, settings: Settings) -> anyhow::Result<(Bot, Jukebox)> {
    let (bot, music) = made(client, voice, settings)?;
    Ok((bot, music.jukebox))
}

fn made(client: Client, voice: &Voice, settings: Settings) -> anyhow::Result<(Bot, Music)> {
    let library = match &settings.folder {
        Some(folder) => Library::read(folder)?,
        None => Library::default(),
    };
    tracing::info!(
        "{} songs, {} stations",
        library.songs().len(),
        settings.stations.len()
    );
    let shelf = Arc::new(Shelf {
        library,
        stations: settings.stations.into_iter().map(Arc::new).collect(),
        room: settings.room,
    });
    // The page asks the jukebox, and the jukebox says when the page changed. The page doesn't keep
    // it: they would keep each other, and with them a song that's open, for good.
    let asking = Arc::<Asking>::default();
    let filled: Arc<OnceLock<WeakJukebox>> = Arc::default();
    let panel = Panel::new(PANEL, {
        let (client, shelf, asking) = (client.clone(), Arc::clone(&shelf), Arc::clone(&asking));
        let filled = Arc::clone(&filled);
        move |_, _| {
            let jukebox = filled.get().and_then(WeakJukebox::upgrade);
            let music = jukebox.map(|jukebox| Music {
                client: client.clone(),
                jukebox,
                shelf: Arc::clone(&shelf),
                asking: Arc::clone(&asking),
            });
            async move {
                match music {
                    Some(music) => music.page().await.map(Some),
                    None => Ok(None),
                }
            }
        }
    });
    let jukebox = Jukebox::new(client.clone(), voice.clone(), panel.clone());
    let _ = filled.set(jukebox.downgrade());
    let music = Music {
        client: client.clone(),
        jukebox,
        shelf,
        asking,
    };

    let on = |what: Do| {
        let music = music.clone();
        move |i: Interaction| music.clone().asked(what, i)
    };
    let bot = Bot::new(client)
        .voice(&Hearing::new(voice, &panel))
        .panel(&panel)
        .command("play", on(Do::Play))
        .command("pause", on(Do::Pause))
        .command("skip", on(Do::Skip))
        .command("stop", on(Do::Stop))
        .command("queue", on(Do::Queue))
        .command("songs", on(Do::Songs))
        .button(page::PAUSE, on(Do::Pause))
        .button(page::RESUME, on(Do::Resume))
        .button(page::SKIP, on(Do::Skip))
        .button(page::CHOOSE, on(Do::Choose));
    Ok((bot, music))
}

/// What somebody may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Do {
    Play,
    Resume,
    Pause,
    Skip,
    Stop,
    Queue,
    Songs,
    /// A row of the page.
    Choose,
}

impl Music {
    async fn asked(self, what: Do, i: Interaction) -> Result<()> {
        if what == Do::Songs {
            return i.reply_private(self.shelf.names()).await;
        }
        // The page is beside another chat than the room's own.
        let on_page = i.widget_id().is_some();
        let room = match on_page {
            true => self.room_of_page().await?.map(|(room, _)| room),
            false => Some(i.channel_id()),
        };
        let Some(room) = room else {
            return i
                .reply_private("There's no voice room for this page yet.")
                .await;
        };
        if let Err(why) = self.may_choose(room, i.user().id).await {
            return i.reply_private(why).await;
        }
        let desk = self.jukebox.desk(room);
        match (what, desk) {
            (Do::Choose, _) => {
                let tunes = self.shelf.row(i.row().unwrap_or_default());
                self.play(room, tunes, on_page, i).await
            }
            (Do::Play, desk) => {
                let wanted = i.text_option("what").unwrap_or(i.text()).trim().to_owned();
                // Signs alone say as little as nothing at all.
                let says_what = wanted.chars().any(char::is_alphanumeric);
                match desk.filter(|desk| !says_what && desk.shown().now.is_some()) {
                    Some(desk) => {
                        desk.resume();
                        i.ack().await
                    }
                    None if says_what => {
                        self.play(room, self.shelf.find(&wanted), on_page, i).await
                    }
                    None => i.reply_private(PLAY_WHAT).await,
                }
            }
            (_, None) => i.reply_private(NOTHING).await,
            (Do::Queue, Some(desk)) => {
                // It moves down to here.
                let card = i.reply(page::card(&desk.shown())).await?;
                if let Some(old) = desk.shown_on(card.id) {
                    self.jukebox.take_away(room, old);
                }
                Ok(())
            }
            (Do::Stop, Some(desk)) => {
                self.jukebox.stop(desk);
                i.ack().await
            }
            (Do::Pause, Some(desk)) => {
                desk.pause();
                i.ack().await
            }
            (Do::Resume, Some(desk)) => {
                desk.resume();
                i.ack().await
            }
            (Do::Skip, Some(desk)) => {
                // A button is for what played as it was shown. A command is for what plays now.
                match i.custom_data().parse() {
                    Ok(number) => desk.skip_only(number),
                    Err(_) if i.message_id().is_none() && !on_page => desk.skip(),
                    Err(_) => {}
                }
                i.ack().await
            }
            (Do::Songs, Some(_)) => i.ack().await,
        }
    }

    /// Whoever is in the room chooses its music. If they may not, why.
    async fn may_choose(
        &self,
        room: ChannelId,
        who: UserId,
    ) -> std::result::Result<(), &'static str> {
        Err(match self.asking.is_in(&self.client, room, who).await {
            Whether::In => return Ok(()),
            Whether::Out => "Join the voice room to choose its music.",
            Whether::Busy => "That's a lot at once. Try again in a moment.",
            Whether::NoRoom => {
                "I can't play here. In a voice room's own chat I can, once an admin turned that \
                 room on for me."
            }
            Whether::Trouble => "I can't see who is in the room just now. Try again soon.",
        })
    }

    async fn play(
        &self,
        room: ChannelId,
        tunes: Vec<Tune>,
        on_page: bool,
        i: Interaction,
    ) -> Result<()> {
        if tunes.is_empty() {
            return i
                .reply_private("I don't have that. /songs says what there is.")
                .await;
        }
        let first = tunes[0].title();
        let by = i.user().id;
        let chosen = tunes.into_iter().map(|tune| Chosen { tune, by }).collect();
        let taken = match self.jukebox.add(room, chosen).await {
            Ok(taken) => taken,
            Err(e) => return i.reply_private(format!("That didn't work: {e}.")).await,
        };
        let what = match taken {
            0 => {
                let full =
                    format!("The queue is full, or you have {MOST_OF_ONE} songs waiting already.");
                return i.reply_private(full).await;
            }
            1 => first,
            more => format!("{more} songs"),
        };
        match self.jukebox.desk(room) {
            // The first one brings the card, and it stays the one.
            Some(desk) if !on_page && !desk.has_card() => {
                let card = i.reply(page::card(&desk.shown())).await?;
                // Two may have asked for the first song at once.
                if let Some(old) = desk.shown_on(card.id) {
                    self.jukebox.take_away(room, old);
                }
                Ok(())
            }
            _ => i.reply_private(format!("Added: {what}.")).await,
        }
    }

    async fn page(&self) -> Result<yapp_bot::PanelPage> {
        let Some((room, name)) = self.room_of_page().await? else {
            return Ok(yapp_bot::PanelPage::new().heading("Music").text(SETUP));
        };
        let shown = self.jukebox.desk(room).map(|desk| desk.shown());
        Ok(page::page(
            &words::tidy(&name),
            shown.as_ref(),
            &self.shelf.choices(),
        ))
    }

    /// The room that the page shows: the one its owner named in the settings, and none if two have
    /// that name. Only one that everybody sees counts, as the page stands beside another chat: a
    /// private room that gets the name changes nothing. It's never chosen here, not even if there's
    /// only one.
    async fn room_of_page(&self) -> Result<Option<(ChannelId, String)>> {
        let Some(name) = &self.shelf.room else {
            return Ok(None);
        };
        let mut rooms = self.client.voice_rooms().await?;
        rooms.retain(|room| room.everyone && room.name == *name);
        let only = if rooms.len() == 1 { rooms.pop() } else { None };
        Ok(only.map(|room| (room.channel_id, room.name)))
    }
}

impl Shelf {
    /// What `wanted` means: a station by its name, or songs.
    fn find(&self, wanted: &str) -> Vec<Tune> {
        let named = |s: &&Arc<settings::Station>| s.name.trim().eq_ignore_ascii_case(wanted);
        match self.stations.iter().find(named) {
            Some(station) => vec![Tune::Station(Arc::clone(station))],
            None => self
                .library
                .find(wanted)
                .into_iter()
                .map(Tune::Song)
                .collect(),
        }
    }

    /// What the page offers: the folders and the stations.
    fn choices(&self) -> Vec<Choice> {
        let folders = self.library.folders().into_iter().enumerate();
        let folders = folders.map(|(n, (name, songs))| Choice {
            id: format!("folder-{n}"),
            name,
            note: format!("{songs} song{}", if songs == 1 { "" } else { "s" }),
        });
        let stations = self.stations.iter().enumerate();
        let stations = stations.map(|(n, station)| Choice {
            id: format!("station-{n}"),
            name: words::tidy(&station.name),
            note: "Radio".into(),
        });
        stations.chain(folders).take(CHOICES).collect()
    }

    /// What the page's row `id` plays.
    fn row(&self, id: &str) -> Vec<Tune> {
        let nth = |n: &str| n.parse::<usize>().ok();
        if let Some(n) = id.strip_prefix("station-").and_then(nth) {
            let station = self.stations.get(n).cloned();
            return station.map(Tune::Station).into_iter().collect();
        }
        let folder = id.strip_prefix("folder-").and_then(nth);
        let folder = folder.and_then(|n| self.library.folders().into_iter().nth(n));
        let Some((folder, _)) = folder else {
            return Vec::new();
        };
        let songs = self.library.songs().iter();
        let songs = songs.filter(|song| song.folder.as_ref() == Some(&folder));
        songs.cloned().map(Tune::Song).collect()
    }

    /// All there is, in words.
    fn names(&self) -> String {
        let choices = self.choices().into_iter();
        let mut lines: Vec<String> = choices
            .map(|choice| format!("{} ({})", choice.name, choice.note.to_lowercase()))
            .collect();
        let songs = self.library.songs();
        let of = |song: &Arc<library::Song>| match &song.artist {
            Some(artist) => format!("{}, {artist}", song.title),
            None => song.title.clone(),
        };
        lines.extend(songs.iter().take(NAMES).map(of));
        if songs.len() > NAMES {
            lines.push(format!("and {} more", songs.len() - NAMES));
        }
        match lines.is_empty() {
            true => "There's nothing to play yet.".into(),
            false => format!(
                "Write /play and a name or some of its words:\n{}",
                lines.join("\n")
            ),
        }
    }
}
