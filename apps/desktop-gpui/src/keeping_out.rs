//! Keeping someone out of one channel (`channel.bans.v1`): from their menu, a dialog asks
//! how long and why ([`dialog`]); from the channel's menu, who is kept out now, each with
//! Let back in ([`list`]). The menu of someone kept out of it lets them back in too, or
//! changes how long ([`known`]). All of it only for those the server would let. For the
//! person it happens to, [`crate::channel_gone`] says it, in the words here.

mod dialog;
pub(crate) mod known;
mod list;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod undo_tests;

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
use known::{Before, Term};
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
    pub(crate) fn channel_in_words(&self, channel: ChannelId) -> Option<String> {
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
            | MenuPlace::Stage(_)
            | MenuPlace::SmallFace(_) => self.channel,
            MenuPlace::VoiceList(_) | MenuPlace::CallBox(_) | MenuPlace::Listening(_) => {
                self.client.voice_channel_of(user)
            }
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

    /// The channel [`Self::keeps_out_of`] names, if `user` is kept out of it now, and what
    /// keeps them out.
    pub(crate) fn kept_out_of(
        &self,
        user: UserId,
        place: MenuPlace,
    ) -> Option<(ChannelId, String, Term)> {
        let (channel, name) = self.keeps_out_of(user, place)?;
        let term = self.kept_out_here.term(channel, user)?;
        Some((channel, name, term))
    }

    /// Ask who is kept out of the open channel, for the menu of someone there, if you may
    /// know.
    pub(crate) fn look_who_is_kept_out(&mut self, cx: &mut Context<Self>) {
        let here = self.channel.filter(|channel| self.sees_kept_out(*channel));
        let Some(channel) = here.filter(|_| !self.fixture) else {
            return;
        };
        let number = self.kept_out_here.ask(channel);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.channel_bans(channel).await });
        cx.spawn(async move |this, cx| {
            // Unknown, the menu offers to keep them out: done twice, it only replaces the first.
            let Ok(Ok(bans)) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.kept_out_here.arrived(number, bans) {
                    cx.notify();
                }
            });
        })
        .detach();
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
        self.open_keep_out(whom, None, window, cx);
    }

    /// Ask how long, from now on, `user` is kept out of `channel`. `term` is what holds now.
    pub(crate) fn ask_how_long(
        &mut self,
        user: UserDto,
        channel: ChannelId,
        place: String,
        term: Term,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let whom = Whom {
            user,
            channel,
            place,
        };
        self.open_keep_out(whom, Some(term), window, cx);
    }

    fn open_keep_out(
        &mut self,
        whom: Whom,
        now: Option<Term>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| KeepOutDialog::new(rt, client, theme, whom, now, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let KeepOutEvent::Done(whom, before) = event {
                this.say_kept_out(whom.clone(), before.clone(), cx);
            }
        });
        self.open_modal(ModalKind::KeepOut, dialog, sub, window, cx);
    }

    /// They're kept out now: say so, with Undo if it's known what was `before`.
    fn say_kept_out(&mut self, whom: Whom, before: Before, cx: &mut Context<Self>) {
        let text = format!(
            "{} is kept out of {}",
            shown_name(&whom.user),
            whom.place.clone()
        );
        let undo: Option<OnUndo<Self>> = match before {
            Before::Nothing => Some(Rc::new(move |this, _, cx| {
                this.let_back_in(whom.clone(), true, cx)
            })),
            Before::This(term) => Some(Rc::new(move |this, _, cx| {
                this.keep_out_as_before(whom.clone(), term.clone(), cx)
            })),
            Before::Unknown => None,
        };
        self.bans_changed(cx);
        self.show_toast(text, undo, cx);
    }

    /// Let `user` back into `channel`, called `place`.
    pub(crate) fn let_back_into(
        &mut self,
        user: UserDto,
        channel: ChannelId,
        place: String,
        cx: &mut Context<Self>,
    ) {
        let whom = Whom {
            user,
            channel,
            place,
        };
        self.let_back_in(whom, false, cx);
    }

    /// Keep them out as `term` did, for what is left of it.
    fn keep_out_as_before(&mut self, whom: Whom, term: Term, cx: &mut Context<Self>) {
        let Some(minutes) = term.left(OffsetDateTime::now_utc()) else {
            // It would have ended by now.
            return self.let_back_in(whom, true, cx);
        };
        let (client, channel, user) = (self.client.clone(), whom.channel, whom.user.id);
        let job = (self.rt)
            .spawn(async move { client.keep_out(channel, user, minutes, &term.reason).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let name = shown_name(&whom.user);
                let line = match result {
                    Ok(Ok(())) => format!("{name} is kept out of {} as before", whom.place),
                    Ok(Err(e)) => format!(
                        "Couldn't undo that for {name}: {}",
                        errors::user_message(&e, "the server")
                    ),
                    Err(e) => format!("Couldn't undo that for {name}: {e}"),
                };
                this.bans_changed(cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// Let them back in. When that `undoes` something there's no Undo of it in turn.
    fn let_back_in(&mut self, whom: Whom, undoes: bool, cx: &mut Context<Self>) {
        let (client, channel, user) = (self.client.clone(), whom.channel, whom.user.id);
        let job = (self.rt).spawn(async move {
            let before = match undoes {
                true => Before::Unknown,
                false => Before::of(&client, channel, user).await,
            };
            client.let_back_in(channel, user).await.map(|()| before)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let name = shown_name(&whom.user);
                let line = match result {
                    Ok(Ok(before)) => return this.say_let_back_in(whom, before, cx),
                    Ok(Err(e)) => format!(
                        "{name} is still kept out: {}",
                        errors::user_message(&e, "the server")
                    ),
                    Err(e) => format!("{name} is still kept out: {e}"),
                };
                this.bans_changed(cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// They're back in: say so, with Undo if something kept them out `before`.
    fn say_let_back_in(&mut self, whom: Whom, before: Before, cx: &mut Context<Self>) {
        let text = format!("{} can read {} again", shown_name(&whom.user), whom.place);
        let term = match before {
            Before::This(term) => Some(term),
            Before::Nothing | Before::Unknown => None,
        };
        let undo = term.map(|term| -> OnUndo<Self> {
            Rc::new(move |this, _, cx| this.keep_out_as_before(whom.clone(), term.clone(), cx))
        });
        self.bans_changed(cx);
        self.show_toast(text, undo, cx);
    }

    /// Someone was kept out or let back in: they may be in the list of people beside the
    /// channel, and their menu says which.
    fn bans_changed(&mut self, cx: &mut Context<Self>) {
        self.channels_changed(cx);
        self.look_who_is_kept_out(cx);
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
            KeptOutEvent::Changed => this.bans_changed(cx),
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
