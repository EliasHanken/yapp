//! Who a page and what's said about it can name: the people of its workspace. Their names are
//! drawn as mentions are in a message, and pressing one opens that person's card. A name nobody
//! here has is only words, and so are `@here` and `@channel`, which tell nobody from a page.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, Global, SharedString};
use yapp_client_core::ClientHandle;
use yapp_client_core::format::Segment;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;

use crate::job::Jobs;
use crate::mention_pills::{Named, Pill, pills};

/// Usernames, in lowercase.
type Usernames = Rc<HashSet<String>>;

/// The people of each workspace a page was opened of, by whose account. A view that draws their
/// names observes this.
#[derive(Default)]
pub(super) struct Everyone(HashMap<(UserId, WorkspaceId), Usernames>);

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
        let people = workspace.and_then(|w| all?.0.get(&(client.user_id(), w)).cloned());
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
        let mut all = self.pills(text);
        let links = segments.iter().filter(|s| s.style.link.is_some());
        let links: Vec<_> = links.map(|s| s.range.clone()).collect();
        all.retain(|pill| {
            let apart =
                |l: &std::ops::Range<usize>| l.end <= pill.range.start || pill.range.end <= l.start;
            links.iter().all(apart)
        });
        all
    }
}

/// `members` are the people of `workspace` now. Bots are told nothing from a page.
pub(super) fn learn(me: UserId, workspace: WorkspaceId, members: &[MemberDto], cx: &mut App) {
    let people = members.iter().map(|m| &m.user).filter(|user| !user.bot);
    let people: HashSet<String> = people.map(|user| user.username.to_lowercase()).collect();
    let known = cx.try_global::<Everyone>();
    let known = known.and_then(|all| all.0.get(&(me, workspace)));
    if known.is_none_or(|known| **known != people) {
        let all = &mut cx.default_global::<Everyone>().0;
        all.insert((me, workspace), Rc::new(people));
    }
}

/// A page of `workspace` is open: ask who's there now. Those last seen will do until then, and
/// without a connection.
pub(super) fn ask(workspace: WorkspaceId, client: &ClientHandle, rt: &Jobs, cx: &mut App) {
    let me = client.user_id();
    let is_known = cx
        .try_global::<Everyone>()
        .is_some_and(|all| all.0.contains_key(&(me, workspace)));
    if !is_known && let Some(seen) = client.remembered_people(workspace) {
        learn(me, workspace, &seen.members, cx);
    }
    let client = client.clone();
    let job = rt.spawn(async move { client.members(workspace).await });
    cx.spawn(async move |cx| match job.await {
        Ok(Ok(members)) => {
            cx.update(|cx| learn(me, workspace, &members, cx));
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
