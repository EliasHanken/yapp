//! Focus, Mixed or Play (`tone.v1`): each workspace's tone as the server last said, and
//! your own choice for this device, which goes before it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use yapp_domain::{Known as _, Tone, WorkspaceId};
use yapp_protocol::http::{ListWorkspacesResponse, SetToneRequest};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// Your own choice, by its spelling; anything else is "as each workspace has it".
const KEY: &str = "tone";

#[derive(Default)]
pub(crate) struct Tones {
    /// The server lets a workspace choose.
    server: AtomicBool,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    workspaces: HashMap<WorkspaceId, Tone>,
    /// Your own choice, once it's been read: it's asked for with every picture drawn.
    own: Option<Option<Tone>>,
}

impl Tones {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server said whether workspaces have one, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.server.store(server, Ordering::Relaxed);
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        self.lock().workspaces = dir.workspaces.iter().map(|w| (w.id, w.tone)).collect();
    }
}

impl ClientHandle {
    /// Whether a workspace can choose its tone on this server: offer it only then.
    pub fn server_has_tones(&self) -> bool {
        self.shared.tones.server.load(Ordering::Relaxed)
    }

    /// `workspace`'s own tone; Mixed until the server has said.
    pub fn workspace_tone(&self, workspace: WorkspaceId) -> Tone {
        let known = self.shared.tones.lock();
        let tone = known.workspaces.get(&workspace).copied();
        tone.filter(|tone| tone.is_known()).unwrap_or_default()
    }

    /// Your own choice on this device; `None` goes by the workspace.
    pub fn own_tone(&self) -> Option<Tone> {
        let read = || {
            let stored = self.shared.cache.pref(KEY).ok().flatten();
            stored.as_deref().and_then(Tone::parse)
        };
        *self.shared.tones.lock().own.get_or_insert_with(read)
    }

    /// How it is for you in `workspace`, or in a conversation (`None`).
    pub fn tone_in(&self, workspace: Option<WorkspaceId>) -> Tone {
        let theirs = || workspace.map(|ws| self.workspace_tone(ws));
        self.own_tone().or_else(theirs).unwrap_or_default()
    }

    /// Choose your own on this device, or go by the workspace again.
    pub async fn set_own_tone(&self, tone: Option<Tone>) -> Result<()> {
        let stored = tone.map_or("", Tone::as_str);
        self.shared.cache.set_pref(KEY, stored).await?;
        self.shared.tones.lock().own = Some(tone);
        Ok(())
    }

    /// Choose `workspace`'s tone, for everyone in it who hasn't chosen their own (its
    /// owner and admins).
    pub async fn set_workspace_tone(&self, workspace: WorkspaceId, tone: Tone) -> Result<()> {
        if !self.server_has_tones() {
            return Err(ClientError::ServerOutdated);
        }
        let path = format!("/v1/workspaces/{workspace}/tone");
        let body = SetToneRequest { tone };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.refresh_workspaces().await
    }

    /// As if the server had said `workspace` is `tone`, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_tone(&self, workspace: WorkspaceId, tone: Tone) {
        self.shared.tones.connected(true);
        self.shared.tones.lock().workspaces.insert(workspace, tone);
    }
}
