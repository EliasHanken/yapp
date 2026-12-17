//! The picker's stickers (M1.5 slice 5), shown in its Stickers tab and, while searching,
//! under the matching emoji: the open workspace's stickers and your own, each as its
//! image; click one to send it. The picker's search box narrows them by name. Each
//! shelf you may add to has an "Add" that makes a sticker there from an image file
//! (named after the file): yours always, the workspace's for its owner and admins.
//! "Edit" shows a remove button on the ones you may remove (the same shelves). Lists
//! are fetched each time the picker opens.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, Stickers};
use yapp_domain::WorkspaceId;
use yapp_protocol::http::StickerDto;

use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::danger_icon_button;
use crate::ui::tooltip::Tooltip;

const CELL: f32 = 76.0;

pub enum StickerEvent {
    Picked(StickerDto),
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
}

/// `name` matches what's typed in the search box (`query`, already trimmed and
/// lowercased): it contains it, ignoring case; everything matches an empty query.
pub(crate) fn matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(query)
}

/// What a loaded shelf says in place of stickers, if anything: `total` stickers, of
/// which `matching` match the search; `searching` while the search box has text;
/// `empty`, what the shelf says with no stickers at all ([`Shelf::of`]). While
/// searching, a shelf with none to show says so, even an empty one, so it doesn't read
/// "No stickers here yet." beside another shelf's "No matching stickers.".
fn shelf_note(
    empty: &'static str,
    total: usize,
    matching: usize,
    searching: bool,
) -> Option<&'static str> {
    if searching && matching == 0 {
        return Some("No matching stickers.");
    }
    (total == 0).then_some(empty)
}

/// What the shelves' header shows besides Add: whether Edit is on, and what last went
/// wrong.
#[derive(Debug, Default, PartialEq)]
struct Header {
    /// The remove buttons show.
    editing: bool,
    /// What went wrong adding or removing a sticker.
    error: Option<String>,
}

impl Header {
    /// Show or hide the remove buttons. An old error from Add or a removal goes too:
    /// it no longer fits what's shown, and leaving it until the next click would move
    /// the stickers under the pointer as that click lands.
    fn toggle_editing(&mut self) {
        self.editing = !self.editing;
        self.error = None;
    }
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

/// How a shelf shows: its title, what it says while empty, and whether it offers "Add".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shelf {
    title: &'static str,
    empty: &'static str,
    may_add: bool,
}

impl Shelf {
    /// The shelf for `collection`, where `keeps` says whether you keep the workspace's
    /// stickers (owners and admins do; the server checks it again).
    fn of(collection: Stickers, keeps: bool) -> Shelf {
        match collection {
            Stickers::Workspace(_) if keeps => Shelf {
                title: "This workspace",
                empty: "No stickers here yet.",
                may_add: true,
            },
            // Without this, a member sees an empty shelf and no way to fill it, with
            // nothing saying why (#104).
            Stickers::Workspace(_) => Shelf {
                title: "This workspace",
                empty: "Owners and admins add this workspace's stickers.",
                may_add: false,
            },
            Stickers::Mine => Shelf {
                title: "Yours",
                empty: "Add an image to make your first sticker.",
                may_add: true,
            },
        }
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
    busy: bool,
    header: Header,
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
            busy: false,
            header: Header::default(),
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
        self.header.error = None;
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => this.reload(cx),
                    Ok(Err(e)) => this.header.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.header.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Pick an image file and make it a sticker in `collection`.
    fn add(&mut self, collection: Stickers, cx: &mut Context<Self>) {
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
                    async move { client.add_sticker(collection, &name, &path).await.map(drop) },
                    cx,
                );
            });
        }));
    }

    /// Delete `sticker` from `collection`, once you've said yes.
    fn remove(&mut self, collection: Stickers, sticker: &StickerDto, cx: &mut Context<Self>) {
        let shared = matches!(collection, Stickers::Workspace(_));
        let ask = asks::delete_sticker(&sticker.name.to_string(), shared);
        let id = sticker.id;
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let client = this.client.clone();
            this.change(
                async move { client.remove_sticker(collection, id).await },
                cx,
            );
        });
        cx.emit(StickerEvent::Confirm(confirmation));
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
        let shelf = Shelf::of(collection, self.keeps(collection));
        let removable = self.header.editing && self.keeps(collection);
        let body = match stickers {
            Remote::Loading => div()
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            Remote::Failed(e) => div()
                .text_color(c.danger)
                .child(e.clone())
                .into_any_element(),
            Remote::Loaded(list) => match shelf_note(
                shelf.empty,
                list.len(),
                list.iter()
                    .filter(|(st, _)| matches(st.name.as_str(), &self.query))
                    .count(),
                !self.query.is_empty(),
            ) {
                Some(note) => div().text_color(c.muted).child(note).into_any_element(),
                None => self.render_cells(i, list, removable, cx),
            },
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.muted)
                            .child(shelf.title),
                    )
                    .when(shelf.may_add, |row| {
                        let (id, label) = match collection {
                            Stickers::Workspace(_) => {
                                ("sticker-add-workspace", "Add a sticker to this workspace")
                            }
                            Stickers::Mine => ("sticker-add-mine", "Add a sticker of yours"),
                        };
                        row.child(
                            crate::form::link(id, "Add", c.accent_text, &t)
                                .aria_label(label)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.add(collection, cx)),
                                ),
                        )
                    }),
            )
            .child(body)
            .into_any_element()
    }

    /// The stickers of shelf `i` that match the search: click one to send it, or, while
    /// `removable`, its button to delete it. Its name shows on hover.
    fn render_cells(
        &self,
        i: usize,
        list: &[Listed],
        removable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let collection = self.shelves[i].0;
        let shown = list
            .iter()
            .enumerate()
            .filter(|(_, (st, _))| matches(st.name.as_str(), &self.query));
        let cells =
            shown.map(|(j, (sticker, image))| {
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
                let doomed = sticker.clone();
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
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                    .tooltip(Tooltip::builder(sticker.name.to_string(), t))
                    .child(face)
                    .when(!removable, |d| {
                        d.on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StickerEvent::Picked(picked.clone()))
                        }))
                    })
                    .when(removable, |d| {
                        d.child(
                            div().absolute().top(px(2.0)).right(px(2.0)).child(
                                danger_icon_button(
                                    SharedString::from(format!("sticker-remove-{id}")),
                                    Icon::Delete,
                                    "Delete",
                                    &t,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.remove(collection, &doomed, cx),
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
}

impl Render for StickerShelves {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let shelves: Vec<AnyElement> = (0..self.shelves.len())
            .map(|i| self.render_shelf(i, cx))
            .collect();
        let edit_label = if self.header.editing { "Done" } else { "Edit" };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .text_size(px(t.size.body))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.muted)
                            .child("Stickers"),
                    )
                    .child(
                        crate::form::link("sticker-edit", edit_label, c.accent_text, &t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.header.toggle_editing();
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .children(self.header.error.clone().map(|e| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.danger)
                    .child(e)
            }))
            .children(shelves)
    }
}

impl Shell {
    /// The stickers the composer can send in the open channel: its workspace's (if it
    /// has one) and yours. `None` with no channel open.
    pub(crate) fn sticker_shelves(&self, cx: &mut Context<Self>) -> Option<Entity<StickerShelves>> {
        let channel = self.channel?;
        let workspace = self.workspace_of(channel).map(|ws| {
            let keeps = self
                .workspaces
                .iter()
                .find(|w| w.id == ws)
                .is_some_and(|w| w.role.manages_channels());
            (ws, keeps)
        });
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        Some(cx.new(|cx| StickerShelves::new(client, rt, theme, workspace, cx)))
    }

    /// Send `sticker` in the open channel; a failure shows under the composer.
    pub(crate) fn send_sticker(&mut self, sticker: StickerDto, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_sticker(channel, &sticker).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => this.drop_problem(),
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(e.to_string()),
                }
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
    fn owners_and_admins_can_add_to_the_workspace_shelf() {
        let ws = WorkspaceId::new();
        let keeper = Shelf::of(Stickers::Workspace(ws), true);
        assert!(keeper.may_add, "the workspace's keepers add there");
        assert_eq!(keeper.title, "This workspace");
        assert_eq!(keeper.empty, "No stickers here yet.");
    }

    #[test]
    fn a_member_is_told_who_adds_workspace_stickers() {
        let member = Shelf::of(Stickers::Workspace(WorkspaceId::new()), false);
        assert!(!member.may_add, "a member can't add to the workspace");
        assert_eq!(
            member.empty, "Owners and admins add this workspace's stickers.",
            "an empty shelf says why"
        );
    }

    #[test]
    fn anyone_can_add_to_their_own_shelf() {
        for keeps in [true, false] {
            let mine = Shelf::of(Stickers::Mine, keeps);
            assert!(mine.may_add);
            assert_eq!(mine.title, "Yours");
        }
    }

    #[test]
    fn the_search_box_narrows_stickers_by_name() {
        assert!(matches("Thumbs Up", ""), "all of them before typing");
        assert!(matches("Thumbs Up", "thumb"));
        assert!(matches("Thumbs Up", "s up"));
        assert!(matches("Ünïcode", "ünï"));
        assert!(!matches("Thumbs Up", "down"));
    }

    #[test]
    fn edit_and_done_clear_an_old_error() {
        let mut header = Header {
            editing: false,
            error: Some("That file is larger than the server takes.".into()),
        };
        header.toggle_editing();
        assert_eq!(
            header,
            Header {
                editing: true,
                error: None
            },
            "Edit shows the remove buttons, and the old error goes"
        );
        header.error = Some("Couldn't remove it.".into());
        header.toggle_editing();
        assert_eq!(
            header,
            Header::default(),
            "Done hides them and clears it too"
        );
    }

    #[test]
    fn an_empty_shelf_says_no_match_while_searching() {
        let empty = "No stickers here yet.";
        assert_eq!(shelf_note(empty, 0, 0, false), Some(empty));
        assert_eq!(
            shelf_note(empty, 0, 0, true),
            Some("No matching stickers.")
        );
    }

    #[test]
    fn a_shelf_with_matches_shows_its_stickers() {
        let empty = "Add an image to make your first sticker.";
        assert_eq!(shelf_note(empty, 3, 3, false), None);
        assert_eq!(shelf_note(empty, 3, 1, true), None);
        assert_eq!(
            shelf_note(empty, 3, 0, true),
            Some("No matching stickers.")
        );
    }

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
