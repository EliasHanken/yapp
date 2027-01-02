//! Channels in sections from the client (`sections.v1`,
//! docs/plans/2026-12-22-channel-sections.md): the sections of a workspace as the server
//! listed them for you, arranging them (those who manage channels), and what's only yours
//! and only here: which you folded, and Quiet, the channels you haven't opened for a
//! while. The server decides who may arrange, and is never told of folding or Quiet.

use std::sync::atomic::{AtomicBool, Ordering};

use reqwest::Method;
use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, SectionId, SectionName, WorkspaceId};
use yapp_protocol::sections::{
    ArrangeRequest, ListedOrder, PlaceChannelRequest, PlaceSectionRequest, SectionDto,
    SectionNameRequest,
};
use yapp_protocol::version::{SECTIONS, SECTIONS_ARRANGE};

use crate::cache::SectionView;
use crate::client::ClientHandle;
use crate::engine::now_ms;
use crate::error::{ClientError, Result};

/// How long after you last opened a channel it's quiet, in days.
pub const QUIET_AFTER_DAYS: i64 = 14;

const KEY: &str = "channel_list";

/// Whether the server has sections, and arranges them in one step, as of the last connection.
#[derive(Default)]
pub(crate) struct ServerSections {
    has: AtomicBool,
    arranges: AtomicBool,
}

impl ServerSections {
    /// Connected to a server with `features`.
    pub(crate) fn connected(&self, features: &[String]) {
        let named = |feature| features.iter().any(|f| f == feature);
        self.has.store(named(SECTIONS), Ordering::Relaxed);
        (self.arranges).store(named(SECTIONS_ARRANGE), Ordering::Relaxed);
    }
}

/// How you like the channel list on this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelListPrefs {
    /// Gather the channels you haven't opened for a while under Quiet. Off until you turn
    /// it on.
    pub quiet: bool,
    /// Quiet is open; it's folded otherwise.
    pub quiet_open: bool,
}

fn checked(name: &str) -> Result<SectionNameRequest> {
    let name = SectionName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
    Ok(SectionNameRequest {
        name: name.as_str().to_owned(),
    })
}

impl ClientHandle {
    /// Whether the server has sections (`sections.v1`), as of the last connection: offer
    /// to arrange channels only then; false until connected once.
    pub fn server_has_sections(&self) -> bool {
        self.shared.sections.has.load(Ordering::Relaxed)
    }

    /// Act as if the server had them, to test what's offered then.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_sections_for_tests(&self) {
        self.shared.sections.has.store(true, Ordering::Relaxed);
    }

    /// Asked of a server without them, nothing is sent.
    fn need_sections(&self) -> Result<()> {
        match self.server_has_sections() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// `workspace`'s sections, in order; the channels in none of them come first. Those
    /// held here also while offline.
    pub fn sections(&self, workspace: WorkspaceId) -> Result<Vec<SectionView>> {
        self.shared.cache.sections(workspace)
    }

    /// Whether the server arranges channels in one step (`sections.arrange.v1`), as of the
    /// last connection: offer a draft to save only then. False until connected once.
    pub fn server_arranges_at_once(&self) -> bool {
        self.shared.sections.arranges.load(Ordering::Relaxed)
    }

    /// `workspace`'s channels and sections in order, as held here: what to begin arranging
    /// from ([`ArrangeRequest::from`]). Temporary rooms have no place to choose, and aren't
    /// in it.
    pub fn listed_order(&self, workspace: WorkspaceId) -> Result<ListedOrder> {
        let mut channels = self.shared.cache.in_no_section(workspace)?;
        channels.retain(|c| self.room(*c).is_none());
        let sections = self.sections(workspace)?.into_iter();
        let sections = sections.map(|s| SectionDto {
            id: s.id,
            name: s.name,
            channels: s.channels,
        });
        Ok(ListedOrder {
            channels,
            sections: sections.collect(),
        })
    }

    /// Fold `section` on this device, or open it.
    pub fn fold_section(&self, section: SectionId, folded: bool) -> Result<()> {
        self.shared.cache.queue_fold(section, folded)
    }

    /// How you like the channel list on this device.
    pub fn channel_list_prefs(&self) -> ChannelListPrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Keep `prefs`, without waiting for it to be written.
    pub fn set_channel_list_prefs(&self, prefs: ChannelListPrefs) -> Result<()> {
        let json =
            serde_json::to_string(&prefs).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.shared.cache.queue_pref(KEY, &json)
    }

    /// You have `channel` open now, or are leaving it: it isn't quiet.
    pub fn note_opened(&self, channel: ChannelId) -> Result<()> {
        self.shared.cache.queue_opened(channel, now_ms())
    }

    /// The channels of `workspace` you haven't opened for [`QUIET_AFTER_DAYS`], in order.
    /// Never a voice channel.
    pub fn quiet_channels(&self, workspace: WorkspaceId) -> Result<Vec<ChannelId>> {
        let since = now_ms() - QUIET_AFTER_DAYS * 24 * 60 * 60 * 1000;
        self.shared.cache.unopened_since(workspace, since)
    }

    /// A change was made: read the list again, for [`sections`](Self::sections) to have
    /// it. If that fails the change stands all the same, so it's no failure of it, and
    /// asking again would make it twice; a later reading brings it.
    pub(crate) async fn read_changed_list(&self) {
        if let Err(e) = self.refresh_workspaces().await {
            tracing::warn!(error = %e, "reading the list after a change to it failed");
        }
    }

    /// Make a section in `workspace`, last (those who manage channels). In
    /// [`sections`](Self::sections) when this returns, as every change below, if the
    /// list could be read again.
    pub async fn create_section(&self, workspace: WorkspaceId, name: &str) -> Result<SectionId> {
        self.need_sections()?;
        let body = checked(name)?;
        let path = format!("/v1/workspaces/{workspace}/sections");
        let made: SectionDto = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        self.read_changed_list().await;
        Ok(made.id)
    }

    /// Rename `section` (those who manage channels).
    pub async fn rename_section(&self, section: SectionId, name: &str) -> Result<()> {
        self.need_sections()?;
        let body = checked(name)?;
        let path = format!("/v1/sections/{section}/name");
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.read_changed_list().await;
        Ok(())
    }

    /// Delete `section` (those who manage channels). Its channels stay, in no section.
    pub async fn delete_section(&self, section: SectionId) -> Result<()> {
        self.need_sections()?;
        let path = format!("/v1/sections/{section}");
        self.shared.api.send(Method::DELETE, &path).await?;
        self.read_changed_list().await;
        Ok(())
    }

    /// Move `section` right before `before`, or last (those who manage channels).
    pub async fn place_section(&self, section: SectionId, before: Option<SectionId>) -> Result<()> {
        self.need_sections()?;
        let path = format!("/v1/sections/{section}/place");
        let body = PlaceSectionRequest { before };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.read_changed_list().await;
        Ok(())
    }

    /// Move `channel` to `section`, or to none, right before `before` there, or last
    /// (those who manage channels).
    pub async fn place_channel(
        &self,
        channel: ChannelId,
        section: Option<SectionId>,
        before: Option<ChannelId>,
    ) -> Result<()> {
        self.need_sections()?;
        let path = format!("/v1/channels/{channel}/place");
        let body = PlaceChannelRequest { section, before };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.read_changed_list().await;
        Ok(())
    }

    /// Arrange `workspace` as `wanted` says (those who manage channels): all of it, or nothing
    /// if any of it is refused. The list is read again either way, so when it was refused as
    /// someone else changed something meanwhile, [`listed_order`](Self::listed_order) differs
    /// from [`ArrangeRequest::from`] when this returns, if it could be read.
    pub async fn arrange(&self, workspace: WorkspaceId, wanted: &ArrangeRequest) -> Result<()> {
        if !self.server_arranges_at_once() {
            return Err(ClientError::ServerOutdated);
        }
        let path = format!("/v1/workspaces/{workspace}/arrangement");
        let sent = self.shared.api.send_json(Method::PUT, &path, wanted).await;
        self.read_changed_list().await;
        sent?;
        Ok(())
    }
}
