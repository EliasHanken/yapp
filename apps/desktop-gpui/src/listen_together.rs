//! Listening together (#714, #716): someone in your call shares only the sound of a program,
//! and you press Listen to hear it. It never plays by itself. Everyone in the call reads who
//! listens, and that is said before you do. How you share one is `only_sound.rs`.
//!
//! A bot that plays (#742) is among them, and is marked as one wherever its sound is named: with
//! the badge, or in words where there are only words. Only the server says who is a bot.

use gpui::{AnyElement, App, Context, Window, actions, point, px};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};

use crate::icons::Icon;
use crate::only_sound::the_sound_of;
use crate::shell::Shell;
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem};
use crate::voice_host::send_out;
use crate::watchers::{Doing, Watchers, YOU, listed};

mod drawn;
pub(crate) use drawn::strip_room;

actions!(
    yapp_listening,
    [
        /// ⌘⇧L: listen to what someone in your call shares, or stop.
        ToggleListening
    ]
);

pub(crate) const LISTEN: &str = "Listen";
pub(crate) const STOP: &str = "Stop listening";
/// Said before you listen.
pub(crate) const YOUR_NAME_SHOWS: &str = "Everyone in the call sees that you listen.";
/// The same where there's less room.
pub(crate) const SHOWS_SHORT: &str = "Others see that you listen";

/// Someone in your call who shares only a sound that you could hear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sharer {
    pub user: UserId,
    pub name: String,
    /// Which program's, if it has a name.
    pub from: Option<String>,
    /// When it began: theirs from another time is another.
    pub since: OffsetDateTime,
    /// You hear it now.
    pub heard: bool,
    /// A bot plays it: the server says so, never its name.
    pub bot: bool,
}

impl Sharer {
    /// "Ada's Spotify".
    pub(crate) fn sound(&self) -> String {
        let of = self.from.as_deref().unwrap_or("sound");
        format!("{}'s {of}", self.name)
    }

    /// The same where only words can say that it's a bot's: "Night Drive from the bot Music".
    pub(crate) fn sound_told(&self) -> String {
        if !self.bot {
            return self.sound();
        }
        let of = self.from.as_deref().unwrap_or("The sound");
        format!("{of} from the bot {}", self.name)
    }

    /// "Ada shares Spotify".
    pub(crate) fn line(&self) -> String {
        let of = self.from.as_deref().unwrap_or("a program's sound");
        format!("{} shares {of}", self.name)
    }

    /// What a bot does, under its name: "Plays Night Drive".
    pub(crate) fn plays_line(&self) -> String {
        format!("Plays {}", self.from.as_deref().unwrap_or("something"))
    }

    /// The same after its name.
    fn plays(&self) -> String {
        format!("plays {}", self.from.as_deref().unwrap_or("something"))
    }

    /// For a screen reader, as it begins. That it's a bot comes before its name, and people
    /// share where bots play: nobody can call themselves something that sounds the same.
    pub(crate) fn said(&self) -> String {
        if self.bot {
            return format!("The bot {} {}", self.name, self.plays());
        }
        format!(
            "{} shares {}",
            self.name,
            the_sound_of(self.from.as_deref())
        )
    }
}

/// What you hear so, to say that it ended by itself.
#[derive(Debug, Default)]
pub(crate) struct Hearing {
    /// In which call, and whose.
    now: Option<(ChannelId, Sharer)>,
}

/// A row of the list ⇧⌘L opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenChoice {
    Listen(UserId),
    Stop,
    /// This bot, out of the call.
    SendOut(UserId),
}

/// The list, for as long as it's open.
pub(crate) type ListenMenu = ContextMenu<()>;

/// How far from the window's top the list opens, and half of its width.
const LIST_TOP: f32 = 96.0;
const HALF_LIST: f32 = 150.0;

impl Shell {
    /// The others in your call who share only a sound, but not those you blocked.
    pub(crate) fn sharers(&self) -> Vec<Sharer> {
        let (me, heard) = (self.client.user_id(), self.client.listening_to());
        let sounds = self.client.only_sounds().into_iter();
        let others =
            sounds.filter(|sound| sound.user_id != me && !self.client.is_blocked(sound.user_id));
        let sharer = |sound: yapp_protocol::company::OnlySoundDto| Sharer {
            user: sound.user_id,
            name: self.name_in_call(sound.user_id),
            from: sound.from,
            since: sound.since,
            heard: heard == Some(sound.user_id),
            bot: sound.bot,
        };
        others.map(sharer).collect()
    }

    /// The bots that play in your call.
    pub(crate) fn bots_that_play(&self) -> Vec<UserId> {
        let bots = self.client.only_sounds().into_iter().filter(|s| s.bot);
        bots.map(|sound| sound.user_id).collect()
    }

    /// Hear what `user` shares, or no longer.
    pub(crate) fn hear_sound_of(&mut self, user: UserId, on: bool, cx: &mut Context<Self>) {
        match on {
            true => self.client.listen(user),
            false => return self.stop_hearing(cx),
        }
        self.hearing_changed(cx);
        cx.notify();
    }

    /// You know, so nothing is said of it.
    pub(crate) fn stop_hearing(&mut self, cx: &mut Context<Self>) {
        self.hearing.now = None;
        self.client.stop_listening();
        cx.notify();
    }

    /// From the keys or the search: listen to the one who shares, or stop. With several you
    /// choose, and so you do with a bot you blocked that you may send out, as the list is the
    /// only place in the call that has it; with none, it says so. It never shares anything.
    pub(crate) fn listen_from_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.client.voice_here().is_none() {
            return;
        }
        let sharers = self.sharers();
        let unheard = |bot: &UserId| !sharers.iter().any(|sharer| sharer.user == *bot);
        if self.bots_to_send_out().iter().any(unheard) {
            return self.open_sharers(window, cx);
        }
        match &sharers[..] {
            [] => self.show_toast("Nobody else shares only a sound here now.", None, cx),
            [only] => {
                let says = match only.heard {
                    true => format!("You stopped listening to {}.", only.sound_told()),
                    false => format!("Listening to {}. {YOUR_NAME_SHOWS}", only.sound_told()),
                };
                let (user, on) = (only.user, !only.heard);
                self.hear_sound_of(user, on, cx);
                self.show_toast(says, None, cx);
            }
            _ => self.open_sharers(window, cx),
        }
    }

    /// The list of those who share a sound, and of the bots to send out; open, it closes.
    pub(crate) fn open_sharers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.listen_menu.target().is_some() {
            self.listen_menu.close(window, cx);
            return;
        }
        let middle = window.viewport_size().width * 0.5;
        let at = point((middle - px(HALF_LIST)).max(px(0.0)), px(LIST_TOP));
        self.listen_menu.open_at((), at, window, cx);
    }

    /// Whether the list would have a row.
    fn has_sharers_to_list(&self) -> bool {
        !(self.sharers().is_empty() && self.bots_to_send_out().is_empty())
    }

    /// Before each draw: the list closes once nobody is left in it.
    pub(crate) fn settle_listen_menu(&mut self, window: &mut Window, cx: &mut App) {
        if self.listen_menu.target().is_some() && !self.has_sharers_to_list() {
            self.listen_menu.dismiss();
        }
        self.listen_menu.settle(window, cx);
    }

    pub(crate) fn render_listen_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.listen_menu.target()?;
        let muted = self.theme.colors.muted;
        let sharers = self.sharers();
        let name = match sharers.is_empty() {
            true => "Bots in the call",
            false => "Listen to",
        };
        let mut menu = Menu::new("listen-menu", name).width(2.0 * HALF_LIST);
        if !sharers.is_empty() {
            menu = menu.note(YOUR_NAME_SHOWS, muted);
        }
        for sharer in &sharers {
            let row = MenuItem::new(ListenChoice::Listen(sharer.user), sharer.sound());
            let row = row.icon(Icon::Sounds).checked(sharer.heard);
            menu = menu.item(match sharer.bot {
                // Under the words, so a long name leaves it whole, and it's read aloud.
                true => row.detail(match self.username_to_tell(sharer.user) {
                    Some(username) => format!("Bot · {username}"),
                    None => "Bot".to_owned(),
                }),
                false => row,
            });
        }
        if sharers.iter().any(|sharer| sharer.heard) {
            let stop = MenuItem::new(ListenChoice::Stop, STOP).icon(Icon::Silent);
            menu = menu.separator().item(stop);
        }
        // For whoever may take people out of the call.
        for (nth, bot) in self.bots_to_send_out().into_iter().enumerate() {
            let label = send_out(&self.name_in_call(bot));
            let row = MenuItem::new(ListenChoice::SendOut(bot), label);
            let row = row.icon(Icon::LeaveVoice).danger();
            if nth == 0 && !sharers.is_empty() {
                menu = menu.separator();
            }
            // Why there's nothing of it to listen to, and which of two it is.
            let blocked = self
                .client
                .is_blocked(bot)
                .then(|| "You blocked it".to_owned());
            let told: Vec<String> = self
                .username_to_tell(bot)
                .into_iter()
                .chain(blocked)
                .collect();
            menu = menu.item(match told.is_empty() {
                true => row,
                false => row.detail(told.join(" · ")),
            });
        }
        self.listen_menu.render(
            menu,
            |this: &mut Self| &mut this.listen_menu,
            |this, event, window, cx| {
                this.listen_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(ListenChoice::Listen(user)) => {
                        this.hear_sound_of(user, true, cx)
                    }
                    MenuEvent::Chose(ListenChoice::Stop) => this.stop_hearing(cx),
                    MenuEvent::Chose(ListenChoice::SendOut(user)) => {
                        let bot = this.person_in_call(user);
                        this.chose_to_send_out(&bot, window, cx);
                    }
                    _ => {}
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }

    /// What you hear, or who shares, changed: once it ended by itself, that's said.
    pub(crate) fn hearing_changed(&mut self, cx: &mut Context<Self>) {
        let call = self.client.voice_here();
        let heard = self.sharers().into_iter().find(|sharer| sharer.heard);
        // Not in the list for a moment, as after a lost connection, isn't over.
        if heard.is_none() && self.client.listening_to().is_some() {
            return;
        }
        let now = call.zip(heard);
        let is_heard = now.is_some();
        let Some((was_in, before)) = std::mem::replace(&mut self.hearing.now, now) else {
            return;
        };
        if !is_heard && call == Some(was_in) && !self.client.is_blocked(before.user) {
            let sounds = self.client.only_sounds();
            let mut same = sounds.iter().filter(|s| s.user_id == before.user);
            let goes_on = same.any(|s| s.since == before.since);
            let says = match self.client.company_known() && !goes_on {
                true if before.bot => {
                    let what = before.from.as_deref().unwrap_or("its sound");
                    format!("The bot {} stopped playing {what}.", before.name)
                }
                true => {
                    let what = the_sound_of(before.from.as_deref());
                    format!("{} stopped sharing {what}.", before.name)
                }
                // The server says no. Why isn't told, so neither is it guessed here.
                false => format!("{} can't be listened to now.", before.sound_told()),
            };
            self.show_toast(says, None, cx);
        }
    }

    /// The sound `user` shares, as a screen reader says it after their name: whose, and who
    /// listens.
    pub(crate) fn sound_in_words(&self, user: UserId) -> Option<String> {
        let sounds = self.client.only_sounds();
        let sound = sounds.iter().find(|sound| sound.user_id == user)?;
        let mut said = format!("sharing {}", the_sound_of(sound.from.as_deref()));
        if self.client.listening_to() == Some(user) {
            said.push_str(", you're listening");
        }
        let others = self.heard_by(user)?.names.into_iter();
        let others: Vec<String> = others.filter(|name| name != YOU).collect();
        match &others[..] {
            [] => {}
            [one] => said.push_str(&format!(", {one} listens")),
            several => said.push_str(&format!(", {} listen", listed(several))),
        }
        Some(said)
    }

    /// Who listens to what `user` shares, if they share a sound.
    pub(crate) fn heard_by(&self, user: UserId) -> Option<Watchers> {
        let sounds = self.client.only_sounds();
        let sound = sounds.into_iter().find(|sound| sound.user_id == user)?;
        Some(self.taking(user, sound.listeners, Doing::Listen))
    }
}

#[cfg(test)]
mod shell_tests;
