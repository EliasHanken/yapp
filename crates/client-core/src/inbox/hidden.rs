//! Reports rows you finished: hidden on this device until a new report comes, since a
//! moderator may see a report they aren't allowed to close.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use yapp_domain::WorkspaceId;

/// How many reports waited in each workspace whose row is hidden.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct HiddenReports(BTreeMap<WorkspaceId, u32>);

impl HiddenReports {
    pub(super) fn hide(&mut self, workspace: WorkspaceId, open: u32) {
        self.0.insert(workspace, open);
    }

    pub(super) fn show(&mut self, workspace: WorkspaceId) {
        self.0.remove(&workspace);
    }

    pub(super) fn hides(&self, workspace: WorkspaceId) -> bool {
        self.0.contains_key(&workspace)
    }

    pub(super) fn workspaces(&self) -> Vec<WorkspaceId> {
        self.0.keys().copied().collect()
    }

    /// The server says `open` wait in `workspace`; `before` is what it said last on this
    /// connection. Fewer of those you hid stay hidden. More, or another number after
    /// being away, may be a new one: shown again. Returns whether anything changed.
    pub(super) fn told(&mut self, workspace: WorkspaceId, before: Option<u32>, open: u32) -> bool {
        match self.0.get_mut(&workspace) {
            None => false,
            Some(hidden) if *hidden == open => false,
            Some(hidden) if before.is_some_and(|b| open < b) && open > 0 => {
                *hidden = open;
                true
            }
            Some(_) => {
                self.0.remove(&workspace);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_row_comes_back_with_a_new_report_and_not_before() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let mut hidden = HiddenReports::default();
        assert!(!hidden.told(ws, None, 2));
        hidden.hide(ws, 2);
        assert!(hidden.hides(ws) && !hidden.hides(other));
        assert!(!hidden.told(ws, None, 2), "connecting again says the same");
        assert!(hidden.hides(ws));
        assert!(hidden.told(ws, Some(2), 1), "one was closed");
        assert!(hidden.hides(ws), "the other is one you hid");
        assert!(hidden.told(ws, Some(1), 2), "a new one");
        assert!(!hidden.hides(ws));
    }

    #[test]
    fn a_number_that_changed_while_away_shows_the_row() {
        let ws = WorkspaceId::new();
        for open in [1, 3] {
            let mut hidden = HiddenReports::default();
            hidden.hide(ws, 2);
            hidden.told(ws, None, open);
            assert!(!hidden.hides(ws), "{open}: one of them may be new");
        }
    }
}
