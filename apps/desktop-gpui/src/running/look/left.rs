//! What isn't saved when the page closes, for as long as the app runs: the page is made anew
//! each time it opens, so it leaves this here when it goes (in memory only, never written
//! down).

use std::collections::HashMap;

use gpui::{App, Global, WeakEntity};
use yapp_client_core::AccountKey;
use yapp_domain::{UserId, WorkspaceId};

use super::draft::Draft;
use super::{LookPage, Went};

/// Whose page, and of which workspace.
pub(super) type Whose = (AccountKey, WorkspaceId);

#[derive(Default)]
struct Unsaved {
    left: HashMap<Whose, Left>,
    /// Pages opened again before the save the last one closed on was done.
    waiting: HashMap<Whose, WeakEntity<LookPage>>,
}

impl Global for Unsaved {}

#[derive(Clone, Default)]
pub(super) struct Left {
    pub draft: Draft,
    /// The name typed, if it's a new one.
    pub name: Option<NewName>,
    /// A save was on its way.
    pub saving: bool,
}

/// A name typed for a workspace that was called `instead_of`.
#[derive(Clone, Debug)]
pub(super) struct NewName {
    pub typed: String,
    pub instead_of: String,
    /// Someone else changed it meanwhile.
    pub changed_too: bool,
}

impl Left {
    fn is_empty(&self) -> bool {
        self.draft.changes().is_empty() && self.name.is_none() && !self.saving
    }

    /// Leave it for the next time the page opens, if there's anything.
    pub(super) fn keep(self, whose: Whose, cx: &mut App) {
        if !self.is_empty() {
            cx.default_global::<Unsaved>().left.insert(whose, self);
        }
    }

    pub(super) fn take(whose: Whose, cx: &mut App) -> Option<Left> {
        cx.default_global::<Unsaved>().left.remove(&whose)
    }

    /// Without what `went` saved of what was `sent`.
    fn after(mut self, went: &Went, sent: &Left, you: UserId) -> Left {
        self.saving = false;
        if let Some(page) = &went.page {
            match went.look_done {
                true => self.draft.saved(&sent.draft, page),
                false => self.draft.follow(page, you),
            }
        }
        if let Some(name) = &went.name {
            let saved = sent.name.as_ref().map(|name| &name.typed);
            self.name = (self.name)
                .filter(|new| Some(&new.typed) != saved)
                .map(|new| NewName {
                    instead_of: name.clone(),
                    changed_too: false,
                    ..new
                });
        }
        self
    }
}

/// Whether a save that a page closed on is still on its way.
#[cfg(test)]
pub(in crate::running) fn is_saving(cx: &App) -> bool {
    (cx.try_global::<Unsaved>()).is_some_and(|all| all.left.values().any(|left| left.saving))
}

/// Have `page` told how the save goes that its last one closed on.
pub(super) fn wait(whose: Whose, page: WeakEntity<LookPage>, cx: &mut App) {
    cx.default_global::<Unsaved>().waiting.insert(whose, page);
}

/// The save of what was `sent` came to its end after the page closed: the one opened since
/// hears of it, or what it saved isn't kept.
pub(super) fn saved_after_closing(whose: Whose, went: Went, sent: &Left, cx: &mut App) {
    let waiting = cx.default_global::<Unsaved>().waiting.remove(&whose);
    if let Some(page) = waiting.and_then(|page| page.upgrade()) {
        page.update(cx, |page, cx| page.went(went, sent, cx));
    } else if let Some(left) = Left::take(whose, cx) {
        left.after(&went, sent, whose.0.user()).keep(whose, cx);
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ProfileColour;
    use yapp_protocol::look::LookDto;

    use super::super::draft::tests::a_cut;
    use super::super::tests::page_of;
    use super::*;

    #[gpui::test]
    fn whats_left_is_only_its_own_accounts(cx: &mut gpui::TestAppContext) {
        let mut draft = Draft::of(&LookDto::default());
        draft.picked(a_cut());
        let left = Left {
            draft,
            name: None,
            saving: false,
        };
        let [ida, elsewhere, bob] = crate::equal_ids_tests::keys();
        let here = WorkspaceId::new();
        cx.update(|cx| {
            left.keep((ida, here), cx);
            assert!(Left::take((elsewhere, here), cx).is_none());
            assert!(Left::take((bob, here), cx).is_none());
            assert!(Left::take((ida, here), cx).is_some());
        });
    }

    #[test]
    fn what_a_save_did_after_closing_is_no_longer_unsaved() {
        let mut draft = Draft::of(&LookDto::default());
        draft.picked(a_cut());
        let left = Left {
            draft,
            name: Some(NewName {
                typed: "Owls".into(),
                instead_of: "Night Owls".into(),
                changed_too: false,
            }),
            saving: true,
        };
        let (sent, you) = (left.clone(), UserId::new());
        let look = LookDto {
            colour: Some(ProfileColour::Coral),
            ..LookDto::default()
        };
        let failed = left.clone().after(
            &Went {
                failed: Some("No connection.".into()),
                ..Went::default()
            },
            &sent,
            you,
        );
        assert_eq!(failed.draft.changes(), ["the icon", "the colour"]);
        assert!(failed.name.is_some());

        let looks_so = left.after(
            &Went {
                page: Some(page_of(look)),
                look_done: true,
                failed: Some("That name is taken.".into()),
                ..Went::default()
            },
            &sent,
            you,
        );
        assert!(looks_so.draft.changes().is_empty());
        assert!(!looks_so.is_empty(), "the name isn't saved");
        let named = Went {
            name: Some("Owls".into()),
            ..Went::default()
        };
        let mut typed_on = looks_so.clone();
        if let Some(name) = &mut typed_on.name {
            name.typed = "Owls!".into();
        }
        let typed_on = typed_on.after(&named, &sent, you);
        assert_eq!(typed_on.name.expect("kept").instead_of, "Owls");
        assert!(looks_so.after(&named, &sent, you).is_empty());
    }
}
