//! The action registry: asks every source for a query, keeps what matches, groups it
//! by section (in [`Section::ORDER`]) and ranks it within each: a prefix match first,
//! then a word start, then a substring; among equals your recent picks first, then each
//! source's own order (sources in the order they were registered). With nothing typed
//! yet, recent picks are listed on their own, first, under Recent.

use std::collections::HashSet;

use super::action::{Action, ActionKey, Section};
use super::context::ActionContext;
use super::preview::Preview;
use super::rank::action_match;
use super::recents::Recents;
use super::scope::Scope;
use super::source::{ActionSource, Query};

/// The sources a list draws on.
pub struct Registry<'a> {
    sources: Vec<Box<dyn ActionSource + 'a>>,
    limit: usize,
}

impl Default for Registry<'_> {
    fn default() -> Self {
        Registry::new()
    }
}

impl<'a> Registry<'a> {
    /// How many actions a list shows at most, by default.
    pub const DEFAULT_LIMIT: usize = 8;

    pub fn new() -> Self {
        Registry {
            sources: Vec::new(),
            limit: Registry::DEFAULT_LIMIT,
        }
    }

    /// Add `source`, after those already added (it loses ties to them).
    pub fn with(mut self, source: impl ActionSource + 'a) -> Self {
        self.sources.push(Box::new(source));
        self
    }

    /// Show at most `limit` actions in all.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// The actions for `query` in `cx`, within `scope`: ranked, grouped, at most the
    /// limit.
    pub fn suggest(
        &self,
        query: Query<'_>,
        cx: &ActionContext,
        recents: &Recents,
        scope: Scope,
    ) -> Suggestions {
        let mut seen = HashSet::new();
        let mut ranked = Vec::new();
        for (from, source) in self.sources.iter().enumerate() {
            for (at, action) in source.actions(query, cx).into_iter().enumerate() {
                if !scope.includes(action.section) || !seen.insert(action.key.clone()) {
                    continue;
                }
                let Some(matched) = action_match(query.text, &action.terms, action.also) else {
                    continue;
                };
                let recent = recents.rank(&action.key);
                let shown = match recent {
                    Some(_) if query.text.is_empty() => Section::Recent,
                    _ => action.section,
                };
                // Recent picks are one list; elsewhere an action's heading splits its
                // section (each app's commands together).
                let heading = match shown {
                    Section::Recent => None,
                    _ => action.heading.clone(),
                };
                let order = (
                    shown,
                    heading,
                    matched,
                    recent.unwrap_or(usize::MAX),
                    from,
                    at,
                );
                ranked.push((order, action));
            }
        }
        ranked.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut groups: Vec<Group> = Vec::new();
        for ((section, heading, ..), action) in ranked.into_iter().take(self.limit) {
            match groups.last_mut() {
                Some(group) if group.section == section && group.heading == heading => {
                    group.actions.push(action)
                }
                _ => groups.push(Group {
                    section,
                    heading,
                    actions: vec![action],
                }),
            }
        }
        Suggestions { groups }
    }

    /// What `action` would do, from the source that offered it.
    pub fn preview(&self, action: &Action, cx: &ActionContext) -> Option<Preview> {
        self.sources.iter().find_map(|s| s.preview(action, cx))
    }
}

/// The actions under one heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub section: Section,
    /// Its own heading within the section (an app's name), if the section splits.
    pub heading: Option<String>,
    pub actions: Vec<Action>,
}

impl Group {
    /// What the list says over it: its own heading, else its section's.
    pub fn title(&self) -> &str {
        self.heading.as_deref().unwrap_or(self.section.title())
    }
}

/// Ranked actions, grouped by section in [`Section::ORDER`]. Lists index them flat, in
/// that order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Suggestions {
    groups: Vec<Group>,
}

impl Suggestions {
    /// `actions` as they are, under `section` (a list the app makes itself, such as a
    /// choice between apps).
    pub fn single(section: Section, actions: Vec<Action>) -> Self {
        if actions.is_empty() {
            return Suggestions::default();
        }
        Suggestions {
            groups: vec![Group {
                section,
                heading: None,
                actions,
            }],
        }
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// Every action, in list order.
    pub fn iter(&self) -> impl Iterator<Item = &Action> {
        self.groups.iter().flat_map(|g| g.actions.iter())
    }

    /// The action at `index` in list order.
    pub fn get(&self, index: usize) -> Option<&Action> {
        self.iter().nth(index)
    }

    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.actions.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The actions' keys, in list order (what a list's highlight follows).
    pub fn keys(&self) -> Vec<ActionKey> {
        self.iter().map(|a| a.key.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Timeline;
    use crate::composer::action::{Effect, Visual};
    use crate::composer::preview::Hint;
    use crate::composer::source::Trigger;
    use yapp_domain::ChannelId;

    fn action(source: &str, name: &str, section: Section) -> Action {
        Action {
            key: ActionKey::new(source, name),
            section,
            label: name.into(),
            usage: None,
            detail: None,
            trailing: None,
            visual: Visual::None,
            heading: None,
            spoken: name.into(),
            keys: None,
            terms: vec![name.into()],
            also: "",
            effect: Effect::Run,
        }
    }

    /// A source offering fixed actions for one trigger.
    struct Fixed {
        trigger: Trigger,
        actions: Vec<Action>,
    }

    impl ActionSource for Fixed {
        fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
            if query.trigger == self.trigger {
                self.actions.clone()
            } else {
                Vec::new()
            }
        }
    }

    fn fixed(trigger: Trigger, section: Section, names: &[&str]) -> Fixed {
        Fixed {
            trigger,
            actions: names.iter().map(|n| action("fixed", n, section)).collect(),
        }
    }

    fn cx() -> ActionContext {
        ActionContext::new(Timeline::Channel(ChannelId::new()))
    }

    fn labels(found: &Suggestions) -> Vec<&str> {
        found.iter().map(|a| a.label.as_str()).collect()
    }

    fn ask(
        registry: &Registry<'_>,
        trigger: Trigger,
        text: &str,
        recents: &Recents,
    ) -> Suggestions {
        registry.suggest(Query { trigger, text }, &cx(), recents, Scope::All)
    }

    #[test]
    fn a_prefix_ranks_first_then_a_word_start_then_a_substring() {
        let people = ["kalle", "Bob Alder", "Al Green", "al", "bob", "alice"];
        let registry = Registry::new().with(fixed(Trigger::Mention, Section::People, &people));
        let found = ask(&registry, Trigger::Mention, "al", &Recents::default());
        assert_eq!(
            labels(&found),
            ["Al Green", "al", "alice", "Bob Alder", "kalle"],
            "prefixes in the source's order, then the word start, then the substring"
        );
    }

    #[test]
    fn a_heading_keeps_its_actions_together_within_their_section() {
        let under = |name: &str, heading: &str| Action {
            heading: Some(heading.into()),
            ..action("app", name, Section::Apps)
        };
        let registry = Registry::new().with(Fixed {
            trigger: Trigger::Command,
            actions: vec![
                under("roll", "Demo"),
                under("rate", "Ratings"),
                under("remind", "Demo"),
                action("builtin", "reply", Section::Commands),
            ],
        });
        let found = ask(&registry, Trigger::Command, "r", &Recents::default());
        assert_eq!(labels(&found), ["reply", "roll", "remind", "rate"]);
        let titles: Vec<&str> = found.groups().iter().map(Group::title).collect();
        assert_eq!(titles, ["Built in", "Demo", "Ratings"]);
    }

    #[test]
    fn ties_keep_the_sources_order() {
        let registry = Registry::new()
            .with(fixed(Trigger::Command, Section::Apps, &["pin", "poll"]))
            .with(fixed(Trigger::Command, Section::Apps, &["pomodoro"]));
        let found = ask(&registry, Trigger::Command, "p", &Recents::default());
        assert_eq!(labels(&found), ["pin", "poll", "pomodoro"]);
    }

    #[test]
    fn recent_picks_get_a_boost_among_equals() {
        let registry = Registry::new().with(fixed(
            Trigger::Mention,
            Section::People,
            &["alice", "alan", "kalle"],
        ));
        let mut recents = Recents::default();
        recents.note(ActionKey::new("fixed", "kalle"));
        recents.note(ActionKey::new("fixed", "alan"));
        let found = ask(&registry, Trigger::Mention, "al", &recents);
        assert_eq!(
            labels(&found),
            ["alan", "alice", "kalle"],
            "a recent prefix first; a recent substring stays behind prefixes"
        );
        assert_eq!(found.groups().len(), 1, "no Recent group once you type");
    }

    #[test]
    fn with_nothing_typed_recent_picks_come_first_under_recent() {
        let registry = Registry::new().with(fixed(
            Trigger::Mention,
            Section::People,
            &["alice", "bob", "carla"],
        ));
        let mut recents = Recents::default();
        recents.note(ActionKey::new("fixed", "bob"));
        recents.note(ActionKey::new("fixed", "carla"));
        let found = ask(&registry, Trigger::Mention, "", &recents);
        let groups: Vec<(Section, Vec<&str>)> = found
            .groups()
            .iter()
            .map(|g| {
                (
                    g.section,
                    g.actions.iter().map(|a| a.label.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            groups,
            [
                (Section::Recent, vec!["carla", "bob"]),
                (Section::People, vec!["alice"]),
            ]
        );
    }

    #[test]
    fn groups_follow_the_section_order() {
        let registry = Registry::new()
            .with(fixed(Trigger::Palette, Section::Ai, &["send a summary"]))
            .with(fixed(Trigger::Palette, Section::People, &["sam"]))
            .with(fixed(Trigger::Palette, Section::Apps, &["standup"]))
            .with(fixed(Trigger::Palette, Section::Commands, &["send later"]));
        let found = ask(&registry, Trigger::Palette, "s", &Recents::default());
        let sections: Vec<Section> = found.groups().iter().map(|g| g.section).collect();
        assert_eq!(
            sections,
            [
                Section::Commands,
                Section::Apps,
                Section::People,
                Section::Ai
            ]
        );
        assert_eq!(found.len(), 4);
        assert_eq!(found.get(1).map(|a| a.label.as_str()), Some("standup"));
    }

    #[test]
    fn a_scope_keeps_its_own_sections() {
        let registry = Registry::new()
            .with(fixed(Trigger::Palette, Section::Commands, &["send later"]))
            .with(fixed(Trigger::Palette, Section::Apps, &["standup"]));
        let found = registry.suggest(
            Query {
                trigger: Trigger::Palette,
                text: "s",
            },
            &cx(),
            &Recents::default(),
            Scope::Apps,
        );
        assert_eq!(labels(&found), ["standup"]);
    }

    #[test]
    fn what_doesnt_match_is_left_out_and_the_list_is_capped() {
        let names: Vec<String> = (0..12).map(|i| format!("c{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let registry = Registry::new()
            .with(fixed(Trigger::Command, Section::Apps, &names))
            .limit(5);
        assert_eq!(
            ask(&registry, Trigger::Command, "c", &Recents::default()).len(),
            5
        );
        assert!(ask(&registry, Trigger::Command, "x", &Recents::default()).is_empty());
        assert!(
            ask(&registry, Trigger::Mention, "c", &Recents::default()).is_empty(),
            "not its trigger"
        );
    }

    #[test]
    fn a_key_offered_twice_is_listed_once() {
        let registry = Registry::new()
            .with(fixed(Trigger::Command, Section::Apps, &["poll"]))
            .with(fixed(Trigger::Command, Section::Apps, &["poll"]));
        assert_eq!(
            ask(&registry, Trigger::Command, "", &Recents::default()).len(),
            1
        );
    }

    /// A stand-in for a later AI source: offers one action in the palette, with a
    /// preview. It proves a new source plugs in with nothing else changed.
    struct FakeAi;

    impl ActionSource for FakeAi {
        fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
            match query.trigger {
                Trigger::Palette => vec![action("fake-ai", "Summarise this thread", Section::Ai)],
                _ => Vec::new(),
            }
        }

        fn preview(&self, action: &Action, _: &ActionContext) -> Option<Preview> {
            (action.key.source() == "fake-ai").then(|| Preview {
                title: action.label.clone(),
                body: "A short summary, only for you.".into(),
                facts: Vec::new(),
                hint: None::<Hint>,
            })
        }
    }

    #[test]
    fn a_new_source_plugs_in() {
        let registry = Registry::new()
            .with(fixed(Trigger::Palette, Section::Commands, &["send later"]))
            .with(FakeAi);
        let found = ask(&registry, Trigger::Palette, "sum", &Recents::default());
        let ai = found.groups().first().expect("its group");
        assert_eq!(ai.section, Section::Ai);
        assert_eq!(labels(&found), ["Summarise this thread"]);
        let summary = found.get(0).expect("listed");
        assert_eq!(
            registry.preview(summary, &cx()).map(|p| p.body),
            Some("A short summary, only for you.".into())
        );
        let later = action("fixed", "send later", Section::Commands);
        assert_eq!(registry.preview(&later, &cx()), None, "not its own");
    }
}
