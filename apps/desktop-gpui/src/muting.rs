//! Muting channels and conversations in the desktop app: a muted row is dimmed and
//! shows only mentions of you. The setting lives on the server, so the change reaches
//! your other devices through the channel list; here it shows on the click, and goes back
//! if the server refuses. Where the
//! server mutes for a while (`mute.timed.v1`), a channel's menu offers 1 hour, 8 hours or
//! a day; the row brightens again on time without asking the server ([`soonest_end`]).

use std::rc::Rc;
use std::time::Duration;

use gpui::Context;
use time::OffsetDateTime;
use yapp_client_core::cache::{ChannelSummary, DirectView, WorkspaceView};
use yapp_domain::ChannelId;

use crate::channel_menu::MuteFor;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

/// A change to a mute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Off,
    /// On, for this long; `None` until unmuted.
    On(Option<Duration>),
}

/// The soonest a mute for a while ends among `workspaces` and `directs`, if any does.
pub(crate) fn soonest_end(
    workspaces: &[WorkspaceView],
    directs: &[DirectView],
) -> Option<OffsetDateTime> {
    let channels = workspaces.iter().flat_map(|w| &w.channels);
    channels
        .filter(|c| c.muted)
        .map(|c: &ChannelSummary| c.muted_until)
        .chain(directs.iter().filter(|d| d.muted).map(|d| d.muted_until))
        .flatten()
        .min()
}

impl Shell {
    /// Did you mute `channel` (a workspace channel or a conversation)?
    pub(crate) fn is_muted(&self, channel: ChannelId) -> bool {
        self.mute_of(channel).0
    }

    /// Whether `channel` is muted, and when that ends by itself.
    fn mute_of(&self, channel: ChannelId) -> (bool, Option<OffsetDateTime>) {
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        channels
            .map(|c| (c.id, c.muted, c.muted_until))
            .chain(self.directs.iter().map(|d| (d.id, d.muted, d.muted_until)))
            .find(|(id, ..)| *id == channel)
            .map_or((false, None), |(_, muted, until)| (muted, until))
    }

    /// Mute the open channel or conversation until unmuted, or unmute it; a toast
    /// offers Undo.
    pub(crate) fn toggle_muted(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        match self.is_muted(channel) {
            true => self.unmute_channel(channel, cx),
            false => self.mute_channel(channel, MuteFor::Unmuted, cx),
        }
    }

    /// Mute `channel` for `how_long`; a toast offers Undo.
    pub(crate) fn mute_channel(
        &mut self,
        channel: ChannelId,
        how_long: MuteFor,
        cx: &mut Context<Self>,
    ) {
        let text = format!("Muted {}{}", self.muted_name(channel), how_long.said());
        let undo: OnUndo<Self> =
            Rc::new(move |this, _, cx| this.change_mute(channel, Change::Off, None, cx));
        self.show_toast(text, Some(undo), cx);
        let says_so = self.toasts.id();
        self.change_mute(channel, Change::On(how_long.duration()), says_so, cx);
    }

    /// Unmute `channel`; a toast offers Undo, which mutes it again until the same time.
    pub(crate) fn unmute_channel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let (_, until) = self.mute_of(channel);
        let text = format!("Unmuted {}", self.muted_name(channel));
        let undo: OnUndo<Self> = Rc::new(move |this, _, cx| {
            let left = until.map(|end| {
                let left = end - OffsetDateTime::now_utc();
                Duration::try_from(left).unwrap_or(Duration::from_secs(1))
            });
            this.change_mute(channel, Change::On(left), None, cx)
        });
        self.show_toast(text, Some(undo), cx);
        let says_so = self.toasts.id();
        self.change_mute(channel, Change::Off, says_so, cx);
    }

    /// How a toast names `channel`: `#general`, or the conversation's people.
    pub(crate) fn muted_name(&self, channel: ChannelId) -> String {
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        match channels.into_iter().find(|c| c.id == channel) {
            Some(ch) => crate::voice::prose_name(ch),
            None => self
                .directs
                .iter()
                .find(|d| d.id == channel)
                .map(|d| crate::people::conversation_name(&d.others))
                .unwrap_or_default(),
        }
    }

    /// Shown at once, and back as it was if the server refuses: then the toast that
    /// `says_so`, if one does, goes as well.
    fn change_mute(
        &mut self,
        channel: ChannelId,
        change: Change,
        says_so: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let job = match change {
            Change::Off => self.rt.spawn(self.client.set_muted(channel, false)),
            Change::On(how_long) => self.rt.spawn(self.client.mute_for(channel, how_long)),
        };
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let what = match change {
                    Change::On(_) => "Not muted",
                    Change::Off => "Not unmuted",
                };
                match result {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                if let Some(toast) = says_so {
                    this.toasts.take_back(toast);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// When the soonest mute for a while ends, read the lists again, so its row
    /// brightens on time. Called with each draw; it only starts a timer when that time
    /// changes.
    pub(crate) fn watch_mute_ends(&mut self, cx: &mut Context<Self>) {
        let next = soonest_end(&self.workspaces, &self.directs);
        if self.mute_end_watch.as_ref().map(|(at, _)| *at) == next {
            return;
        }
        self.mute_end_watch = next.map(|at| {
            let task = cx.spawn(async move |this, cx| {
                let left = Duration::try_from(at - OffsetDateTime::now_utc()).unwrap_or_default();
                // A moment past the end, so the cache reads it as over.
                cx.background_executor()
                    .timer(left + Duration::from_millis(500))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.mute_end_watch = None;
                    this.reload_workspaces();
                    cx.notify();
                });
            });
            (at, task)
        });
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_domain::{ChannelKind, ChannelMedium, Role, Seq, Standing, WorkspaceId};

    use super::*;

    fn channel(muted: bool, until: Option<OffsetDateTime>) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            name: "c".into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            contiguous_seq: Seq::ZERO,
            unread: 0,
            mentions: 0,
            topic: String::new(),
            muted,
            muted_until: until,
        }
    }

    #[test]
    fn the_soonest_end_of_a_mute_for_a_while_is_watched() {
        let (soon, later) = (
            datetime!(2026-12-18 15:00 UTC),
            datetime!(2026-12-18 22:00 UTC),
        );
        let ws = |channels| WorkspaceView {
            id: WorkspaceId::new(),
            name: "W".into(),
            standing: Standing::before_roles(Role::Member),
            channels,
        };
        assert_eq!(soonest_end(&[], &[]), None);
        let forever = ws(vec![channel(true, None), channel(false, None)]);
        assert_eq!(soonest_end(&[forever], &[]), None, "nothing ends by itself");
        let both = ws(vec![channel(true, Some(later)), channel(true, Some(soon))]);
        assert_eq!(soonest_end(&[both], &[]), Some(soon));
        let dm = DirectView {
            id: ChannelId::new(),
            others: Vec::new(),
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: true,
            muted_until: Some(soon),
        };
        let one = ws(vec![channel(true, Some(later))]);
        assert_eq!(soonest_end(&[one], &[dm]), Some(soon), "conversations too");
    }
}
