//! The image viewer (#147): a click on an image in a message opens it over the app on a
//! dark backdrop, fitted to the window. ← and → step through the images loaded around
//! it, Esc or a click on the backdrop closes (see `escape.rs`), and its toolbar saves,
//! copies, shows the file in its folder or opens it in the system's viewer. The wheel,
//! a pinch or + and − zoom in and out at the pointer, a drag pans, and a double-click,
//! 1 and 0 switch between pixel for pixel and fitted. What it steps through is
//! `gallery.rs`; the zoom is `image_zoom.rs`.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClipboardItem, Context, CursorStyle, FocusHandle, FontWeight, Image, ImageFormat,
    InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, PinchEvent, Pixels, Point, Role,
    ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Window, div, img, prelude::FluentBuilder as _, px,
};
use yapp_protocol::http::AttachmentDto;

use crate::attachments::LocalFile;
use crate::form::{step_focus_within, trap_focus};
use crate::gallery::{Gallery, SIDE_ROOM, TOP_ROOM};
use crate::icons::Icon;
use crate::image_zoom::{Frame, KEY_STEP, Zoom, is_click};
use crate::keys;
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
    /// How far in the shown image is, and where it sits. Fitted again on each step.
    zoom: Zoom,
    /// A press on the stage, until it's released: a drag pans, a click on the backdrop
    /// closes.
    press: Option<Press>,
}

/// A press on the viewer's stage, in stage coordinates (see [`stage_point`]).
struct Press {
    from: (f32, f32),
    last: (f32, f32),
    on_image: bool,
}

/// `at` (in the window) on the viewer's stage, from its top left. The viewer covers
/// the whole window, so its stage starts after the arrow column and the toolbar.
fn stage_point(at: Point<Pixels>) -> (f32, f32) {
    (at.x.as_f32() - SIDE_ROOM, at.y.as_f32() - TOP_ROOM)
}

/// The 1:1 / fit button of an image in `frame`, its label and key: offered while there's
/// something to switch to.
fn zoom_switch(frame: Option<Frame>, zoom: Zoom) -> Option<(Icon, &'static str, &'static str)> {
    match (frame, zoom.is_fitted()) {
        (Some(f), true) if f.actual() > 1.0 => {
            Some((Icon::Enlarge, "Actual size", keys::PICTURE_ACTUAL.shown()))
        }
        (Some(_), false) => Some((Icon::Shrink, "Fit to window", keys::PICTURE_FITTED.shown())),
        _ => None,
    }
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
            zoom: Zoom::FIT,
            press: None,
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
        self.mark_seen_if_watching(cx);
        cx.notify();
    }

    /// Tab (`forward`) or ⇧Tab with the viewer open: round its controls, or back to them
    /// if the keys got behind it. Returns whether it is open.
    pub(crate) fn step_in_image_viewer(
        &self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(viewer) = &self.image_viewer else {
            return false;
        };
        if !viewer.focus.contains_focused(window, cx) {
            window.focus(&viewer.focus, cx);
        }
        step_focus_within(&viewer.focus, forward, window, cx);
        true
    }

    /// A button that had the keys is about to go (no more images that way): the viewer
    /// takes them, or its own keys and Escape would stop working.
    fn keys_to_viewer(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewer) = &self.image_viewer
            && viewer.focus.contains_focused(window, cx)
        {
            window.focus(&viewer.focus, cx);
        }
    }

    /// An arrow button's press.
    fn arrow_pressed(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.step_image(by, cx);
        let more = self.image_viewer.as_ref().is_some_and(|v| match by < 0 {
            true => v.gallery.has_previous(),
            false => v.gallery.has_next(),
        });
        if !more {
            self.keys_to_viewer(window, cx);
        }
    }

    /// The "Actual size" and "Fit to window" button's press.
    fn switch_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_image(window, cx, |z, f| z.toggle_actual((0.0, 0.0), f));
        let frame = self.viewer_frame(window);
        let zoom = self.image_viewer.as_ref().map(|v| v.zoom);
        if zoom.and_then(|zoom| zoom_switch(frame, zoom)).is_none() {
            self.keys_to_viewer(window, cx);
        }
    }

    fn step_image(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.image_viewer
            && viewer.gallery.step(by)
        {
            viewer.note = None;
            viewer.zoom = Zoom::FIT;
            viewer.press = None;
            cx.notify();
        }
    }

    fn image_viewer_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let centre = (0.0, 0.0);
        match ev.keystroke.key.as_str() {
            key if keys::PICTURE_BEFORE.is(key) => self.step_image(-1, cx),
            key if keys::PICTURE_AFTER.is(key) => self.step_image(1, cx),
            key if keys::PICTURE_LARGER.is(key) => {
                self.zoom_image(window, cx, |z, f| z.zoom_by(KEY_STEP, centre, f))
            }
            key if keys::PICTURE_SMALLER.is(key) => {
                self.zoom_image(window, cx, |z, f| z.zoom_by(1.0 / KEY_STEP, centre, f))
            }
            key if keys::PICTURE_FITTED.is(key) => self.zoom_image(window, cx, |z, _| {
                std::mem::replace(z, Zoom::FIT) != Zoom::FIT
            }),
            key if keys::PICTURE_ACTUAL.is(key) => {
                self.zoom_image(window, cx, |z, f| z.zoom_to_actual(centre, f))
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The shown image's frame in this window, if it says its size.
    fn viewer_frame(&self, window: &Window) -> Option<Frame> {
        let info = self.image_viewer.as_ref()?.gallery.current().image?;
        let size = window.viewport_size();
        Some(Frame::new(info, size.width.as_f32(), size.height.as_f32()))
    }

    /// Change the shown image's zoom with `change`, redrawing if it did.
    fn zoom_image(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Zoom, &Frame) -> bool,
    ) {
        let Some(frame) = self.viewer_frame(window) else {
            return;
        };
        if let Some(viewer) = &mut self.image_viewer
            && change(&mut viewer.zoom, &frame)
        {
            cx.notify();
        }
    }

    fn viewer_scrolled(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.viewer_frame(window) else {
            return;
        };
        let dy = ev.delta.pixel_delta(px(20.0)).y.as_f32();
        let at = frame.centred(stage_point(ev.position));
        cx.stop_propagation();
        self.zoom_image(window, cx, |z, f| z.wheel(dy, at, f));
    }

    fn viewer_pinched(&mut self, ev: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.viewer_frame(window) else {
            return;
        };
        let at = frame.centred(stage_point(ev.position));
        cx.stop_propagation();
        self.zoom_image(window, cx, |z, f| z.zoom_by(1.0 + ev.delta, at, f));
    }

    fn viewer_pressed(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = stage_point(ev.position);
        let frame = self.viewer_frame(window);
        let Some(viewer) = &mut self.image_viewer else {
            return;
        };
        let on_image = frame.is_some_and(|f| f.hits_image(viewer.zoom, at));
        viewer.press = Some(Press {
            from: at,
            last: at,
            on_image,
        });
        if ev.click_count == 2
            && on_image
            && let Some(frame) = frame
        {
            let centre = frame.centred(at);
            self.zoom_image(window, cx, |z, f| z.toggle_actual(centre, f));
        }
    }

    fn viewer_dragged(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let at = stage_point(ev.position);
        let Some(press) = self.image_viewer.as_mut().and_then(|v| v.press.as_mut()) else {
            return;
        };
        let (dx, dy) = (at.0 - press.last.0, at.1 - press.last.1);
        press.last = at;
        self.zoom_image(window, cx, |z, f| z.pan_by(dx, dy, f));
    }

    /// A release on the stage: a click on the backdrop (not a drag, not on the image)
    /// closes the viewer.
    fn viewer_released(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = self.image_viewer.as_mut().and_then(|v| v.press.take()) else {
            return;
        };
        if !press.on_image && is_click(press.from, stage_point(ev.position)) {
            self.close_image_viewer(window, cx);
        }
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
        let frame = self.viewer_frame(window);
        let viewer = self.image_viewer.as_ref()?;
        let (file, focus, zoom) = (
            viewer.gallery.current().clone(),
            viewer.focus.clone(),
            viewer.zoom,
        );
        let (position, note) = (viewer.gallery.position(), viewer.note.clone());
        let (previous, next) = (viewer.gallery.has_previous(), viewer.gallery.has_next());
        // Always dark, like a photo viewer, whichever appearance the app is in.
        let t = Theme::load(true);
        let c = t.colors;
        let path = self.local_file(&file, cx);
        let failed = matches!(self.local_files.get(&file.id), Some(LocalFile::Failed));
        let (left, top, w, h) = frame.map_or((0.0, 0.0, 1.0, 1.0), |f| f.placed(zoom));
        let switch = zoom_switch(frame, zoom);
        let percent = frame
            .filter(|_| !zoom.is_fitted())
            .map(|f| zoom.percent(&f));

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
            .children(percent.into_iter().chain(position).map(|p| {
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(p)
            }))
            .when_some(switch, |d, (glyph, label, keys)| {
                d.child(
                    IconButton::new("viewer-zoom", glyph, label)
                        .shortcut(keys)
                        .build(&t)
                        .on_click(cx.listener(|this, _, window, cx| this.switch_zoom(window, cx))),
                )
            })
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
                    .shortcut(keys::CLOSE.shown())
                    .build(&t)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_image_viewer(window, cx)),
                    ),
            );

        let id = file.id;
        let picture_box = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.small))
            .text_color(c.muted);
        let picture = match (path, failed) {
            (Some(path), _) => picture_box.child(
                // An id lets an animated image play (GPUI keeps its frame there).
                img(path)
                    .id(SharedString::from(format!("viewer-img-{id}")))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_loading(|| div().child("Loading…").into_any_element())
                    .with_fallback(|| div().child("Couldn't show this image").into_any_element()),
            ),
            (None, true) => picture_box
                .flex_col()
                .gap(Theme::space(2))
                .child("Couldn't load this image")
                .child(
                    icon_button("viewer-retry", Icon::Retry, "Try again", &t).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.local_files.remove(&id);
                            this.keys_to_viewer(window, cx);
                            cx.notify();
                        }),
                    ),
                ),
            (None, false) => picture_box.child("Loading…"),
        };
        let arrow = |id: &'static str, glyph, label: &'static str, keys, by: isize| {
            div().w(px(SIDE_ROOM)).flex().justify_center().child(
                IconButton::new(id, glyph, label)
                    .shortcut(keys)
                    .build(&t)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.arrow_pressed(by, window, cx)),
                    ),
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
            .child(
                // The room between the arrows: the image, zoomed and panned, clipped to
                // it; the backdrop around the image closes the viewer on a click.
                div()
                    .id("viewer-stage")
                    .flex_1()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .when(!zoom.is_fitted(), |d| d.cursor(CursorStyle::OpenHand))
                    .on_scroll(
                        cx.listener(|this, ev, window, cx| this.viewer_scrolled(ev, window, cx)),
                    )
                    .on_pinch(
                        cx.listener(|this, ev, window, cx| this.viewer_pinched(ev, window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev, window, cx| this.viewer_pressed(ev, window, cx)),
                    )
                    .on_mouse_move(
                        cx.listener(|this, ev, window, cx| this.viewer_dragged(ev, window, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, ev, window, cx| this.viewer_released(ev, window, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            if let Some(viewer) = &mut this.image_viewer {
                                viewer.press = None;
                            }
                        }),
                    )
                    .child(picture),
            )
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
            trap_focus(div().id("image-viewer"), &focus)
                .role(Role::Dialog)
                .aria_label(SharedString::from(format!("Image: {}", file.name)))
                .on_key_down(
                    cx.listener(|this, ev, window, cx| this.image_viewer_key(ev, window, cx)),
                )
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
