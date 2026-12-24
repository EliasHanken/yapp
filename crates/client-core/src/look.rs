//! How workspaces look (`look.v1`): each one's icon and banner as the server last said,
//! kept on this device so they're there at once when the app opens, and changing them. What
//! you chose for yourself ([`OwnLook`]) stays on this device and goes before that.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use yapp_domain::{LookPictureId, ProfileColour, WorkspaceId, WorkspaceName};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::look::{
    BannerDto, IconDto, LookDto, LookPageDto, LookPictureDto, PutLookBackRequest,
    RenameWorkspaceRequest, SetLookRequest,
};
use yapp_protocol::reports::{ReportReason, ReportRequest, ReportedLook};

use crate::cache::Cache;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};
use crate::paths::attachments_dir;

/// The looks as last told, as JSON by workspace.
const TOLD: &str = "looks";
/// What you chose for yourself, likewise.
const OWN: &str = "own_looks";
/// What you want to see of them all, as JSON.
const SHOWN: &str = "looks_shown";

type ByWorkspace<T> = HashMap<WorkspaceId, T>;

/// How you want to see a workspace, whatever its look says. Nobody is told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnLook {
    pub colour: Option<ProfileColour>,
    /// Its made-up icon is shown instead.
    pub hides_picture: bool,
    /// Nothing is shown under its name.
    pub hides_banner: bool,
}

/// What you want to see of how workspaces look, whichever it is. Nobody is told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LooksShown {
    pub hides_banners: bool,
    /// The open channel looks as it does everywhere else.
    pub hides_colours: bool,
}

impl OwnLook {
    /// `look` as you want to see it.
    fn over(self, mut look: LookDto) -> LookDto {
        look.colour = self.colour.or(look.colour);
        if self.hides_picture && matches!(look.icon, IconDto::Picture { .. }) {
            look.icon = IconDto::Name;
        }
        if self.hides_banner {
            look.banner = BannerDto::None;
        }
        look
    }
}

/// Where on a workspace's look a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookPlace {
    Icon,
    Banner,
}

impl LookPlace {
    fn path(self) -> &'static str {
        match self {
            LookPlace::Icon => "icon-picture",
            LookPlace::Banner => "banner-picture",
        }
    }
}

#[derive(Default)]
pub(crate) struct Looks {
    /// The server lets a workspace choose one.
    server: AtomicBool,
    /// Once they've been read: they're asked for with every icon drawn. Those that aren't
    /// made up only.
    known: Mutex<Option<ByWorkspace<LookDto>>>,
    /// Once they've been read. Those with something chosen only.
    own: Mutex<Option<ByWorkspace<OwnLook>>>,
    /// Once it's been read.
    shown: Mutex<Option<LooksShown>>,
}

impl Looks {
    /// The server said whether workspaces have one, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.server.store(server, Ordering::Relaxed);
    }

    fn of(&self, cache: &Cache, workspace: WorkspaceId) -> LookDto {
        let mut known = lock(&self.known);
        let known = known.get_or_insert_with(|| kept(cache, TOLD));
        known.get(&workspace).cloned().unwrap_or_default()
    }

    fn own(&self, cache: &Cache, workspace: WorkspaceId) -> OwnLook {
        let mut own = lock(&self.own);
        let own = own.get_or_insert_with(|| kept(cache, OWN));
        own.get(&workspace).copied().unwrap_or_default()
    }

    /// Take what the workspace list says, and keep it if it's new.
    pub(crate) fn take_directory(&self, cache: &Cache, dir: &ListWorkspacesResponse) {
        let told: ByWorkspace<LookDto> = (dir.workspaces.iter())
            .filter(|w| !w.look.is_made_up())
            .map(|w| (w.id, w.look.clone()))
            .collect();
        let mut known = lock(&self.known);
        if *known.get_or_insert_with(|| kept(cache, TOLD)) == told {
            return;
        }
        let stored = as_json(&told).and_then(|json| cache.queue_pref(TOLD, &json));
        if let Err(e) = stored {
            tracing::warn!(error = %e, "keeping how workspaces look failed");
        }
        *known = Some(told);
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

fn as_json(looks: &impl Serialize) -> Result<String> {
    serde_json::to_string(looks).map_err(|e| ClientError::Corrupt(e.to_string()))
}

/// What's kept on this device as `key`; nothing if it can't be read.
fn kept<T: DeserializeOwned + Default>(cache: &Cache, key: &str) -> T {
    let stored = cache.pref(key).ok().flatten();
    stored
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

impl ClientHandle {
    /// Whether a workspace can choose how it looks on this server, and get a new name:
    /// offer either only then.
    pub fn server_has_looks(&self) -> bool {
        self.shared.looks.server.load(Ordering::Relaxed)
    }

    fn need_looks(&self) -> Result<()> {
        match self.server_has_looks() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// How `workspace` looks, as the server last said; also while offline.
    pub fn look(&self, workspace: WorkspaceId) -> LookDto {
        self.shared.looks.of(&self.shared.cache, workspace)
    }

    /// How `workspace` looks to you: [`look`](Self::look) with what you chose for yourself.
    pub fn look_for_you(&self, workspace: WorkspaceId) -> LookDto {
        let mut own = self.own_look(workspace);
        own.hides_banner |= self.looks_shown().hides_banners;
        own.over(self.look(workspace))
    }

    /// What you want to see of them all.
    pub fn looks_shown(&self) -> LooksShown {
        let read = || kept(&self.shared.cache, SHOWN);
        *lock(&self.shared.looks.shown).get_or_insert_with(read)
    }

    /// See them all this way from now on, on this device.
    pub fn set_looks_shown(&self, shown: LooksShown) -> Result<()> {
        self.shared.cache.queue_pref(SHOWN, &as_json(&shown)?)?;
        *lock(&self.shared.looks.shown) = Some(shown);
        Ok(())
    }

    /// What you chose for yourself about `workspace`.
    pub fn own_look(&self, workspace: WorkspaceId) -> OwnLook {
        self.shared.looks.own(&self.shared.cache, workspace)
    }

    /// See `workspace` this way from now on, on this device.
    pub fn set_own_look(&self, workspace: WorkspaceId, look: OwnLook) -> Result<()> {
        let cache = &self.shared.cache;
        let mut own = lock(&self.shared.looks.own);
        let own = own.get_or_insert_with(|| kept(cache, OWN));
        match look == OwnLook::default() {
            true => own.remove(&workspace),
            false => own.insert(workspace, look),
        };
        cache.queue_pref(OWN, &as_json(own)?)
    }

    /// `workspace`'s look and the one before it, for those who may change it.
    pub async fn look_page(&self, workspace: WorkspaceId) -> Result<LookPageDto> {
        self.need_looks()?;
        let path = format!("/v1/workspaces/{workspace}/look");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Give `workspace` the look `look`, changed from version `version` of it. Pictures are
    /// [sent](Self::send_look_picture) first.
    pub async fn set_look(
        &self,
        workspace: WorkspaceId,
        look: LookDto,
        version: u32,
    ) -> Result<LookPageDto> {
        self.need_looks()?;
        let path = format!("/v1/workspaces/{workspace}/look");
        let body = SetLookRequest { look, version };
        let page = self.shared.api.ask_json(Method::PUT, &path, &body).await?;
        self.read_changed_list().await;
        Ok(page)
    }

    /// Make the look before this one `workspace`'s again, if version `version` is still
    /// the one it has.
    pub async fn put_look_back(&self, workspace: WorkspaceId, version: u32) -> Result<LookPageDto> {
        self.need_looks()?;
        let path = format!("/v1/workspaces/{workspace}/look/put-back");
        let body = PutLookBackRequest { version };
        let page = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        self.read_changed_list().await;
        Ok(page)
    }

    /// Send `picture`, for a look of `workspace` to show at `place`: still, and of exactly
    /// the size it's shown at.
    pub async fn send_look_picture(
        &self,
        workspace: WorkspaceId,
        place: LookPlace,
        picture: Vec<u8>,
    ) -> Result<LookPictureId> {
        self.need_looks()?;
        let path = format!("/v1/workspaces/{workspace}/look/{}", place.path());
        let sent: LookPictureDto = self.shared.api.send_picture(&path, picture).await?;
        Ok(sent.id)
    }

    /// A local copy of a look's picture, downloaded the first time and kept (a picture
    /// never changes under its id). [`ClientError::NotShown`] if it's damaged.
    pub async fn look_picture_file(&self, id: LookPictureId) -> Result<PathBuf> {
        let path = attachments_dir(&self.shared.cache_path).join(format!("look-{id}"));
        let url = format!("/v1/look-pictures/{id}");
        let fetch = async { Ok(self.shared.api.get_bytes(&url).await?) };
        let path = self.shared.kept_files.get(path, fetch).await?;
        self.shared.looked.picture_at(path).await
    }

    /// Give `workspace` a new name (those who manage the workspace).
    pub async fn rename_workspace(&self, workspace: WorkspaceId, name: &str) -> Result<()> {
        self.need_looks()?;
        let name =
            WorkspaceName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let path = format!("/v1/workspaces/{workspace}/name");
        let body = RenameWorkspaceRequest {
            name: name.as_str().to_owned(),
        };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.read_changed_list().await;
        Ok(())
    }

    /// Report how `workspace` looks to the server's admins.
    pub async fn report_look(
        &self,
        workspace: WorkspaceId,
        reason: ReportReason,
        note: &str,
    ) -> Result<()> {
        self.need_looks()?;
        let req = ReportRequest {
            message: None,
            user: None,
            friend_request: None,
            look: Some(ReportedLook {
                workspace_id: workspace,
            }),
            reason,
            note: note.trim().to_owned(),
            to_instance: false,
        };
        Ok(self.shared.api.report(&req).await?)
    }

    /// Let `workspace`, whose look was taken away, choose one again (the server's admins).
    pub async fn allow_look(&self, workspace: WorkspaceId) -> Result<()> {
        self.need_looks()?;
        let path = format!("/v1/admin/workspaces/{workspace}/look-lock");
        let none = serde_json::json!({});
        (self.shared.api.send_json(Method::DELETE, &path, &none)).await?;
        Ok(())
    }

    /// As if the server had said `workspace` looks like `look`, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_look(&self, workspace: WorkspaceId, look: LookDto) {
        let looks = &self.shared.looks;
        looks.connected(true);
        let mut known = lock(&looks.known);
        known.get_or_insert_default().insert(workspace, look);
    }

    /// As if picture `id` had been fetched and was `file`, likewise.
    #[cfg(feature = "testing")]
    pub fn pretend_look_picture(&self, id: LookPictureId, file: &[u8]) -> std::io::Result<()> {
        let dir = attachments_dir(&self.shared.cache_path);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("look-{id}")), file)
    }
}
