//! Telling a workspace's people that who is in it changed: someone joined, left or was
//! taken out, or an app came or went. Their apps ask again who is there; the frame
//! (`directory.changed`) names nobody and no place. A few hear at a time
//! ([`crate::hub::Hub::tell_in_turns`]), and what changes while they're being told waits for
//! one more round, so many joining at once don't cost everybody a request each.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use yapp_domain::{UserId, WorkspaceId};

use crate::app::AppState;
use crate::error::AppError;

/// Between two rounds in one workspace.
const PAUSE: Duration = Duration::from_millis(500);

/// The workspaces whose people are being told, and whether they need telling once more.
#[derive(Default)]
pub struct Rounds(Mutex<HashMap<WorkspaceId, bool>>);

impl Rounds {
    /// `workspace`'s people changed. Whether to begin telling them: else it's being done, and
    /// one more round follows.
    fn begin(&self, workspace: WorkspaceId) -> bool {
        let mut going = self.lock();
        let under_way = going.contains_key(&workspace);
        going.insert(workspace, under_way);
        !under_way
    }

    /// A round is over. Whether another is due; if not, this was the last.
    fn another(&self, workspace: WorkspaceId) -> bool {
        let mut going = self.lock();
        let due = going.insert(workspace, false).unwrap_or(false);
        if !due {
            going.remove(&workspace);
        }
        due
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<WorkspaceId, bool>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl AppState {
    /// Who is in `workspace` changed, which is committed: its members' apps ask again.
    /// Returns at once. Best effort: an app that hears nothing finds out when it next asks.
    pub(crate) fn members_changed(&self, workspace: WorkspaceId) {
        if !self.members_told.begin(workspace) {
            return;
        }
        let state = self.clone();
        tokio::spawn(async move {
            let rounds = async {
                loop {
                    match members_of(&state, workspace).await {
                        Ok(members) => state.hub.tell_in_turns(members).await,
                        Err(e) => {
                            tracing::warn!(error = %e, %workspace, "telling a workspace's members failed")
                        }
                    }
                    if !state.members_told.another(workspace) {
                        return;
                    }
                    tokio::time::sleep(PAUSE).await;
                }
            };
            tokio::select! {
                () = rounds => {}
                () = state.shutdown.cancelled() => {}
            }
        });
    }
}

async fn members_of(state: &AppState, workspace: WorkspaceId) -> Result<Vec<UserId>, AppError> {
    let mut conn = state.pool.acquire().await?;
    crate::workspaces::member_ids(&mut conn, workspace).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changes_while_people_are_told_waits_for_one_more_round() {
        let rounds = Rounds::default();
        let (a, b) = (WorkspaceId::new(), WorkspaceId::new());
        assert!(rounds.begin(a));
        assert!(!rounds.begin(a), "it's being told");
        assert!(!rounds.begin(a));
        assert!(rounds.begin(b), "each workspace on its own");
        assert!(rounds.another(a), "for both");
        assert!(!rounds.another(a));
        assert!(rounds.begin(a), "the next is told at once");
        assert!(!rounds.another(b));
        assert!(!rounds.another(a));
        assert!(rounds.lock().is_empty(), "nothing is kept");
    }
}
