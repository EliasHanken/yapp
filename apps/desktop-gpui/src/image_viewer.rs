//! The image viewer (#147): a click on an image in a message opens it over the app on a
//! dark backdrop, fitted to the window. ← and → step through the images of the channel
//! or thread it's in, Esc or a click on the backdrop closes (see `escape.rs`), and its
//! toolbar saves, copies, shows the file in its folder or opens it in the system's
//! viewer; a right-click does the same in words, and more (`image_viewer/menu.rs`). The
//! wheel or a pinch zooms at the pointer, + and − and their buttons at the centre. A drag
//! pans, and a double-click, 1 and 0 switch between pixel for pixel and fitted. What it
//! steps through is `gallery.rs`, with more found by `image_viewer/beyond.rs`; the zoom is
//! `image_zoom.rs`.

mod beyond;
pub(crate) mod menu;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, PinchEvent, Pixels, Point, Role, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, actions, div, point,
    prelude::FluentBuilder as _, px, size,
};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_client_core::{ClientError, Toward};
use yapp_domain::AttachmentId;
use yapp_protocol::http::AttachmentDto;

use crate::attachments::{DAMAGED, LocalFile, damaged_in_place};
use crate::beside_chat::{Card, ViewerIs};
use crate::composer::ComposeTarget;
use crate::errors;
use crate::file_menu::{self, FileAction};
use crate::form::{self, step_focus_within, trap_focus};
use crate::gallery::{Gallery, SIDE_ROOM, Sent, TOP_ROOM};
use crate::icons::Icon;
use crate::image_viewer::beyond::Beyond;
use crate::image_zoom::{Frame, KEY_STEP, Zoom, is_click};
use crate::keys;
use crate::moving_picture::moving_picture;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::menu::ShowMenu;
use crate::ui::problem::{outcome, problem};
use crate::ui::waiting::loading;

actions!(
    yapp_image_viewer,
    [
        /// Put the shown picture on the clipboard.
        CopyImage
    ]
);

/// The viewer's own context, for the keys that aren't only heard there.
pub(crate) const KEY_CONTEXT: &str = "ImageViewer";

/// An open image viewer.
pub(crate) struct ImageViewer {
    gallery: Gallery,
    /// The picture it was opened with, and where that was pressed.
    pressed: (AttachmentId, ComposeTarget),
    focus: FocusHandle,
    /// What had focus before it opened, to go back to.
    restore: Option<FocusHandle>,
    /// A line under the image about the last action ("Copied"), until the next step.
    note: Option<Note>,
    /// How far in the shown image is, and where it sits. Fitted again on each step.
    zoom: Zoom,
    /// A press on the stage, until it's released: a drag pans, a click on the backdrop
    /// closes.
    press: Option<Press>,
    /// Where to look for more images, near either end of `gallery`.
    beyond: Beyond,
}

/// The line under the image.
enum Note {
    Said(String),
    /// Something didn't work.
    Failed(String),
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

/// `at` (in the window) from the centre of `frame`'s stage; the centre itself without one.
fn from_centre(at: Option<Point<Pixels>>, frame: &Frame) -> (f32, f32) {
    at.map_or((0.0, 0.0), |at| frame.centred(stage_point(at)))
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

/// The buttons to zoom out and in, for an image in `frame`. At an end one stays where it
/// is, dimmed, so nothing slides under the next press.
fn zoom_buttons(frame: Frame, zoom: Zoom) -> [(IconButton, f32); 2] {
    let button = |id: &'static str, glyph, label: &'static str, keys, end: Option<&'static str>| {
        let button = IconButton::new(id, glyph, label).shortcut(keys);
        match end {
            Some(why) => button.hint(why).not_yet(),
            None => button,
        }
    };
    let smallest = (!zoom.can_shrink()).then_some("It's at its smallest");
    let largest = (!zoom.can_grow(&frame)).then_some("It's at its largest");
    let (smaller, larger) = (keys::PICTURE_SMALLER.shown(), keys::PICTURE_LARGER.shown());
    [
        (
            button(
                "viewer-smaller",
                Icon::ZoomOut,
                "Zoom out",
                smaller,
                smallest,
            ),
            1.0 / KEY_STEP,
        ),
        (
            button("viewer-larger", Icon::ZoomIn, "Zoom in", larger, largest),
            KEY_STEP,
        ),
    ]
}

impl Shell {
    /// Open `file` in the viewer, pressed in the channel's messages.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) fn open_image_viewer(
        &mut self,
        file: AttachmentDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_image_viewer_from(file, ComposeTarget::Channel, window, cx)
    }

    /// Open `file`, pressed in `pane`, in the viewer, with the other images of the list it's in
    /// to step to: the channel's, or the open thread's.
    pub(crate) fn open_image_viewer_from(
        &mut self,
        file: AttachmentDto,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (gallery, beyond) = match self.message_with(&file) {
            Some((timeline, row)) => (
                Gallery::open(Sent::in_message(row.clone()), &file),
                Beyond::around(timeline, &row),
            ),
            None => (None, Beyond::nothing()),
        };
        // A sticker is seen by itself.
        let (gallery, beyond) = match gallery {
            Some(gallery) => (gallery, beyond),
            None => (Gallery::single(file), Beyond::nothing()),
        };
        let pressed = (gallery.current().id, pane);
        let focus = cx.focus_handle();
        let restore = self.keys_to_give_back(window, cx);
        window.focus(&focus, cx);
        self.image_viewer = Some(ImageViewer {
            gallery,
            pressed,
            focus,
            restore,
            note: None,
            zoom: Zoom::FIT,
            press: None,
            beyond,
        });
        self.look_further(window, cx);
        if let Some((card, path, place)) = self.picture_in_viewer(window) {
            self.picture_opens(card, path, place, cx);
        }
        cx.notify();
    }

    /// The shown picture, as it lies in the messages, and where it is in the window; nothing
    /// while it isn't there yet.
    fn picture_in_viewer(&self, window: &Window) -> Option<(Card, PathBuf, Bounds<Pixels>)> {
        let frame = self.viewer_frame(window)?;
        let viewer = self.image_viewer.as_ref()?;
        let id = viewer.gallery.current().id;
        let Some(LocalFile::Ready(path)) = self.local_files.get(&id) else {
            return None;
        };
        let (left, top, w, h) = frame.placed(viewer.zoom);
        let at = point(px(SIDE_ROOM + left), px(TOP_ROOM + top));
        let pane = match (viewer.pressed, viewer.beyond.timeline()) {
            ((pressed, pane), _) if pressed == id => pane,
            // One you stepped to is in the list they're all from.
            (_, Some(Timeline::Thread { .. })) => ComposeTarget::Thread,
            _ => ComposeTarget::Channel,
        };
        let place = Bounds::new(at, size(px(w), px(h)));
        Some((Card::Picture(id, pane), path.clone(), place))
    }

    /// The message on screen that `file` is in, and the list it's in: the channel's, or
    /// the open thread's.
    fn message_with(&self, file: &AttachmentDto) -> Option<(Timeline, MessageView)> {
        let lists = [self.list.as_ref(), self.thread.as_ref().map(|t| &t.list)];
        lists.into_iter().flatten().find_map(|list| {
            let mut rows = list.loaded_rows();
            let row = rows.find(|r| r.attachments.iter().any(|f| f.id == file.id))?;
            Some((list.view.timeline(), row.clone()))
        })
    }

    /// Close the viewer, and give focus back to what had it.
    pub(crate) fn close_image_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picture_menu.close(window, cx);
        let picture = self.picture_in_viewer(window);
        let Some(viewer) = self.image_viewer.take() else {
            return;
        };
        if let Some((card, path, place)) = picture {
            self.picture_goes_back(card, path, place, cx);
        }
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
    fn arrow_pressed(&mut self, toward: Toward, window: &mut Window, cx: &mut Context<Self>) {
        self.step_image(toward, false, window, cx);
        self.keep_keys_from_arrow(toward, window, cx);
    }

    /// The arrow `toward` was just used: if it's gone now, the viewer takes the keys.
    fn keep_keys_from_arrow(&self, toward: Toward, window: &mut Window, cx: &mut Context<Self>) {
        if (self.image_viewer.as_ref()).is_some_and(|v| !v.can_step(toward)) {
            self.keys_to_viewer(window, cx);
        }
    }

    /// "Actual size" or "Fit to window", zooming at `at` in the window, or in the middle.
    fn switch_zoom(
        &mut self,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.zoom_image(window, cx, |z, f| z.toggle_actual(from_centre(at, f), f));
        let frame = self.viewer_frame(window);
        let zoom = self.image_viewer.as_ref().map(|v| v.zoom);
        if zoom.and_then(|zoom| zoom_switch(frame, zoom)).is_none() {
            self.keys_to_viewer(window, cx);
        }
    }

    /// Zoom by `factor` at `at` in the window, or in the middle.
    fn step_zoom(
        &mut self,
        factor: f32,
        at: Option<Point<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.zoom_image(window, cx, |z, f| z.zoom_by(factor, from_centre(at, f), f))
    }

    fn image_viewer_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The menu's own keys come first; the rest wait until it's closed.
        if self.picture_menu.target().is_some() {
            return;
        }
        let centre = (0.0, 0.0);
        match ev.keystroke.key.as_str() {
            key if keys::PICTURE_BEFORE.is(key) => {
                self.step_image(Toward::Older, ev.is_held, window, cx)
            }
            key if keys::PICTURE_AFTER.is(key) => {
                self.step_image(Toward::Newer, ev.is_held, window, cx)
            }
            key if keys::PICTURE_LARGER.is(key) => self.step_zoom(KEY_STEP, None, window, cx),
            key if keys::PICTURE_SMALLER.is(key) => {
                self.step_zoom(1.0 / KEY_STEP, None, window, cx)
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

    fn note_on_image(&mut self, note: Note, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.image_viewer {
            viewer.note = Some(note);
            cx.notify();
        }
    }

    /// Take away a line about something that failed: it's being tried again. A line about a
    /// look for images that still runs stays.
    pub(crate) fn forget_image_failure(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.image_viewer
            && matches!(viewer.note, Some(Note::Failed(_)))
        {
            viewer.note = None;
            cx.notify();
        }
    }

    /// Say that `e` happened where the person looks: under the image while the viewer is
    /// open (it covers the composer), or else under the composer. `what` says what didn't
    /// happen ("Not saved").
    pub(crate) fn show_file_failure(
        &mut self,
        what: &str,
        e: &ClientError,
        cx: &mut Context<Self>,
    ) {
        if self.image_viewer.is_none() {
            return self.show_failure(Some(what), e, cx);
        }
        let why = errors::user_message(e, "the server");
        self.note_on_image(Note::Failed(format!("{what}: {why}")), cx);
    }

    /// Do `action` with the shown picture.
    fn run_viewer_file(&mut self, action: FileAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.image_viewer else {
            return;
        };
        let file = viewer.gallery.current().clone();
        self.run_file(action, &file, None, window, cx);
        // Its button goes.
        if action == FileAction::TryAgain {
            self.keys_to_viewer(window, cx);
        }
    }

    /// Say how something went under the image.
    pub(crate) fn say_in_viewer(
        &mut self,
        went: Result<&'static str, &'static str>,
        cx: &mut Context<Self>,
    ) {
        let note = match went {
            Ok(done) => Note::Said(done.into()),
            Err(why) => Note::Failed(why.into()),
        };
        self.note_on_image(note, cx);
    }

    /// The viewer over everything, if it's open.
    pub(crate) fn render_image_viewer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.render_picture_menu(window, cx);
        let frame = self.viewer_frame(window);
        let Some(viewer) = self.image_viewer.as_ref() else {
            return self.render_closed_viewer();
        };
        let shown = self.picture_in_viewer(window);
        let shown = shown.map(|(card, _, place)| (card, place));
        self.beside.viewer_shows(shown);
        let ViewerIs {
            shows,
            picture: on_its_way,
        } = self.viewer_is();
        let (file, focus, zoom) = (
            viewer.gallery.current().clone(),
            viewer.focus.clone(),
            viewer.zoom,
        );
        let position = (viewer.gallery).position(viewer.beyond.may_have_more());
        let previous = viewer.can_step(Toward::Older);
        let next = viewer.can_step(Toward::Newer);
        // Always dark, like a photo viewer, whichever appearance the app is in.
        let t = Theme::load(true);
        let c = t.colors;
        let note = viewer.note.as_ref().map(|note| match note {
            Note::Said(line) => outcome(Ok(line.clone()), &t),
            Note::Failed(line) => outcome(Err(line.clone()), &t),
        });
        let path = self.local_file(&file, cx);
        let local = self.local_files.get(&file.id);
        let damaged = matches!(local, Some(LocalFile::Damaged));
        let failed = matches!(local, Some(LocalFile::Failed));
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
                        .on_click(
                            cx.listener(|this, _, window, cx| this.switch_zoom(None, window, cx)),
                        ),
                )
            })
            .children((frame.into_iter()).flat_map(|f| zoom_buttons(f, zoom)).map(
                |(button, by)| {
                    button.build(&t).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.step_zoom(by, None, window, cx)
                        }),
                    )
                },
            ))
            // The same as in the picture's menu, but for the one that's drawn in its place.
            .children(
                (file_menu::rows(self.picture_thing(&file)).into_iter())
                    .filter(|a| !matches!(a, FileAction::Open | FileAction::TryAgain))
                    .map(|action| {
                        let (glyph, label) = action.look();
                        let button = IconButton::new(label, glyph, label);
                        let button = match action {
                            FileAction::Copy => button.shortcut(keys::PICTURE_COPY.shown()),
                            _ => button,
                        };
                        button
                            .build(&t)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_viewer_file(action, window, cx)
                            }))
                    }),
            )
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
            _ if on_its_way.is_some() => picture_box,
            (Some(path), _) => picture_box.child(moving_picture(
                SharedString::from(format!("viewer-img-{id}")),
                path,
                |picture| {
                    picture
                        .size_full()
                        .with_loading(|| div().child("Loading…").into_any_element())
                        .with_fallback(move || damaged_in_place(&t))
                },
            )),
            (None, true) => picture_box
                .flex_col()
                .gap(Theme::space(2))
                .child(problem("Couldn't load this image", &t).text_color(c.muted))
                .child(
                    icon_button("viewer-retry", Icon::Retry, "Try again", &t).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.run_viewer_file(FileAction::TryAgain, window, cx)
                        }),
                    ),
                ),
            (None, false) if damaged => picture_box.child(
                div()
                    .id("viewer-damaged")
                    .role(Role::Status)
                    .aria_label(DAMAGED)
                    .child(DAMAGED),
            ),
            (None, false) => picture_box.child(loading("Loading…", &t)),
        };
        let arrow = |id: &'static str, glyph, label: &'static str, keys, toward| {
            div().w(px(SIDE_ROOM)).flex().justify_center().child(
                IconButton::new(id, glyph, label)
                    .shortcut(keys)
                    .build(&t)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.arrow_pressed(toward, window, cx)
                    })),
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
                    keys::PICTURE_BEFORE.shown(),
                    Toward::Older,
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
                true => arrow(
                    "viewer-next",
                    Icon::Disclose,
                    "Next image",
                    keys::PICTURE_AFTER.shown(),
                    Toward::Newer,
                ),
                false => div().w(px(SIDE_ROOM)),
            });
        let caption = div()
            .h(px(TOP_ROOM))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(t.size.small))
            .children(note);

        Some(
            trap_focus(div().id("image-viewer"), &focus)
                .key_context(format!("{} {KEY_CONTEXT}", form::KEY_CONTEXT).as_str())
                .role(Role::Dialog)
                .aria_label(SharedString::from(format!("Image: {}", file.name)))
                .on_key_down(
                    cx.listener(|this, ev, window, cx| this.image_viewer_key(ev, window, cx)),
                )
                .on_action(cx.listener(|this, _: &CopyImage, window, cx| {
                    this.picture_menu.close(window, cx);
                    this.run_viewer_file(FileAction::Copy, window, cx)
                }))
                .on_action(
                    cx.listener(|this, _: &ShowMenu, window, cx| {
                        this.viewer_menu_keyed(window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, press, window, cx| {
                        this.viewer_right_clicked(press, window, cx)
                    }),
                )
                .absolute()
                .inset_0()
                .occlude()
                .bg(c.bg.opacity(shows))
                .text_color(c.text)
                .flex()
                .flex_col()
                .child(toolbar.opacity(shows))
                .child(stage)
                .child(caption)
                .children(on_its_way)
                .children(menu)
                .into_any_element(),
        )
    }
}
