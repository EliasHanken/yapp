//! The picker's stickers (M1.5 slice 5), shown in its Stickers tab and, while searching,
//! under the matching emoji: the open workspace's stickers and your own, each as its
//! image; click one to send it. The picker's search box narrows them by name. "Add"
//! makes a sticker of yours from an image file (named after the file); "Edit" shows a
//! remove button on the ones you may remove (yours, and the workspace's for its owner
//! and admins). Lists are fetched each time the picker opens.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, PathPromptOptions,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, Stickers};
use yapp_domain::{ChannelId, StickerId, WorkspaceId};
use yapp_protocol::http::StickerDto;

use crate::errors;
use crate::icons::{Icon, icon_button};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;

const CELL: f32 = 76.0;

pub enum StickerEvent {
    Picked(StickerDto),
}

/// `name` matches what's typed in the search box (`query`, already trimmed and
/// lowercased): it contains it, ignoring case; everything matches an empty query.
pub(crate) fn matches(name: &str, query: &str) -> bool {
    let _ = (name, query);
    todo!()
}

/// A sticker, with its image once here.
type Listed = (StickerDto, Option<PathBuf>);

/// A sticker's name made from the file at `path`: its name without the extension,
/// trimmed, without control characters, at most 32 characters; "Sticker" if that
/// leaves nothing.
pub(crate) fn name_from_file(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let name: String = stem
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(32)
        .collect();
    match name.trim().is_empty() {
        true => "Sticker".to_owned(),
        false => name.trim().to_owned(),
    }
}

pub struct StickerShelves {
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    theme: Theme,
    /// The search box's text, trimmed and lowercased.
    query: String,
    /// The open channel's workspace, and whether you keep its stickers.
    workspace: Option<(WorkspaceId, bool)>,
    shelves: Vec<(Stickers, Remote<Vec<Listed>>)>,
    editing: bool,
    busy: bool,
    error: Option<String>,
    /// The lists being fetched; replacing them cancels an older fetch, so it can't
    /// overwrite a newer one.
    loads: Vec<Task<()>>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<StickerEvent> for StickerShelves {}

/// A collection's stickers with their images (an image that won't download shows as
/// its name).
async fn load(client: &ClientHandle, collection: Stickers) -> Result<Vec<Listed>, ClientError> {
    let mut listed = Vec::new();
    for sticker in client.stickers(collection).await? {
        let image = client.sticker_file(&sticker).await.ok();
        listed.push((sticker, image));
    }
    Ok(listed)
}

impl StickerShelves {
    pub fn new(
        client: ClientHandle,
        rt: tokio::runtime::Handle,
        theme: Theme,
        workspace: Option<(WorkspaceId, bool)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let shelves = workspace
            .map(|(ws, _)| Stickers::Workspace(ws))
            .into_iter()
            .chain([Stickers::Mine])
            .map(|c| (c, Remote::Loading))
            .collect();
        let mut picker = StickerShelves {
            client,
            rt,
            theme,
            query: String::new(),
            workspace,
            shelves,
            editing: false,
            busy: false,
            error: None,
            loads: Vec::new(),
            _tasks: Vec::new(),
        };
        picker.reload(cx);
        picker
    }

    /// Show only the stickers whose names match `query` (the search box's text).
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.trim().to_lowercase();
        cx.notify();
    }

    /// Some sticker, loaded, matches the search.
    pub fn any_match(&self) -> bool {
        self.shelves.iter().any(|(_, s)| {
            matches!(s, Remote::Loaded(list)
                if list.iter().any(|(st, _)| matches(st.name.as_str(), &self.query)))
        })
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loads.clear();
        for i in 0..self.shelves.len() {
            let collection = self.shelves[i].0;
            let client = self.client.clone();
            let job = self
                .rt
                .spawn(async move { load(&client, collection).await });
            self.loads.push(cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(shelf) = this.shelves.iter_mut().find(|s| s.0 == collection) {
                        shelf.1 = Remote::from_result(result);
                    }
                    cx.notify();
                });
            }));
        }
    }

    /// Run a change, then show the lists again (or what went wrong).
    fn change<F>(&mut self, job: F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), ClientError>> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => this.reload(cx),
                    Ok(Err(e)) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Pick an image file and make it a sticker of yours.
    fn add(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Add sticker".into()),
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let client = this.client.clone();
                let name = name_from_file(&path);
                this.change(
                    async move {
                        client
                            .add_sticker(Stickers::Mine, &name, &path)
                            .await
                            .map(drop)
                    },
                    cx,
                );
            });
        }));
    }

    fn remove(&mut self, collection: Stickers, id: StickerId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.change(
            async move { client.remove_sticker(collection, id).await },
            cx,
        );
    }

    /// You may remove stickers from `collection`.
    fn keeps(&self, collection: Stickers) -> bool {
        match collection {
            Stickers::Mine => true,
            Stickers::Workspace(_) => self.workspace.is_some_and(|(_, keeps)| keeps),
        }
    }

    fn render_shelf(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (collection, stickers) = &self.shelves[i];
        let collection = *collection;
        let (title, empty) = match collection {
            Stickers::Workspace(_) => ("This workspace", "No stickers here yet."),
            Stickers::Mine => ("Yours", "Add an image to make your first sticker."),
        };
        let removable = self.editing && self.keeps(collection);
        let body = match stickers {
            Remote::Loading => div()
                .text_color(c.ink_muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(e) => div()
                .text_color(c.danger)
                .child(e.clone())
                .into_any_element(),
            Remote::Loaded(list) if list.is_empty() => div()
                .text_color(c.ink_muted)
                .child(empty)
                .into_any_element(),
            Remote::Loaded(list) if !list.iter().any(|(st, _)| matches(st.name.as_str(), &self.query)) => div()
                .text_color(c.ink_muted)
                .child("No matching stickers.")
                .into_any_element(),
            Remote::Loaded(list) => {
                let shown = list
                    .iter()
                    .enumerate()
                    .filter(|(_, (st, _))| matches(st.name.as_str(), &self.query));
                let cells = shown.map(|(j, (sticker, image))| {
                    let face = match image {
                        Some(path) => img(path.clone())
                            .id(SharedString::from(format!("sticker-img-{}", sticker.id)))
                            .size(px(CELL - 12.0))
                            .into_any_element(),
                        None => div()
                            .text_size(px(t.size.caption))
                            .child(sticker.name.to_string())
                            .into_any_element(),
                    };
                    let picked = sticker.clone();
                    let id = sticker.id;
                    div()
                        .id(SharedString::from(format!("sticker-{i}-{j}")))
                        .role(Role::Button)
                        .aria_label(SharedString::from(sticker.name.to_string()))
                        .tab_stop(true)
                        .relative()
                        .size(px(CELL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(t.radius.sm))
                        .cursor_pointer()
                        .hover(|s| s.bg(c.surface_hover))
                        .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                        .child(face)
                        .when(!removable, |d| {
                            d.on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(StickerEvent::Picked(picked.clone()))
                            }))
                        })
                        .when(removable, |d| {
                            d.child(
                                div().absolute().top(px(2.0)).right(px(2.0)).child(
                                    icon_button(
                                        SharedString::from(format!("sticker-remove-{id}")),
                                        Icon::Delete,
                                        "Remove",
                                        &t,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.remove(collection, id, cx),
                                    )),
                                ),
                            )
                        })
                });
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(2.0))
                    .children(cells)
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.ink_muted)
                    .child(title),
            )
            .child(body)
            .into_any_element()
    }
}

impl Render for StickerPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let shelves: Vec<AnyElement> = (0..self.shelves.len())
            .map(|i| self.render_shelf(i, cx))
            .collect();
        let edit_label = if self.editing { "Done" } else { "Edit" };
        div()
            .id("sticker-picker")
            .role(Role::Dialog)
            .aria_label("Stickers")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(StickerEvent::Dismiss)
                }
            }))
            .w(px(CELL * 5.0 + 34.0))
            .h(px(420.0))
            .flex()
            .flex_col()
            .bg(c.surface_base)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Stickers"),
                    )
                    .child(
                        crate::form::link("sticker-add", "Add", c.accent, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                    )
                    .child(
                        crate::form::link("sticker-edit", edit_label, c.accent, &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.editing = !this.editing;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .children(self.error.clone().map(|e| {
                div()
                    .px(Theme::space(3))
                    .pt(Theme::space(2))
                    .text_size(px(t.size.caption))
                    .text_color(c.danger)
                    .child(e)
            }))
            .child(
                div()
                    .id("sticker-shelves")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .text_size(px(t.size.body))
                    .children(shelves),
            )
    }
}

impl Shell {
    pub(crate) fn open_sticker_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        if self.fixture {
            return;
        }
        let workspace = self.workspace_of(channel).map(|ws| {
            let keeps = self
                .workspaces
                .iter()
                .find(|w| w.id == ws)
                .is_some_and(|w| w.role.manages_channels());
            (ws, keeps)
        });
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        let picker = cx.new(|cx| StickerPicker::new(client, rt, theme, workspace, cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            move |this, _, ev: &StickerEvent, window, cx| {
                if let StickerEvent::Picked(sticker) = ev {
                    this.send_sticker(channel, sticker.clone(), cx);
                }
                this.close_modal(window, cx);
                this.focus_composer(window, cx);
            },
        );
        self.open_modal(ModalKind::Stickers, picker, sub, window, cx);
    }

    fn send_sticker(&mut self, channel: ChannelId, sticker: StickerDto, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_sticker(channel, &sticker).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.composer_error = match result {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sticker_is_named_after_its_file() {
        assert_eq!(name_from_file(Path::new("/a/Thumbs up.png")), "Thumbs up");
        assert_eq!(name_from_file(Path::new("  spaced  .gif")), "spaced");
        assert_eq!(name_from_file(Path::new(&"x".repeat(40))), "x".repeat(32));
        assert_eq!(
            name_from_file(Path::new(".png")),
            ".png",
            "a dotfile's whole name"
        );
        assert_eq!(name_from_file(Path::new("/")), "Sticker");
    }
}
