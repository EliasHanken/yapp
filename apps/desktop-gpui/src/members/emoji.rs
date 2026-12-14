//! The members panel's custom emoji (M1.5 slice 3), for the owner and admins: the
//! workspace's emoji with their images, adding one from an image file under a name you
//! type (or the file's), and removing one with a second click.

use std::path::{Path, PathBuf};

use gpui::{
    Context, IntoElement, ParentElement as _, PathPromptOptions, StatefulInteractiveElement as _,
    Styled as _, div, img, prelude::FluentBuilder as _, px,
};
use yapp_domain::CustomEmojiId;
use yapp_protocol::http::CustomEmojiDto;

use super::{After, Confirm, MembersPanel, section};
use crate::form;
use crate::icons::{Icon, icon_button};
use crate::remote::Remote;
use crate::theme::Theme;

/// A custom emoji in the list, with its image if here.
pub(super) type Listed = (CustomEmojiDto, Option<PathBuf>);

/// A name for an emoji made from the file at `path`: its name, lowercased, with anything
/// but letters, digits and underscores made underscores, at most 32 characters.
pub(super) fn name_from_file(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    stem.chars()
        .map(|ch| match ch.to_ascii_lowercase() {
            ch @ ('a'..='z' | '0'..='9' | '_') => ch,
            _ => '_',
        })
        .take(32)
        .collect()
}

impl MembersPanel {
    /// Pick an image and add it under the typed name (or the file's).
    fn add_emoji(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Add emoji".into()),
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let typed = this.emoji_name.read(cx).text().trim().to_owned();
                let name = match typed.is_empty() {
                    true => name_from_file(&path),
                    false => typed,
                };
                this.emoji_name
                    .update(cx, |input, cx| input.set_text("", cx));
                let (client, ws) = (this.client.clone(), this.target.workspace);
                this.act(
                    async move { client.add_custom_emoji(ws, &name, &path).await.map(drop) },
                    After::Reload,
                    cx,
                );
            });
        }));
    }

    fn remove_emoji(&mut self, id: CustomEmojiId, cx: &mut Context<Self>) {
        if self.confirmed(Confirm::RemoveEmoji(id), cx) {
            let (client, ws) = (self.client.clone(), self.target.workspace);
            self.act(
                async move { client.remove_custom_emoji(ws, id).await },
                After::Reload,
                cx,
            );
        }
    }

    pub(super) fn render_emoji(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let emoji = self.emoji.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let body = match emoji {
            Remote::Loading => div().text_color(c.ink_muted).child("Loading…"),
            Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
            Remote::Loaded(list) if list.is_empty() => {
                div().text_color(c.ink_muted).child("No custom emoji yet.")
            }
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, (e, image))| {
                        let id = e.id;
                        let confirming = self.confirming == Some(Confirm::RemoveEmoji(id));
                        let picture = match image {
                            Some(path) => img(path.clone()).size(px(28.0)).into_any_element(),
                            None => div().size(px(28.0)).into_any_element(),
                        };
                        let remove = cx.listener(move |this, _, _, cx| this.remove_emoji(id, cx));
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(3))
                            .child(picture)
                            .child(div().flex_1().child(format!(":{}:", e.name)))
                            .child(if confirming {
                                form::link(
                                    ("emoji-remove", i),
                                    "Remove for everyone?",
                                    c.danger,
                                    &t,
                                )
                                .on_click(remove)
                                .into_any_element()
                            } else {
                                icon_button(("emoji-remove", i), Icon::Delete, "Remove", &t)
                                    .on_click(remove)
                                    .into_any_element()
                            })
                    })
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        let full = matches!(emoji, Remote::Loaded(list)
            if list.len() >= yapp_domain::MAX_CUSTOM_EMOJI_PER_WORKSPACE);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(section("Custom emoji".into(), &t))
                .child(body)
                .when(!full, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(
                                div()
                                    .flex_1()
                                    .px(Theme::space(2))
                                    .py(Theme::space(1))
                                    .rounded(px(t.radius.sm))
                                    .border_1()
                                    .border_color(c.line)
                                    .child(self.emoji_name.clone()),
                            )
                            .child(
                                form::secondary_button("emoji-add", "Add image…", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.add_emoji(cx))),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.ink_muted)
                            .child(
                                "PNG, JPEG, GIF or WebP, up to 256 KB. Leave the name empty to \
                                 use the file's.",
                            ),
                    )
                }),
        )
    }
}

/// Load the workspace's emoji with their images (for the panel's list).
pub(super) async fn load(
    client: &yapp_client_core::ClientHandle,
    workspace: yapp_domain::WorkspaceId,
) -> Result<Vec<Listed>, yapp_client_core::ClientError> {
    let list = client.custom_emoji(workspace).await?;
    let mut out = Vec::with_capacity(list.len());
    for e in list.iter() {
        out.push((e.clone(), client.custom_emoji_file(e).await.ok()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_becomes_an_emoji_name() {
        assert_eq!(
            name_from_file(Path::new("/x/Party Parrot.gif")),
            "party_parrot"
        );
        assert_eq!(name_from_file(Path::new("blob-wave.png")), "blob_wave");
        let long = format!("{}.png", "a".repeat(40));
        assert_eq!(name_from_file(Path::new(&long)).len(), 32);
        assert_eq!(name_from_file(Path::new("ÅÄ.png")), "__");
    }
}
