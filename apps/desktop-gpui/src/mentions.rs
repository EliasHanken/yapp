//! Mentions in the desktop app: `@` suggestions in the composer from the people who can
//! read the open channel, and highlighting messages that mention you. Matching is
//! `yapp_domain::mentions`; the counts come from the client cache.

use std::ops::Range;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_domain::ChannelId;
use yapp_protocol::http::UserDto;

use crate::composer::ComposeTarget;
use crate::shell::Shell;
use crate::theme::Theme;

/// How many people are suggested at most.
pub(crate) const MAX_SUGGESTED: usize = 8;

/// People to suggest for `query` (typed after `@`), not you: usernames starting with it
/// first, then display names with a word starting with it; case ignored. Everyone (up
/// to the limit) for an empty query.
pub(crate) fn matching_people<'a>(
    query: &str,
    people: &'a [UserDto],
    me: yapp_domain::UserId,
) -> Vec<&'a UserDto> {
    let query = query.to_lowercase();
    let others = || people.iter().filter(|p| p.id != me);
    let by_username = others().filter(|p| p.username.starts_with(&query));
    let by_display = others().filter(|p| {
        !p.username.starts_with(&query)
            && p.display_name
                .split_whitespace()
                .any(|w| w.to_lowercase().starts_with(&query))
    });
    by_username.chain(by_display).take(MAX_SUGGESTED).collect()
}

/// People suggested for the `@name` being typed at `range` in the composer.
pub(crate) struct MentionMatches {
    pub(crate) range: Range<usize>,
    pub(crate) found: Vec<UserDto>,
}

impl Shell {
    /// Fetch who can read `channel`, for suggestions. Kept from the last fetch meanwhile;
    /// without it there are no suggestions.
    pub(crate) fn load_channel_people(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.channel_members(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, _| match result {
                Ok(Ok(people)) => {
                    this.channel_people.insert(channel, people);
                }
                Ok(Err(e)) => log::warn!("loading who can read a channel: {e}"),
                Err(e) => log::warn!("loading who can read a channel: {e}"),
            });
        })
        .detach();
    }

    /// After a change in the composer: suggest people for an `@name` being typed.
    pub(crate) fn update_mention(
        &mut self,
        target: ComposeTarget,
        text: &str,
        cursor: usize,
        cx: &mut Context<Self>,
    ) {
        let found = yapp_domain::mention_at(text, cursor).and_then(|(range, query)| {
            let people = self.channel_people.get(&self.channel?)?;
            let found: Vec<UserDto> = matching_people(query, people, self.client.user_id())
                .into_iter()
                .cloned()
                .collect();
            (!found.is_empty()).then_some(MentionMatches { range, found })
        });
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        if found.is_some() || composer.mention.is_some() {
            composer.mention = found;
            cx.notify();
        }
    }

    fn use_mention(
        &mut self,
        target: ComposeTarget,
        range: Range<usize>,
        username: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer.mention = None;
        let typed = format!("@{username} ");
        composer
            .input
            .update(cx, |c, cx| c.replace(range, &typed, cx));
        cx.notify();
    }

    /// Tab with people suggested: take the first. Returns whether there were any.
    pub(crate) fn accept_first_mention(
        &mut self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(matches) = self.composer_mut(target).and_then(|c| c.mention.take()) else {
            return false;
        };
        if let Some(first) = matches.found.first() {
            self.use_mention(target, matches.range, &first.username.clone(), cx);
        }
        true
    }

    /// The people suggested for the `@name` being typed, above the composer.
    pub(crate) fn render_mention_matches(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let matches = self.composer(target)?.mention.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let choices = matches.found.iter().enumerate().map(|(i, person)| {
            let range = matches.range.clone();
            let username = person.username.clone();
            div()
                .id(("mention-match", i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(format!(
                    "{} (@{})",
                    person.display_name, person.username
                )))
                .tab_stop(true)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(2.0))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(
                    div()
                        .text_size(px(t.size.body))
                        .child(person.display_name.clone()),
                )
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(format!("@{}", person.username)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.use_mention(target, range.clone(), &username, cx);
                    this.focus_composer_of(target, window, cx);
                }))
        });
        Some(
            div()
                .id("mention-matches")
                .role(Role::ListBox)
                .aria_label("Matching people")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .mb(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.surface_base)
                .children(choices)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::UserId;

    fn person(username: &str, display: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: display.into(),
            avatar: None,
        }
    }

    fn names(found: Vec<&UserDto>) -> Vec<&str> {
        found.into_iter().map(|u| u.username.as_str()).collect()
    }

    #[test]
    fn usernames_first_then_display_name_words() {
        let me = person("me", "Me");
        let people = vec![
            person("alice", "Alice Smith"),
            person("bob", "Bob Alder"),
            person("al", "Al"),
            me.clone(),
        ];
        assert_eq!(
            names(matching_people("al", &people, me.id)),
            ["alice", "al", "bob"]
        );
        assert_eq!(names(matching_people("SMI", &people, me.id)), ["alice"]);
        assert_eq!(
            matching_people("", &people, me.id).len(),
            3,
            "everyone but you"
        );
        assert!(matching_people("me", &people, me.id).is_empty(), "not you");
        assert!(matching_people("zed", &people, me.id).is_empty());
    }
}
