//! The apps at work in the open channel's workspace, as any member sees them (M3): the
//! Details panel lists their bots under Apps, and pressing one opens its app card.
//! They're fetched the first time they're asked for and forgotten when channels or
//! people change, so the next ask fetches again.

use gpui::Context;
use yapp_client_core::ClientHandle;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::apps::WorkspaceAppDto;

use crate::remote::Remote;

/// One workspace's apps, as far as they're here.
pub struct WorkspaceApps {
    workspace: Option<WorkspaceId>,
    apps: Remote<Vec<WorkspaceAppDto>>,
}

impl Default for WorkspaceApps {
    fn default() -> Self {
        WorkspaceApps {
            workspace: None,
            apps: Remote::Loading,
        }
    }
}

impl WorkspaceApps {
    pub fn forget(&mut self) {
        self.workspace = None;
    }

    /// `workspace`'s apps as far as they're here; starts fetching them, and redraws the
    /// view (whose cache `slot` finds) when they arrive.
    pub fn get<V: 'static>(
        &mut self,
        workspace: WorkspaceId,
        client: &ClientHandle,
        rt: &tokio::runtime::Handle,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut WorkspaceApps,
    ) -> &Remote<Vec<WorkspaceAppDto>> {
        if self.workspace != Some(workspace) {
            self.workspace = Some(workspace);
            self.apps = Remote::Loading;
            let client = client.clone();
            let job = rt.spawn(async move { client.workspace_apps(workspace).await });
            cx.spawn(async move |this, cx| {
                let result = Remote::from_result(job.await);
                let _ = this.update(cx, |view, cx| {
                    let cache = slot(view);
                    // A newer ask (another workspace, or after a change) owns the cache.
                    if cache.workspace == Some(workspace) && matches!(cache.apps, Remote::Loading)
                    {
                        cache.apps = result;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        &self.apps
    }

    /// The app whose bot is `bot`, if it's here and at work.
    pub fn of_bot(&self, bot: UserId) -> Option<&WorkspaceAppDto> {
        match &self.apps {
            Remote::Loaded(apps) => apps.iter().find(|a| a.bot.id == bot),
            _ => None,
        }
    }
}
