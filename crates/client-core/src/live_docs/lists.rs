//! Which of a workspace's docs somebody has open, for as long as its list is shown.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use yapp_domain::{DocId, UserId, WorkspaceId};
use yapp_protocol::docs_live::DocsOpen;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::panels::a_moment;

const AGAIN: Duration = Duration::from_secs(5);

/// Who has which docs of a workspace open, of those you see.
pub type DocsOpenNow = HashMap<DocId, OpenBy>;

/// Who has a doc open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenBy {
    pub people: Vec<UserId>,
    /// How many more there are, whom the server only counts.
    pub more: u32,
}

/// The lists that are shown here.
#[derive(Default)]
pub(super) struct Lists(Mutex<Shown>);

#[derive(Default)]
struct Shown {
    connected: bool,
    lists: HashMap<WorkspaceId, List>,
}

#[derive(Default)]
struct List {
    held: usize,
    /// Goes up with everything that makes an earlier question pointless.
    turn: u64,
    open: DocsOpenNow,
}

/// A workspace's list of docs that's shown for as long as this is held.
pub struct WatchingDocs {
    workspace: WorkspaceId,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for WatchingDocs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("WatchingDocs")
            .field(&self.workspace)
            .finish()
    }
}

impl WatchingDocs {
    /// Who has what open, as last told ([`ClientEvent::DocsOpenChanged`]).
    pub fn now(&self) -> DocsOpenNow {
        let shown = self.shared.live_docs.lists.lock();
        let list = shown.lists.get(&self.workspace);
        list.map(|list| list.open.clone()).unwrap_or_default()
    }
}

impl Drop for WatchingDocs {
    fn drop(&mut self) {
        let (sh, workspace) = (&self.shared, self.workspace);
        {
            let mut shown = sh.live_docs.lists.lock();
            let Some(list) = shown.lists.get_mut(&workspace) else {
                return;
            };
            list.held -= 1;
            if list.held > 0 {
                return;
            }
            shown.lists.remove(&workspace);
        }
        ask(sh.clone(), workspace, None, Duration::ZERO);
    }
}

impl Lists {
    fn lock(&self) -> MutexGuard<'_, Shown> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn disconnected(&self, sh: &Shared) {
        let mut shown = self.lock();
        shown.connected = false;
        for (workspace, list) in &mut shown.lists {
            list.turn += 1;
            list.open.clear();
            let _ = sh.events.send(ClientEvent::DocsOpenChanged(*workspace));
        }
    }

    pub(super) fn connected(&self, sh: &Arc<Shared>, has: bool) {
        let workspaces: Vec<WorkspaceId> = {
            let mut shown = self.lock();
            shown.connected = has;
            shown.lists.keys().copied().collect()
        };
        for workspace in workspaces {
            self.begin(sh, workspace);
        }
    }

    /// Ask to be told of `workspace`'s, if its list is shown and there's somebody to ask: whether
    /// that is so.
    fn begin(&self, sh: &Arc<Shared>, workspace: WorkspaceId) -> bool {
        let turn = {
            let mut shown = self.lock();
            let connected = shown.connected;
            let Some(list) = shown.lists.get_mut(&workspace).filter(|_| connected) else {
                return false;
            };
            list.turn += 1;
            list.turn
        };
        ask(sh.clone(), workspace, Some(turn), a_moment())
    }

    fn is_on(&self, workspace: WorkspaceId, turn: Option<u64>) -> bool {
        let shown = self.lock();
        let list = shown.lists.get(&workspace);
        list.map(|list| list.turn) == turn
    }

    pub(super) fn hear(&self, sh: &Shared, open: DocsOpen) {
        if let Some(list) = self.lock().lists.get_mut(&open.workspace_id) {
            list.open = (open.docs.into_iter())
                .map(|doc| {
                    let (people, more) = (doc.people, doc.more);
                    (doc.doc_id, OpenBy { people, more })
                })
                .collect();
        }
        let _ = sh
            .events
            .send(ClientEvent::DocsOpenChanged(open.workspace_id));
    }
}

/// Say that `workspace`'s list is shown, or with no `turn` that it isn't, `after` a while, until
/// it's heard or isn't so any more. What changed before it was heard is told to nobody, so then
/// the list is fetched, also if the server won't have it. Answers whether it's asked at all.
fn ask(sh: Arc<Shared>, workspace: WorkspaceId, turn: Option<u64>, after: Duration) -> bool {
    if sh.offline || tokio::runtime::Handle::try_current().is_err() {
        return false;
    }
    let jobs = sh.live_docs_jobs.clone();
    jobs.spawn(async move {
        let path = format!("/v1/workspaces/{workspace}/docs/watching");
        let how = match turn {
            Some(_) => Method::PUT,
            None => Method::DELETE,
        };
        let mut after = after;
        loop {
            let asked = async {
                tokio::time::sleep(after).await;
                if !sh.live_docs.lists.is_on(workspace, turn) {
                    return true;
                }
                let none = serde_json::json!({});
                let sent = sh.api.send_json(how.clone(), &path, &none).await;
                if sent.is_err_and(|e| !e.is_refusal()) {
                    return turn.is_none();
                }
                if turn.is_some() {
                    let _ = sh.events.send(ClientEvent::DocsChanged(workspace));
                }
                true
            };
            let done = tokio::select! {
                done = asked => done,
                () = sh.cancel.cancelled() => true,
            };
            if done {
                return;
            }
            after = AGAIN;
        }
    });
    true
}

impl super::LiveDocs {
    pub(crate) fn docs_open(sh: &Shared, open: DocsOpen) {
        sh.live_docs.lists.hear(sh, open);
    }

    /// Which docs there are in `workspace`, or who sees them, changed. Whoever shows its list has
    /// to say so again then, and it's fetched once after that. Fetched before, too, it would be
    /// fetched twice.
    pub(crate) fn list_changed(sh: &Arc<Shared>, workspace: WorkspaceId) {
        if !sh.live_docs.lists.begin(sh, workspace) {
            let _ = sh.events.send(ClientEvent::DocsChanged(workspace));
        }
    }
}

impl ClientHandle {
    /// Hear who has which docs of `workspace` open, and when the list itself changes
    /// ([`ClientEvent::DocsChanged`]), for as long as the answer is held. Needs a tokio runtime.
    pub fn watch_docs(&self, workspace: WorkspaceId) -> WatchingDocs {
        let lists = &self.shared.live_docs.lists;
        let is_first = {
            let mut shown = lists.lock();
            let list = shown.lists.entry(workspace).or_default();
            list.held += 1;
            list.held == 1
        };
        if is_first {
            lists.begin(&self.shared, workspace);
        }
        WatchingDocs {
            workspace,
            shared: self.shared.clone(),
        }
    }
}
