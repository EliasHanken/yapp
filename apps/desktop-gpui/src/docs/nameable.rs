//! Who a page and what's said about it can name: the people of its workspace. Their names are
//! drawn as mentions are in a message, and pressing one opens that person's card. A name nobody
//! here has is only words, and so are `@here` and `@channel`, which tell nobody from a page.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, Global, SharedString};
use yapp_client_core::format::Segment;
use yapp_client_core::{AccountKey, ClientHandle};
use yapp_domain::WorkspaceId;
use yapp_protocol::http::MemberDto;

use crate::job::Jobs;
use crate::mention_pills::{Named, Pill, outside_links, pills};

/// Usernames, in lowercase.
type Usernames = Rc<HashSet<String>>;

/// The people of each workspace a page was opened of, by whose account. A view that draws their
/// names observes this.
#[derive(Default)]
pub(super) struct Everyone(HashMap<(AccountKey, WorkspaceId), Usernames>);

impl Global for Everyone {}

/// Whose names are drawn in one page.
#[derive(Clone, PartialEq)]
pub(crate) struct Nameable {
    you: SharedString,
    people: Usernames,
}

impl Nameable {
    /// In a page of `workspace`, as far as its people are known.
    pub(super) fn of(client: &ClientHandle, workspace: Option<WorkspaceId>, cx: &App) -> Self {
        let all = cx.try_global::<Everyone>();
        let people = workspace.and_then(|w| all?.0.get(&(client.account_key(), w)).cloned());
        Nameable {
            you: client.user().username.into(),
            people: people.unwrap_or_default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn these(you: &str, others: &[&str]) -> Self {
        Nameable {
            you: you.to_owned().into(),
            people: Rc::new(others.iter().map(|name| name.to_lowercase()).collect()),
        }
    }

    /// Whether `name` (`@ada`) is drawn as somebody's.
    pub(super) fn has(&self, name: &str) -> bool {
        !self.pills(name).is_empty()
    }

    /// Those named in `text`.
    pub(crate) fn pills(&self, text: &str) -> Vec<Pill> {
        let mut all = pills(text, &self.you);
        all.retain(|pill| match pill.named {
            Named::You => true,
            Named::Everyone => false,
            Named::Someone => {
                let name = text[pill.range.clone()].trim_start_matches('@');
                self.people.contains(&name.to_lowercase())
            }
        });
        all
    }

    /// The same where `text` is read: a name in a link is the link's.
    pub(super) fn pills_in(&self, text: &str, segments: &[Segment]) -> Vec<Pill> {
        outside_links(self.pills(text), segments)
    }
}

/// `members` are the people of `workspace` now. Bots are told nothing from a page.
pub(super) fn learn(
    whose: AccountKey,
    workspace: WorkspaceId,
    members: &[MemberDto],
    cx: &mut App,
) {
    let people = members.iter().map(|m| &m.user).filter(|user| !user.bot);
    let people: HashSet<String> = people.map(|user| user.username.to_lowercase()).collect();
    let known = cx.try_global::<Everyone>();
    let known = known.and_then(|all| all.0.get(&(whose, workspace)));
    if known.is_none_or(|known| **known != people) {
        let all = &mut cx.default_global::<Everyone>().0;
        all.insert((whose, workspace), Rc::new(people));
    }
}

/// A page of `workspace` is open: ask who's there now. Those last seen will do until then, and
/// without a connection.
pub(super) fn ask(workspace: WorkspaceId, client: &ClientHandle, rt: &Jobs, cx: &mut App) {
    let whose = client.account_key();
    let is_known = cx
        .try_global::<Everyone>()
        .is_some_and(|all| all.0.contains_key(&(whose, workspace)));
    if !is_known && let Some(seen) = client.remembered_people(workspace) {
        learn(whose, workspace, &seen.members, cx);
    }
    let client = client.clone();
    let job = rt.spawn(async move { client.members(workspace).await });
    cx.spawn(async move |cx| match job.await {
        Ok(Ok(members)) => {
            cx.update(|cx| learn(whose, workspace, &members, cx));
        }
        Ok(Err(e)) => log::warn!("asking who a page may name: {e}"),
        Err(e) => log::warn!("asking who a page may name: {e}"),
    })
    .detach();
}

/// Whether the people of some workspace are known, and `name` is one.
#[cfg(test)]
pub(super) fn knows(name: &str, cx: &App) -> bool {
    let all = cx.try_global::<Everyone>();
    all.is_some_and(|all| all.0.values().any(|people| people.contains(name)))
}

#[cfg(test)]
mod tests {
    use yapp_client_core::format::rendered;

    use super::*;

    #[gpui::test]
    fn who_can_be_named_is_known_for_one_account(cx: &mut gpui::TestAppContext) {
        let (_rt, client, _dir) = crate::form::testing::offline_client();
        let here = WorkspaceId::new();
        let tom = crate::role_look::tests::a_member("Tom", yapp_domain::Role::Member, &[]);
        cx.update(|cx| {
            learn(client.account_key(), here, &[tom], cx);
            assert!(Nameable::of(&client, Some(here), cx).has("@tom"));
            for (other, _dir) in crate::equal_ids_tests::others_with_the_same_ids(&client) {
                assert!(!Nameable::of(&other, Some(here), cx).has("@tom"));
            }
        });
    }

    fn named(text: &str) -> Vec<(String, Named)> {
        let shown = rendered(text);
        let all = Nameable::these("elias", &["Tom", "ada.l"]);
        let pills = all.pills_in(&shown.text, &shown.segments).into_iter();
        pills
            .map(|p| (shown.text[p.range].to_owned(), p.named))
            .collect()
    }

    #[test]
    fn only_people_who_are_here_are_named() {
        let text = "@Tom, @ELIAS and @ada.l. Not @nobody, @here or @channel, nor me@tom";
        let tom = |name: &str| (name.to_owned(), Named::Someone);
        assert_eq!(
            named(text),
            [
                tom("@Tom"),
                ("@ELIAS".to_owned(), Named::You),
                tom("@ada.l")
            ]
        );
    }

    #[test]
    fn a_name_in_a_link_is_the_links() {
        assert_eq!(named("[ask @tom](https://a.example)"), []);
        assert_eq!(named("[ask](https://a.example) @tom").len(), 1);
    }
}
