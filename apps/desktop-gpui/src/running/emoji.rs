//! The workspace's custom emoji (M1.5 slice 3), for the owner and admins: the
//! workspace's emoji with their images, adding one from an image file under a name you
//! type (or the file's), and deleting one once you've said yes.

use std::path::{Path, PathBuf};

use gpui::{
    Context, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
    img, prelude::FluentBuilder as _, px,
};
use yapp_domain::{CustomEmojiId, Power};
use yapp_protocol::http::CustomEmojiDto;

use super::{After, RunPanel};
use crate::confirm::asks;
use crate::file_dialog;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::danger_icon_button;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::waiting::loading;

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

impl RunPanel {
    /// Pick an image and add it under the typed name (or the file's).
    fn add_emoji(&mut self, cx: &mut Context<Self>) {
        let picked = file_dialog::one("Add emoji", cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else {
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

    fn remove_emoji(&mut self, id: CustomEmojiId, name: &str, cx: &mut Context<Self>) {
        let ask = asks::delete_emoji(name, &self.target.workspace_name);
        self.ask(ask, cx, move |this, _, cx| {
            let (client, ws) = (this.client.clone(), this.target.workspace);
            this.act(
                async move { client.remove_custom_emoji(ws, id).await },
                After::Reload,
                cx,
            );
        });
    }

    /// Adding them may be everyone's: yours and those of people below you are yours to
    /// remove, and all of them if you manage the workspace.
    fn may_remove(&self, emoji: &CustomEmojiDto) -> bool {
        self.target.standing.may(Power::ManageSettings) || self.may_undo(emoji.created_by)
    }

    pub(super) fn render_emoji(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let emoji = self.emoji.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let body = match emoji {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => {
                div().child(note("No custom emoji yet.", &t))
            }
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, (e, image))| {
                        let id = e.id;
                        let picture = match image {
                            Some(path) => img(path.clone()).size(px(28.0)).into_any_element(),
                            None => div().size(px(28.0)).into_any_element(),
                        };
                        let name = e.name.to_string();
                        let remove = self.may_remove(e).then(|| {
                            danger_icon_button(("emoji-remove", i), Icon::Delete, "Delete", &t)
                                .aria_label(format!("Delete :{name}:"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_emoji(id, &name, cx)
                                }))
                        });
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(3))
                            .child(picture)
                            .child(div().flex_1().child(format!(":{}:", e.name)))
                            .children(remove)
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
                                button::secondary_button("emoji-add", "Add image…", &t)
                                    .on_click(cx.listener(|this, _, _, cx| this.add_emoji(cx))),
                            ),
                    )
                    .child(
                        note(
                            "PNG, JPEG, GIF or WebP, up to 256 KB. Leave the name empty to \
                             use the file's.",
                            &t,
                        )
                        .text_size(px(t.size.caption)),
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
    use yapp_domain::{Role, Standing, Switch, Switches};

    use super::*;
    use crate::role_look::tests::a_member;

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

    /// Everyone may add them here: theirs are theirs to delete, an admin's isn't.
    #[gpui::test]
    fn deleting_is_offered_for_yours_and_those_below_you(cx: &mut gpui::TestAppContext) {
        let (rt, client, _dir) = crate::form::testing::offline_client();
        let me = client.user_id();
        let workspace = yapp_domain::WorkspaceId::new();
        let boss = a_member("Ada", Role::Admin, &[]);
        let made_by = |who, name: &str| {
            let emoji = CustomEmojiDto {
                id: CustomEmojiId::new(),
                workspace_id: workspace,
                name: yapp_domain::CustomEmojiName::parse(name).unwrap(),
                created_by: Some(who),
            };
            (emoji, None)
        };
        let emoji = vec![made_by(me, "mine"), made_by(boss.user.id, "hers")];
        let adds = Switches::of(&[Switch::AddEmoji]);
        let target = super::super::RunTarget {
            workspace,
            workspace_name: "Gamers".into(),
            standing: Standing::new(Role::Member, Switches::NONE, adds),
            private_channel: None,
            open_channel: None,
            landing: None,
            page: crate::running::RunPage::Emoji,
        };
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            RunPanel::new(handle, client, Theme::load(false), target, window, cx)
        });
        for (standing, deletes) in [
            (None, vec!["Delete :mine:"]),
            (
                Some(Standing::built_in(Role::Owner)),
                vec!["Delete :mine:", "Delete :hers:"],
            ),
        ] {
            view.update(cx, |p, cx| {
                p._tasks.clear();
                p.target.standing = standing.unwrap_or(p.target.standing);
                p.members = Remote::Loaded(vec![boss.clone()]);
                p.emoji = Some(Remote::Loaded(emoji.clone()));
                cx.notify();
            });
            cx.run_until_parked();
            let tree = crate::a11y_tree::tree(cx);
            let buttons = tree.with_role("Button").into_iter();
            let names = buttons.filter_map(|b| b.label.as_deref());
            let mut shown: Vec<_> = names.filter(|name| name.starts_with("Delete")).collect();
            shown.sort_by_key(|name| deletes.iter().position(|known| known == name));
            assert_eq!(shown, deletes);
        }
    }
}
