//! The image viewer (#147): a click on an image in a message opens it over the app on a
//! dark backdrop, fitted to the window. ← and → step through the images loaded around
//! it, Esc closes (see `escape.rs`), and its toolbar saves, copies, shows the file in
//! its folder or opens it in the system's viewer. What it steps through is `gallery.rs`.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, FontWeight, Image, ImageFormat,
    InteractiveElement as _, IntoElement as _, KeyDownEvent, ObjectFit, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_protocol::http::AttachmentDto;

use crate::attachments::LocalFile;
use crate::gallery::{Gallery, SIDE_ROOM, TOP_ROOM, fitted_size};
use crate::icons::Icon;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::{IconButton, icon_button};

/// An open image viewer.
pub(crate) struct ImageViewer {
    gallery: Gallery,
    focus: FocusHandle,
    /// What had focus before it opened, to go back to.
    restore: Option<FocusHandle>,
    /// A line under the image about the last action ("Copied"), until the next step.
    note: Option<String>,
}

impl Shell {
    /// Open `file` in the viewer, with the other images of the list it's in to step to:
    /// the channel's, or the open thread's.
    pub(crate) fn open_image_viewer(
        &mut self,
        file: AttachmentDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gallery = self
            .list
            .as_ref()
            .and_then(|list| Gallery::open(self.shown_files(list.loaded_rows()), &file))
            .or_else(|| {
                let thread = self.thread.as_ref()?;
                Gallery::open(self.shown_files(thread.list.loaded_rows()), &file)
            })
            .unwrap_or_else(|| Gallery::single(file));
        let focus = cx.focus_handle();
        let restore = window.focused(cx);
        window.focus(&focus, cx);
        self.image_viewer = Some(ImageViewer {
            gallery,
            focus,
            restore,
            note: None,
        });
        cx.notify();
    }

    /// The files of `rows` as the list shows them: none from people you blocked,
    /// unless you chose to see that message anyway.
    fn shown_files<'a>(
        &self,
        rows: impl Iterator<Item = &'a yapp_client_core::cache::MessageView>,
    ) -> Vec<AttachmentDto> {
        rows.filter(|r| {
            !self.client.is_blocked(r.author.id) || self.shown_anyway.contains(&r.local_id)
        })
        .flat_map(|r| r.attachments.iter().cloned())
        .collect()
    }

    /// Close the viewer, and give focus back to what had it.
    pub(crate) fn close_image_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.image_viewer.take() else {
            return;
        };
        if let Some(focus) = &viewer.restore {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn step_image(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.image_viewer
            && viewer.gallery.step(by)
        {
            viewer.note = None;
            cx.notify();
        }
    }

    fn image_viewer_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let by = match ev.keystroke.key.as_str() {
            "left" => -1,
            "right" => 1,
            _ => return,
        };
        cx.stop_propagation();
        self.step_image(by, cx);
    }

    fn note_on_image(&mut self, note: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.image_viewer {
            viewer.note = Some(note.into());
            cx.notify();
        }
    }

    /// Put the shown image's pixels on the clipboard, read off the UI thread.
    fn copy_image(&mut self, file: AttachmentDto, path: PathBuf, cx: &mut Context<Self>) {
        let Some(format) = ImageFormat::from_mime_type(&file.content_type) else {
            self.note_on_image(
                "Couldn't copy: this kind of image can't go on the clipboard",
                cx,
            );
            return;
        };
        let read = cx
            .background_executor()
            .spawn(async move { std::fs::read(path) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(bytes) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                        format, bytes,
                    )));
                    this.note_on_image("Copied", cx);
                }
                Err(e) => {
                    log::warn!("reading an image to copy: {e}");
                    this.note_on_image("Couldn't copy: the file couldn't be read", cx);
                }
            });
        })
        .detach();
    }

    /// The viewer over everything, if it's open.
    pub(crate) fn render_image_viewer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewer = self.image_viewer.as_ref()?;
        let (file, focus) = (viewer.gallery.current().clone(), viewer.focus.clone());
        let (position, note) = (viewer.gallery.position(), viewer.note.clone());
        let (previous, next) = (viewer.gallery.has_previous(), viewer.gallery.has_next());
        // Always dark, like a photo viewer, whichever appearance the app is in.
        let t = Theme::load(true);
        let c = t.colors;
        let path = self.local_file(&file, cx);
        let failed = matches!(self.local_files.get(&file.id), Some(LocalFile::Failed));
        let window_size = window.viewport_size();
        let (w, h) = file.image.map_or((1.0, 1.0), |info| {
            fitted_size(
                info,
                window_size.width.as_f32(),
                window_size.height.as_f32(),
            )
        });

        let toolbar = div()
            .h(px(TOP_ROOM))
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(file.name.clone()),
            )
            .children(position.map(|p| {
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(p)
            }))
            .when_some(path.clone(), |d, path| {
                let (copied, revealed, opened) = (file.clone(), path.clone(), path.clone());
                d.child(
                    icon_button("viewer-copy", Icon::Copy, "Copy image", &t).on_click(cx.listener(
                        move |this, _, _, cx| this.copy_image(copied.clone(), path.clone(), cx),
                    )),
                )
                .child(
                    icon_button("viewer-folder", Icon::ShowInFolder, "Show in folder", &t)
                        .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&revealed))),
                )
                .child(
                    icon_button(
                        "viewer-open",
                        Icon::OpenExternally,
                        "Open in default app",
                        &t,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&opened))),
                )
            })
            .child({
                let saved = file.clone();
                icon_button("viewer-save", Icon::Download, "Download…", &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_file(saved.clone(), cx)))
            })
            .child(
                IconButton::new("viewer-close", Icon::Close, "Close")
                    .shortcut("escape")
                    .build(&t)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_image_viewer(window, cx)),
                    ),
            );

        let id = file.id;
        let frame = div()
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.small))
            .text_color(c.muted);
        let picture = match (path, failed) {
            (Some(path), _) => frame.child(
                // An id lets an animated image play (GPUI keeps its frame there).
                img(path)
                    .id(SharedString::from(format!("viewer-img-{id}")))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_loading(|| div().child("Loading…").into_any_element())
                    .with_fallback(|| div().child("Couldn't show this image").into_any_element()),
            ),
            (None, true) => frame
                .flex_col()
                .gap(Theme::space(2))
                .child("Couldn't load this image")
                .child(
                    icon_button("viewer-retry", Icon::Retry, "Try again", &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.local_files.remove(&id);
                            cx.notify();
                        }),
                    ),
                ),
            (None, false) => frame.child("Loading…"),
        };
        let arrow = |id: &'static str, glyph, label: &'static str, keys, by: isize| {
            div().w(px(SIDE_ROOM)).flex().justify_center().child(
                IconButton::new(id, glyph, label)
                    .shortcut(keys)
                    .build(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.step_image(by, cx))),
            )
        };
        let stage = div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_between()
            .child(match previous {
                true => arrow(
                    "viewer-previous",
                    Icon::Previous,
                    "Previous image",
                    "left",
                    -1,
                ),
                false => div().w(px(SIDE_ROOM)),
            })
            .child(picture)
            .child(match next {
                true => arrow("viewer-next", Icon::Disclose, "Next image", "right", 1),
                false => div().w(px(SIDE_ROOM)),
            });
        let caption = div()
            .h(px(TOP_ROOM))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.small))
            .text_color(c.soft)
            .children(note);

        Some(
            div()
                .id("image-viewer")
                .role(Role::Dialog)
                .aria_label(SharedString::from(format!("Image: {}", file.name)))
                .key_context("ImageViewer")
                .track_focus(&focus)
                .on_key_down(cx.listener(|this, ev, _, cx| this.image_viewer_key(ev, cx)))
                .absolute()
                .inset_0()
                .occlude()
                .bg(c.bg)
                .text_color(c.text)
                .flex()
                .flex_col()
                .child(toolbar)
                .child(stage)
                .child(caption)
                .into_any_element(),
        )
    }
}
