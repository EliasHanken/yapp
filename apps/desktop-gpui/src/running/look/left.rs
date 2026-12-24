//! What isn't saved when the page closes, for as long as the app runs: the page is made anew
//! each time it opens, so it leaves this here when it goes (in memory only, never written
//! down).

use std::collections::HashMap;

use gpui::{App, Global};
use yapp_domain::{UserId, WorkspaceId};

use super::Went;
use super::draft::Draft;

/// Whose page, and of which workspace.
pub(super) type Whose = (UserId, WorkspaceId);

#[derive(Default)]
struct Unsaved(HashMap<Whose, Left>);

impl Global for Unsaved {}

#[derive(Clone, Default)]
pub(super) struct Left {
    pub draft: Draft,
    /// The name typed, if it's a new one.
    pub name: Option<String>,
}

impl Left {
    fn is_empty(&self) -> bool {
        self.draft.changes().is_empty() && self.name.is_none()
    }

    /// Leave it for the next time the page opens, if there's anything.
    pub(super) fn keep(self, whose: Whose, cx: &mut App) {
        if !self.is_empty() {
            cx.default_global::<Unsaved>().0.insert(whose, self);
        }
    }

    pub(super) fn take(whose: Whose, cx: &mut App) -> Option<Left> {
        cx.default_global::<Unsaved>().0.remove(&whose)
    }

    /// Without what `went` saved.
    fn after(mut self, went: &Went) -> Left {
        if let Some(page) = &went.page {
            match went.look_done {
                true => self.draft = Draft::of(&page.look),
                false => self.draft.follow(&page.look),
            }
        }
        self.name = self.name.filter(|_| went.name.is_none());
        self
    }
}

/// A save came to its end after the page closed: what it saved isn't kept.
pub(super) fn saved_after_closing(whose: Whose, went: &Went, cx: &mut App) {
    if let Some(left) = Left::take(whose, cx) {
        left.after(went).keep(whose, cx);
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ProfileColour;
    use yapp_protocol::look::LookDto;

    use super::super::draft::tests::a_cut;
    use super::super::tests::page_of;
    use super::*;

    #[test]
    fn what_a_save_did_after_closing_is_no_longer_unsaved() {
        let mut draft = Draft::of(&LookDto::default());
        draft.picked(a_cut());
        let left = Left {
            draft,
            name: Some("Owls".into()),
        };
        let look = LookDto {
            colour: Some(ProfileColour::Coral),
            ..LookDto::default()
        };
        let failed = left.clone().after(&Went {
            failed: Some("No connection.".into()),
            ..Went::default()
        });
        assert_eq!(failed.draft.changes(), ["the icon", "the colour"]);
        assert!(failed.name.is_some());

        let looks_so = left.after(&Went {
            page: Some(page_of(look)),
            look_done: true,
            failed: Some("That name is taken.".into()),
            ..Went::default()
        });
        assert!(looks_so.draft.changes().is_empty());
        assert!(!looks_so.is_empty(), "the name isn't saved");
        let all = looks_so.after(&Went {
            name: Some("Owls".into()),
            ..Went::default()
        });
        assert!(all.is_empty());
    }
}
