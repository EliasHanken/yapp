//! Workspace custom emoji in the desktop app (M1.5 slice 3): each workspace's set with
//! its images on disk, loaded when you open one of its channels and again when it
//! changes; `:name:` in its messages and reactions shows the image.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, img, prelude::FluentBuilder as _, px,
};
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::http::CustomEmojiDto;

use crate::mention_pills;
use crate::shell::Shell;

/// A workspace's custom emoji, by name, with the local copy of each image (once fetched).
#[derive(Default)]
pub(crate) struct EmojiSet {
    pub(crate) by_name: BTreeMap<String, (CustomEmojiDto, Option<PathBuf>)>,
}

impl EmojiSet {
    pub(crate) fn image(&self, name: &str) -> Option<PathBuf> {
        self.by_name.get(name).and_then(|(_, path)| path.clone())
    }
}

/// The sets loaded so far, and the ones being loaded.
#[derive(Default)]
pub(crate) struct CustomEmoji {
    sets: HashMap<WorkspaceId, EmojiSet>,
    loading: HashSet<WorkspaceId>,
    /// Changed while loading: what's on the way is out of date.
    stale: HashSet<WorkspaceId>,
}

impl CustomEmoji {
    /// `workspace` changed: drop its set; one on the way will be out of date. Returns
    /// whether it was in use (to load again).
    fn changed(&mut self, workspace: WorkspaceId) -> bool {
        if self.loading.contains(&workspace) {
            self.stale.insert(workspace);
        }
        self.sets.remove(&workspace).is_some()
    }

    /// A load of `workspace` finished: keep `set` unless it went stale meanwhile, in
    /// which case `false` (load again).
    fn finished(&mut self, workspace: WorkspaceId, set: Option<EmojiSet>) -> bool {
        self.loading.remove(&workspace);
        if self.stale.remove(&workspace) {
            return false;
        }
        if let Some(set) = set {
            self.sets.insert(workspace, set);
        }
        true
    }
}

/// A run of a message line: plain text, or a custom emoji's name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Text(&'a str),
    Emoji(&'a str),
}

/// `line` cut into text and the `:name:`s that `known` accepts.
pub(crate) fn pieces<'a>(line: &'a str, known: impl Fn(&str) -> bool) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let (mut text_from, mut at) = (0, 0);
    while let Some(open) = line[at..].find(':').map(|i| at + i) {
        let Some(close) = line[open + 1..].find(':').map(|i| open + 1 + i) else {
            break;
        };
        let name = &line[open + 1..close];
        if known(name) {
            if text_from < open {
                out.push(Piece::Text(&line[text_from..open]));
            }
            out.push(Piece::Emoji(name));
            text_from = close + 1;
            at = close + 1;
        } else {
            // The closing colon may open the next name.
            at = close;
        }
    }
    if text_from < line.len() {
        out.push(Piece::Text(&line[text_from..]));
    }
    out
}

/// The names in `names` matching the `code` being typed: those starting with it first,
/// then those containing it, each in order; at most `limit`.
pub(crate) fn matching<'a>(
    code: &str,
    names: impl Iterator<Item = &'a String> + Clone,
    limit: usize,
) -> Vec<&'a String> {
    let starts = names.clone().filter(|n| n.starts_with(code));
    let contains = names.filter(|n| !n.starts_with(code) && n.contains(code));
    starts.chain(contains).take(limit).collect()
}

impl Shell {
    /// The workspace `channel` is in; `None` for a conversation.
    pub(crate) fn workspace_of(&self, channel: ChannelId) -> Option<WorkspaceId> {
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.id)
    }

    /// The open channel's workspace's custom emoji, if loaded.
    pub(crate) fn emoji_here(&self) -> Option<&EmojiSet> {
        let ws = self.workspace_of(self.channel?)?;
        self.custom_emoji.sets.get(&ws)
    }

    /// Load `workspace`'s custom emoji unless loaded or on the way.
    pub(crate) fn ensure_custom_emoji(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if self.fixture
            || self.custom_emoji.sets.contains_key(&workspace)
            || !self.custom_emoji.loading.insert(workspace)
        {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            let list = client.custom_emoji(workspace).await?;
            let mut set = EmojiSet::default();
            for emoji in list.iter() {
                // An image that fails to arrive shows as its `:name:`.
                let image = client.custom_emoji_file(emoji).await.ok();
                set.by_name
                    .insert(emoji.name.to_string(), (emoji.clone(), image));
            }
            Ok::<_, yapp_client_core::ClientError>(set)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let set = match result {
                    Ok(Ok(set)) => Some(set),
                    Ok(Err(e)) => {
                        log::warn!("loading custom emoji: {e}");
                        None
                    }
                    Err(e) => {
                        log::warn!("loading custom emoji: {e}");
                        None
                    }
                };
                if !this.custom_emoji.finished(workspace, set) {
                    this.ensure_custom_emoji(workspace, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `workspace`'s custom emoji changed: load them again if they're in use.
    pub(crate) fn custom_emoji_changed(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let here = self.channel.and_then(|c| self.workspace_of(c)) == Some(workspace);
        if self.custom_emoji.changed(workspace) || here {
            self.ensure_custom_emoji(workspace, cx);
        }
    }

    /// `body` with the open workspace's custom emoji as images, if it has any; `None`
    /// to show it as plain (selectable) text.
    pub(crate) fn render_body_with_emoji(
        &self,
        body: &str,
        color: gpui::Hsla,
    ) -> Option<AnyElement> {
        let set = self.emoji_here()?;
        let known = |name: &str| set.by_name.contains_key(name);
        let lines: Vec<Vec<Piece>> = body.lines().map(|l| pieces(l, known)).collect();
        if !lines.iter().flatten().any(|p| matches!(p, Piece::Emoji(_))) {
            return None;
        }
        let t = self.theme;
        let me = self.client.username();
        // Only emoji: show them large.
        let only_emoji = lines.iter().flatten().all(|p| {
            matches!(p, Piece::Emoji(_)) || matches!(p, Piece::Text(s) if s.trim().is_empty())
        });
        let size = if only_emoji { 40.0 } else { t.size.body * 1.35 };
        let rows = lines.into_iter().enumerate().map(|(row, line)| {
            let parts = line
                .into_iter()
                .enumerate()
                .flat_map(|(col, piece)| match piece {
                    Piece::Emoji(name) => {
                        let label = SharedString::from(format!(":{name}:"));
                        // An id lets an animated emoji play (GPUI keeps its frame there).
                        let id = SharedString::from(format!("emoji-{row}-{col}"));
                        let element = match set.image(name) {
                            Some(path) => img(path).id(id).size(px(size)).into_any_element(),
                            None => div().child(label).into_any_element(),
                        };
                        vec![element]
                    }
                    Piece::Text(text) => text
                        .split_whitespace()
                        .map(|word| mention_pills::word(word, me, &t))
                        .collect(),
                });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(t.size.body * 0.3))
                .min_h(px(t.size.body * 1.45))
                .children(parts)
        });
        Some(
            div()
                .text_color(color)
                .when(only_emoji, |d| d.py(px(2.0)))
                .children(rows)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(name: &str) -> bool {
        matches!(name, "blob_wave" | "ok2")
    }

    #[test]
    fn a_change_while_loading_drops_what_was_on_the_way() {
        let ws = WorkspaceId::new();
        let mut store = CustomEmoji::default();
        store.loading.insert(ws);
        store.changed(ws);
        assert!(!store.finished(ws, Some(EmojiSet::default())), "load again");
        assert!(!store.sets.contains_key(&ws));
        store.loading.insert(ws);
        assert!(store.finished(ws, Some(EmojiSet::default())));
        assert!(store.sets.contains_key(&ws));
        assert!(store.changed(ws), "in use: reload");
    }

    #[test]
    fn names_starting_with_the_code_come_first() {
        let names: Vec<String> = ["cat_jam", "jam", "jammy", "party"]
            .map(String::from)
            .to_vec();
        let found = matching("jam", names.iter(), 8);
        assert_eq!(found, vec!["jam", "jammy", "cat_jam"]);
        assert_eq!(matching("jam", names.iter(), 1), vec!["jam"]);
        assert!(matching("zzz", names.iter(), 8).is_empty());
    }

    #[test]
    fn known_names_in_colons_become_emoji() {
        assert_eq!(
            pieces("hi :blob_wave: there", known),
            vec![
                Piece::Text("hi "),
                Piece::Emoji("blob_wave"),
                Piece::Text(" there")
            ]
        );
        assert_eq!(
            pieces(":ok2::blob_wave:", known),
            vec![Piece::Emoji("ok2"), Piece::Emoji("blob_wave")]
        );
    }

    #[test]
    fn everything_else_stays_text() {
        assert_eq!(pieces("no emoji", known), vec![Piece::Text("no emoji")]);
        assert_eq!(
            pieces("at 10:30 :unknown: :blob_wave", known),
            vec![Piece::Text("at 10:30 :unknown: :blob_wave")]
        );
        assert_eq!(pieces("", known), Vec::<Piece>::new());
        assert_eq!(
            pieces("é:ok2:é", known),
            vec![Piece::Text("é"), Piece::Emoji("ok2"), Piece::Text("é")]
        );
    }
}
