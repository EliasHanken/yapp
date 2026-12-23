//! Keeping someone out of one channel (`channel.bans.v1`): from their menu, a dialog asks
//! how long and why ([`dialog`]); from the channel's menu, who is kept out now, each with
//! Let back in ([`list`]). Both only for those the server would let. For the person it
//! happens to, [`crate::channel_gone`] says it, in the words here.

mod dialog;
mod list;
#[cfg(test)]
mod shell_tests;

use std::rc::Rc;

use gpui::{AppContext as _, Context, Window};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, Power, UserId};
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;
use crate::errors;
use crate::local_time;
use crate::member_roles::LevelHere;
use crate::person_menu::MenuPlace;
use crate::shell::{ModalKind, Shell};
use crate::ui::toast::OnUndo;
use dialog::{KeepOutDialog, KeepOutEvent};
use list::{KeptOutEvent, KeptOutList};

/// How long, in minutes, with its label; `None` until they're let back in.
const FOR: [(Option<u32>, &str); 4] = [
    (Some(60), "1 hour"),
    (Some(24 * 60), "1 day"),
    (Some(7 * 24 * 60), "1 week"),
    (None, "No end"),
];

/// When it ends, as you'd read it now: "today 17:00".
fn when(until: OffsetDateTime) -> String {
    yapp_domain::when::describe(local_time::wall_clock(until), local_time::now())
}

/// What the page says to someone kept out of `place`, and under it until when.
pub(crate) fn told(place: &str, until: Option<OffsetDateTime>) -> (String, String) {
    let title = format!("A moderator is keeping you out of {place}");
    let detail = match until {
        Some(until) => format!("You can read it again {}.", when(until)),
        None => "It lasts until a moderator lets you back in.".into(),
    };
    (title, detail)
}

/// The same as one line, of the `places` you weren't looking at; `None` of none.
pub(crate) fn told_briefly(
    places: &[(String, Option<OffsetDateTime>)],
    call_ended: bool,
) -> Option<String> {
    let mut line = match places {
        [] => return None,
        [(place, None)] => format!("A moderator is keeping you out of {place}"),
        [(place, Some(until))] => {
            format!(
                "A moderator is keeping you out of {place} until {}",
                when(*until)
            )
        }
        many => format!("A moderator is keeping you out of {} channels", many.len()),
    };
    if call_ended {
        line.push_str(". Your call there ended");
    }
    Some(line)
}

/// A person and the channel to keep them out of.
#[derive(Debug, Clone, PartialEq)]
struct Whom {
    user: UserDto,
    channel: ChannelId,
    /// The channel as it's said: `#general`.
    place: String,
}

impl Shell {
    /// How `channel` is said in a sentence; `None` for a conversation or one that isn't
    /// listed.
    fn channel_in_words(&self, channel: ChannelId) -> Option<String> {
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let found = channels.find(|c| c.id == channel)?;
        Some(crate::voice::prose_name(found))
    }

    /// The channel `user`'s menu, opened at `place`, may keep them out of, and its name:
    /// the one it was opened in, if you're above them there.
    pub(crate) fn keeps_out_of(
        &self,
        user: UserId,
        place: MenuPlace,
    ) -> Option<(ChannelId, String)> {
        let channel = match place {
            MenuPlace::Window if self.page_open() => None,
            MenuPlace::Window
            | MenuPlace::Author(..)
            | MenuPlace::ThreadAuthor
            | MenuPlace::Stage(_) => self.channel,
            MenuPlace::VoiceList(_) => self.client.voice_channel_of(user),
            MenuPlace::Conversation(_) => None,
        }?;
        let name = self.channel_in_words(channel)?;
        let mine = self.standing_in_workspace_of(channel)?;
        let theirs = self
            .member_roles
            .level_here(self.workspace_of(channel)?, user);
        // Someone who left isn't kept out: there's nobody to look for in the workspace.
        let LevelHere::Known(theirs @ Some(_)) = theirs else {
            return None;
        };
        // Who made a room can't be kept out of it.
        let made_it = (self.client.room(channel)).is_some_and(|room| room.made_by == Some(user));
        let may = self.client.server_has_channel_bans()
            && user != self.client.user_id()
            && mine.may_on(Power::BanFromChannel, theirs)
            && !made_it;
        may.then_some((channel, name))
    }

    /// Ask how long and why to keep `user` out of `channel`, called `place`.
    pub(crate) fn ask_to_keep_out(
        &mut self,
        user: UserDto,
        channel: ChannelId,
        place: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let whom = Whom {
            user,
            channel,
            place,
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| KeepOutDialog::new(rt, client, theme, whom, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let KeepOutEvent::Done(whom) = event {
                this.say_kept_out(whom.clone(), cx);
            }
        });
        self.open_modal(ModalKind::KeepOut, dialog, sub, window, cx);
    }

    /// They're kept out now: say so, with Undo.
    fn say_kept_out(&mut self, whom: Whom, cx: &mut Context<Self>) {
        let text = format!(
            "{} is kept out of {}",
            shown_name(&whom.user),
            whom.place.clone()
        );
        let undo: OnUndo<Self> = Rc::new(move |this, _, cx| this.let_back_in(whom.clone(), cx));
        // They may be in the list of people beside the channel.
        self.channels_changed(cx);
        self.show_toast(text, Some(undo), cx);
    }

    fn let_back_in(&mut self, whom: Whom, cx: &mut Context<Self>) {
        let (client, channel, user) = (self.client.clone(), whom.channel, whom.user.id);
        let job = (self.rt).spawn(async move { client.let_back_in(channel, user).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let name = shown_name(&whom.user);
                let line = match result {
                    Ok(Ok(())) => format!("{name} can read {} again", whom.place),
                    Ok(Err(e)) => format!(
                        "{name} is still kept out: {}",
                        errors::user_message(&e, "the server")
                    ),
                    Err(e) => format!("{name} is still kept out: {e}"),
                };
                this.channels_changed(cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// Whether you may see who is kept out of `channel`, and let them back in.
    pub(crate) fn sees_kept_out(&self, channel: ChannelId) -> bool {
        let standing = self.standing_in_workspace_of(channel);
        self.client.server_has_channel_bans()
            && standing.is_some_and(|me| me.may(Power::BanFromChannel))
    }

    /// Who is kept out of `channel` now.
    pub(crate) fn open_kept_out(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.channel_in_words(channel) else {
            return;
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let list = cx.new(|cx| KeptOutList::new(rt, client, theme, channel, place, window, cx));
        let sub = cx.subscribe_in(&list, window, |this, _, event, window, cx| match event {
            KeptOutEvent::Dismiss => this.close_modal(window, cx),
            KeptOutEvent::Changed => this.channels_changed(cx),
        });
        self.open_modal(ModalKind::KeptOut, list, sub, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_kept_out_reads_where_and_until_when_and_nothing_of_who() {
        let (title, detail) = told("#general", None);
        assert_eq!(title, "A moderator is keeping you out of #general");
        assert_eq!(detail, "It lasts until a moderator lets you back in.");
        let soon = OffsetDateTime::now_utc() + time::Duration::days(1);
        let (_, detail) = told("#general", Some(soon));
        assert!(detail.starts_with("You can read it again tomorrow "));

        let general = || ("#general".to_owned(), None);
        assert_eq!(told_briefly(&[], false), None);
        assert_eq!(
            told_briefly(&[general()], false).as_deref(),
            Some("A moderator is keeping you out of #general")
        );
        assert_eq!(
            told_briefly(&[("lounge".into(), None)], true).as_deref(),
            Some("A moderator is keeping you out of lounge. Your call there ended")
        );
        let line = told_briefly(&[("#general".into(), Some(soon))], false).unwrap();
        assert!(line.contains("#general until tomorrow "), "{line}");
        assert_eq!(
            told_briefly(&[general(), general()], false).as_deref(),
            Some("A moderator is keeping you out of 2 channels")
        );
    }
}
