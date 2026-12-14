//! Stickers suggested for what you're typing (M1.5 slice 7): when the composer holds a
//! short phrase that starts a word of a sticker's name, those stickers show above it;
//! click one to send it instead of the text. Matching runs here, on the stickers this
//! device already has (the open workspace's and yours), never on the server.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, img, px,
};
use yapp_client_core::Stickers;
use yapp_domain::ChannelId;
use yapp_protocol::http::StickerDto;

use crate::shell::Shell;
use crate::theme::Theme;

/// A sticker, with its image once here.
pub(crate) type Listed = (StickerDto, Option<PathBuf>);

/// How many stickers are suggested at most.
const MAX_SUGGESTIONS: usize = 6;

/// The stickers matching `text`: it is 3 to 24 characters once trimmed, not a
/// `:shortcode`, and starts a word of their name (ignoring case). In the order given,
/// at most [`MAX_SUGGESTIONS`].
pub(crate) fn suggest<'a>(
    text: &str,
    stickers: impl Iterator<Item = &'a Listed>,
) -> Vec<&'a Listed> {
    let query = text.trim().to_lowercase();
    if !(3..=24).contains(&query.chars().count()) || query.starts_with(':') {
        return Vec::new();
    }
    stickers
        .filter(|(sticker, _)| {
            let name = sticker.name.as_str().to_lowercase();
            name.starts_with(&query) || name.contains(&format!(" {query}"))
        })
        .take(MAX_SUGGESTIONS)
        .collect()
}

/// The sticker lists this device has fetched, by collection.
#[derive(Default)]
pub(crate) struct KnownStickers {
    pub(crate) lists: HashMap<Stickers, Vec<Listed>>,
    pub(crate) loading: HashSet<Stickers>,
}

impl Shell {
    /// The collections whose stickers can be sent in `channel`: its workspace's, and yours.
    fn sticker_collections(&self, channel: ChannelId) -> Vec<Stickers> {
        let workspace = self.workspace_of(channel).map(Stickers::Workspace);
        workspace.into_iter().chain([Stickers::Mine]).collect()
    }

    /// Fetch, once, the sticker lists suggestions draw on in `channel`.
    pub(crate) fn ensure_stickers_for(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        for collection in self.sticker_collections(channel) {
            if self.known_stickers.lists.contains_key(&collection)
                || !self.known_stickers.loading.insert(collection)
            {
                continue;
            }
            let client = self.client.clone();
            let job = self.rt.spawn(async move {
                let mut listed = Vec::new();
                for sticker in client.stickers(collection).await? {
                    let image = client.sticker_file(&sticker).await.ok();
                    listed.push((sticker, image));
                }
                Ok::<_, yapp_client_core::ClientError>(listed)
            });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.known_stickers.loading.remove(&collection);
                    match result {
                        Ok(Ok(listed)) => {
                            this.known_stickers.lists.insert(collection, listed);
                        }
                        // Suggestions are a convenience: without the list there are none.
                        Ok(Err(e)) => log::warn!("loading stickers: {e}"),
                        Err(e) => log::warn!("loading stickers: {e}"),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Stickers may have been added or removed: fetch the lists again.
    pub(crate) fn stickers_changed(&mut self, cx: &mut Context<Self>) {
        self.known_stickers.lists.clear();
        if let Some(channel) = self.channel {
            self.ensure_stickers_for(channel, cx);
        }
    }

    /// Stickers matching the composer's text, above it; click one to send it in place
    /// of the text.
    pub(crate) fn render_sticker_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.shortcode.is_some() {
            return None;
        }
        let channel = self.channel?;
        let text = self.composer.read(cx).text().to_owned();
        let lists = self
            .sticker_collections(channel)
            .into_iter()
            .filter_map(|c| self.known_stickers.lists.get(&c))
            .flatten();
        let found = suggest(&text, lists);
        if found.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let choices = found.into_iter().map(|(sticker, image)| {
            let face = match image {
                Some(path) => img(path.clone())
                    .id(SharedString::from(format!("suggested-img-{}", sticker.id)))
                    .size(px(SUGGESTION - 8.0))
                    .into_any_element(),
                None => div()
                    .text_size(px(t.size.caption))
                    .child(sticker.name.to_string())
                    .into_any_element(),
            };
            let picked = sticker.clone();
            div()
                .id(SharedString::from(format!("suggested-{}", sticker.id)))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(format!("Send sticker {}", sticker.name)))
                .tab_stop(true)
                .size(px(SUGGESTION))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .hover(|s| s.bg(c.surface_hover))
                .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                .child(face)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.send_sticker(picked.clone(), cx);
                    this.composer.update(cx, |c, cx| c.set_text("", cx));
                    this.focus_composer(window, cx);
                }))
        });
        Some(
            div()
                .id("sticker-suggestions")
                .role(Role::ListBox)
                .aria_label("Matching stickers")
                .flex()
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

/// A suggested sticker's size.
const SUGGESTION: f32 = 56.0;

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{StickerId, StickerName};
    use yapp_protocol::http::ImageInfo;

    fn sticker(name: &str) -> Listed {
        let dto = StickerDto {
            id: StickerId::new(),
            name: StickerName::parse(name).unwrap(),
            workspace_id: None,
            image: ImageInfo {
                width: 1,
                height: 1,
            },
        };
        (dto, None)
    }

    fn names(found: Vec<&Listed>) -> Vec<String> {
        found.into_iter().map(|(s, _)| s.name.to_string()).collect()
    }

    #[test]
    fn a_short_phrase_suggests_stickers_with_a_word_starting_with_it() {
        let all = [
            sticker("Thumbs up"),
            sticker("Party time"),
            sticker("Big thumbs"),
            sticker("Uptown"),
        ];
        assert_eq!(
            names(suggest("thu", all.iter())),
            ["Thumbs up", "Big thumbs"]
        );
        assert_eq!(
            names(suggest("  UPT ", all.iter())),
            ["Uptown"],
            "trimmed, any case"
        );
        assert_eq!(names(suggest("thumbs up", all.iter())), ["Thumbs up"]);
        assert!(suggest("th", all.iter()).is_empty(), "too short to mean it");
        assert!(suggest(":thu", all.iter()).is_empty(), "an emoji shortcode");
        assert!(
            suggest("umbs", all.iter()).is_empty(),
            "the start of a word"
        );
        let long = "thumbs up but a whole sentence";
        assert!(
            suggest(long, all.iter()).is_empty(),
            "a message, not a phrase"
        );
        let many: Vec<Listed> = (0..10).map(|i| sticker(&format!("cat {i}"))).collect();
        assert_eq!(suggest("cat", many.iter()).len(), MAX_SUGGESTIONS);
    }
}
