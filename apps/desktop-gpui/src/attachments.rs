//! Files in the desktop app (M1 slice 7): pick or drop files to send with a message,
//! see images inline (animated GIF and WebP play), save other files.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, FontWeight, Image, ImageFormat, Img, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_client_core::composer::{Attached, Attachment};
use yapp_client_core::error::ClientError;
use yapp_client_core::{UploadKind, size_text};
use yapp_domain::{MAX_ATTACHMENTS_PER_MESSAGE, Tone, file_name_on_disk};
use yapp_protocol::http::AttachmentDto;

use crate::beside_chat::{Card, Face};
use crate::composer::ComposeTarget;
use crate::errors;
use crate::file_dialog;
use crate::files_said::files_said;
use crate::gif_play;
use crate::icons::{Icon, icon};
use crate::message_row::RowMenu;
use crate::moving_picture::moving_picture;
use crate::shell::Shell;
use crate::small_moves::glide::Gliding;
use crate::text_input::PastedFile;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::note::note;

/// A picture's frame: rounded, a hairline round it, and a backdrop while it loads.
pub(crate) fn as_card<E: Styled>(frame: E, t: &Theme) -> E {
    frame
        .rounded(px(t.radius.md))
        .overflow_hidden()
        .border_1()
        .border_color(t.colors.line)
        .bg(t.colors.hover)
}

/// The largest an inline image is drawn; smaller images keep their size.
pub const IMAGE_MAX_W: f32 = 360.0;
pub const IMAGE_MAX_H: f32 = 280.0;
/// A sent sticker is shown at most this big, without a frame.
pub const STICKER_MAX: f32 = 160.0;

/// The size to draw a `w`×`h` image at: scaled down to fit `max_w`×`max_h` keeping its
/// shape, never scaled up, at least 1×1.
pub fn fit_within(w: u32, h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.0);
    ((w * scale).round().max(1.0), (h * scale).round().max(1.0))
}

/// The name a pasted image is sent under, like a screenshot's: "Pasted image
/// 2026-12-13 at 15.30.12.png".
pub fn pasted_image_name(format: ImageFormat, at: &jiff::civil::DateTime) -> String {
    let ext = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    };
    format!(
        "Pasted image {} at {}.{ext}",
        at.strftime("%Y-%m-%d"),
        at.strftime("%H.%M.%S")
    )
}

/// "512 B", "1.5 KB", "2.3 MB", "1.0 GB" (powers of 1024).
pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    for unit in ["KB", "MB", "GB"] {
        if value < 1024.0 {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

/// Where to save a file the user named `chosen` in the Save dialog, which suggested
/// `suggested`: a name with no extension gets the suggested name's, so a file saved
/// as `report` from `report.txt` is still a `.txt`. A name with its own extension
/// stays as chosen, and so does one where adding the extension would land on a file
/// that's already there, since the dialog only asked about overwriting the name chosen.
pub(crate) fn with_suggested_extension(chosen: PathBuf, suggested: &str) -> PathBuf {
    if chosen.extension().is_some() {
        return chosen;
    }
    let Some(extension) = Path::new(suggested).extension() else {
        return chosen;
    };
    let mut completed = chosen.clone().into_os_string();
    completed.push(".");
    completed.push(extension);
    let completed = PathBuf::from(completed);
    match completed.exists() {
        true => chosen,
        false => completed,
    }
}

/// What `format` is to the decoder, if it's one that comes from a clipboard and not every
/// client shows.
pub(crate) fn not_for_the_web(format: ImageFormat) -> Option<image::ImageFormat> {
    match format {
        ImageFormat::Bmp => Some(image::ImageFormat::Bmp),
        ImageFormat::Tiff => Some(image::ImageFormat::Tiff),
        ImageFormat::Ico => Some(image::ImageFormat::Ico),
        ImageFormat::Pnm => Some(image::ImageFormat::Pnm),
        ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::Webp
        | ImageFormat::Gif
        | ImageFormat::Svg => None,
    }
}

/// Pasted image data in a format every client shows inline. A bitmap pasted on
/// Windows (Print Screen, Paint and many Win32 apps put only `CF_DIB` on the clipboard)
/// arrives as uncompressed BMP; it and the other formats that aren't web formats are
/// re-encoded as PNG. Data that can't be decoded is kept as it came, so the paste
/// still goes through, as a file.
fn web_ready(image: &Image) -> (ImageFormat, Cow<'_, [u8]>) {
    let Some(decode_as) = not_for_the_web(image.format) else {
        return (image.format, Cow::Borrowed(&image.bytes));
    };
    let png = image::load_from_memory_with_format(&image.bytes, decode_as)
        .and_then(|decoded| yapp_rendition::png(&decoded));
    match png {
        Ok(png) => (ImageFormat::Png, Cow::Owned(png)),
        Err(e) => {
            log::warn!("pasted {:?} image kept as it came: {e}", image.format);
            (image.format, Cow::Borrowed(&image.bytes))
        }
    }
}

/// The files among `paths` (not folders), as they are on disk.
fn on_disk(paths: impl IntoIterator<Item = PathBuf>) -> impl Iterator<Item = PendingFile> {
    paths
        .into_iter()
        .filter(|p| p.is_file())
        .map(PendingFile::on_disk)
}

/// A file on its way into the draft. A pasted image is written to a temporary folder
/// of its own, kept (in the shell's `pasted`) until it's sent or taken off the draft.
pub struct PendingFile {
    pub path: PathBuf,
    temp: Option<tempfile::TempDir>,
}

impl PendingFile {
    fn on_disk(path: PathBuf) -> Self {
        PendingFile { path, temp: None }
    }

    /// A pasted file, or the file that pasted image data is written to.
    pub(crate) fn of_pasted(file: PastedFile, at: &jiff::civil::DateTime) -> std::io::Result<Self> {
        match file {
            PastedFile::Path(path) => Ok(PendingFile::on_disk(path)),
            PastedFile::Image(image) => PendingFile::pasted(&image, at),
        }
    }

    /// Write pasted image data to a temporary file named like a screenshot.
    fn pasted(image: &Image, at: &jiff::civil::DateTime) -> std::io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("yapp-paste-").tempdir()?;
        let (format, bytes) = web_ready(image);
        let path = dir.path().join(pasted_image_name(format, at));
        std::fs::write(&path, &bytes)?;
        Ok(PendingFile {
            path,
            temp: Some(dir),
        })
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// As the draft holds it.
    fn attachment(&self) -> Attachment {
        let name = self.name();
        Attachment {
            path: self.path.clone(),
            bytes: std::fs::metadata(&self.path).map_or(0, |m| m.len()),
            image: looks_like_image(&name),
            approved: None,
            name,
        }
    }
}

/// Why a file named `name` of `size` bytes can't be sent when the server takes at most
/// `limit` bytes ("big.bin is 30 MB. Files can be up to 25 MB."); none if it can, or
/// if the limit isn't known yet (the server still checks).
pub fn too_large(name: &str, size: u64, limit: Option<u64>) -> Option<String> {
    let limit = limit?;
    (size > limit).then(|| {
        let why = ClientError::FileTooLarge {
            what: UploadKind::File,
            max_bytes: Some(limit),
        };
        format!(
            "{name} is {}. {}",
            size_text(size),
            errors::sentence(&why.to_string())
        )
    })
}

/// Whether a file's name says it is an image the composer can show a thumbnail of
/// (only a hint for the preview; the server decides what is sent as an image).
pub fn looks_like_image(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && ["png", "jpg", "jpeg", "gif", "webp"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
}

/// What stands for a picture that can't be shown, seen and said. Asking for it again
/// brings the same one, so it's only offered as a file.
pub(crate) const DAMAGED: &str = "This picture is damaged.";

/// What stands in the place of a picture that turns out to be damaged only as it's drawn.
pub(crate) fn damaged_in_place(t: &Theme) -> AnyElement {
    div()
        .id("damaged")
        .role(Role::Status)
        .aria_label(DAMAGED)
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(DAMAGED)
        .into_any_element()
}

/// A file's local copy, as far as the UI knows.
pub enum LocalFile {
    Loading,
    Ready(PathBuf),
    /// It didn't arrive.
    Failed,
    /// It's here, but it can't be shown.
    Damaged,
}

impl Shell {
    /// "Attach": pick files to send with `target`'s next message.
    pub(crate) fn pick_files(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        // Where they were picked for, even if that has closed when they arrive.
        let Some(timeline) = self.timeline_of(target) else {
            return;
        };
        let picked = file_dialog::several("Attach", cx);
        cx.spawn(async move |this, cx| {
            let paths = picked.await;
            if !paths.is_empty() {
                let _ = this.update(cx, |s, cx| s.add_pending(timeline, on_disk(paths), cx));
            }
        })
        .detach();
    }

    /// Files picked or dropped: they go with `target`'s next message.
    pub(crate) fn add_files(
        &mut self,
        target: ComposeTarget,
        paths: impl IntoIterator<Item = PathBuf>,
        cx: &mut Context<Self>,
    ) {
        // Where a line says you can't write, they'd wait in a composer that isn't there.
        if !self.may_write_here() {
            return;
        }
        if let Some(timeline) = self.timeline_of(target) {
            self.add_pending(timeline, on_disk(paths), cx);
        }
    }

    /// Pasted into the composer: copied files go as they are; image data is written
    /// to a temporary file first (off the UI thread).
    pub(crate) fn add_pasted(
        &mut self,
        target: ComposeTarget,
        pasted: Vec<PastedFile>,
        cx: &mut Context<Self>,
    ) {
        let Some(timeline) = self.timeline_of(target) else {
            return;
        };
        let mut images = Vec::new();
        let mut paths = Vec::new();
        for file in pasted {
            match file {
                PastedFile::Path(path) => paths.push(path),
                PastedFile::Image(image) => images.push(image),
            }
        }
        self.add_pending(timeline, on_disk(paths), cx);
        if images.is_empty() {
            return;
        }
        let at = jiff::Zoned::now().datetime();
        let job = self.rt.spawn(async move {
            images
                .iter()
                .map(|image| PendingFile::pasted(image, &at))
                .collect::<std::io::Result<Vec<_>>>()
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                let why = match result {
                    Ok(Ok(files)) => return s.add_pending(timeline, files, cx),
                    Ok(Err(e)) => e.to_string(),
                    Err(e) => e.to_string(),
                };
                // Said where it was pasted, if that's still open.
                if let Some(at) = s.composer_showing(timeline) {
                    s.show_composer_error(at, format!("Couldn't paste the image: {why}"), cx)
                }
            });
        })
        .detach();
    }

    /// Files for `timeline`'s draft: in the composer showing it, or, if it closed while
    /// they were on their way (a thread), in its kept draft for when it opens again.
    fn add_pending(
        &mut self,
        timeline: Timeline,
        files: impl IntoIterator<Item = PendingFile>,
        cx: &mut Context<Self>,
    ) {
        let limit = self.client.upload_limit();
        let max = MAX_ATTACHMENTS_PER_MESSAGE;
        for file in files {
            let attachment = file.attachment();
            let over = too_large(&attachment.name, attachment.bytes, limit);
            let looks_like_image = attachment.image && over.is_none();
            let showing = self.composer_showing(timeline);
            let attached = match showing.and_then(|t| self.composer_mut(t)) {
                Some(composer) => composer.model_mut().attach(attachment, max),
                None => self.parked_drafts.attach(timeline, attachment, max),
            };
            match attached {
                Attached::Added => {
                    if looks_like_image {
                        self.look_at_draft_picture(file.path.clone(), cx);
                    }
                    // Said at once, and the chip stays marked until it's removed.
                    if let (Some(why), Some(target)) = (over, showing) {
                        self.show_problem_in(target, why);
                    }
                    if let Some(temp) = file.temp {
                        self.pasted.insert(file.path, temp);
                    }
                }
                Attached::AlreadyThere => {}
                Attached::Full => {
                    if let Some(target) = showing {
                        self.show_problem_in(
                            target,
                            format!(
                                "A message carries at most {MAX_ATTACHMENTS_PER_MESSAGE} files"
                            ),
                        );
                    }
                    break;
                }
            }
        }
        cx.notify();
    }

    /// Why `target`'s draft's files can't all go, naming the first too-large one.
    pub(crate) fn draft_too_large(&self, target: ComposeTarget) -> Option<String> {
        let limit = self.client.upload_limit();
        (self.composer(target)?.model().attachments().iter())
            .find_map(|f| too_large(&f.name, f.bytes, limit))
    }

    /// Take the file at `index` off `target`'s draft.
    pub(crate) fn remove_attachment(
        &mut self,
        target: ComposeTarget,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if self.is_sending(target) {
            return;
        }
        let removed = (self.composer_mut(target)).and_then(|c| c.model_mut().detach(index));
        if let Some(file) = removed {
            self.forget_pasted(&[file.path]);
            cx.notify();
        }
    }

    /// These files are gone from their draft (sent): a pasted one's copy goes too.
    pub(crate) fn forget_pasted(&mut self, paths: &[PathBuf]) {
        for path in paths {
            self.pasted.remove(path);
        }
    }

    fn show_composer_error(
        &mut self,
        target: ComposeTarget,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.show_problem_in(target, message);
        cx.notify();
    }

    /// The local copy of `file`, a picture, if it's here; otherwise start fetching it (the
    /// list redraws when it arrives).
    pub(crate) fn local_file(
        &mut self,
        file: &AttachmentDto,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        match self.local_files.get(&file.id) {
            Some(LocalFile::Ready(path)) => return Some(path.clone()),
            Some(_) => return None,
            None => {}
        }
        self.local_files.insert(file.id, LocalFile::Loading);
        let client = self.client.clone();
        let wanted = file.clone();
        let job = self
            .rt
            .spawn(async move { client.picture_file(&wanted).await });
        let id = file.id;
        cx.spawn(async move |this, cx| {
            let state = match job.await {
                Ok(Ok(path)) => LocalFile::Ready(path),
                Ok(Err(ClientError::NotShown)) => LocalFile::Damaged,
                Ok(Err(e)) => {
                    log::warn!("fetching a file: {e}");
                    LocalFile::Failed
                }
                Err(e) => {
                    log::warn!("fetching a file: {e}");
                    LocalFile::Failed
                }
            };
            let _ = this.update(cx, |s, cx| {
                s.local_files.insert(id, state);
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// "Save…": ask where, then copy the file there (downloading it first if needed).
    pub(crate) fn save_file(&mut self, file: AttachmentDto, cx: &mut Context<Self>) {
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = file_name_on_disk(&file.name);
        let target = file_dialog::save_as(&dir, &suggested, cx);
        let client = self.client.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |this, cx| {
            let Some(dest) = target.await else {
                return;
            };
            // Windows hides known extensions by default, and GPUI's save dialog sets
            // no default extension, so an edited name comes back without one (#107).
            // Elsewhere the extension is visible, so leaving it out is a choice.
            let dest = if cfg!(windows) {
                with_suggested_extension(dest, &suggested)
            } else {
                dest
            };
            let _ = this.update(cx, |s, cx| s.forget_image_failure(cx));
            let job = rt.spawn(async move { client.save_attachment(&file, dest).await });
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => s.show_file_failure("Not saved", &e, cx),
                    Err(e) => s.show_problem(format!("Not saved: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A message's files: images inline at their fitted size (click opens them in the
    /// image viewer, `image_viewer.rs`), voice messages and videos to play
    /// (`voice_message/`, `video_message/`), other files as a name, size and "Save…".
    pub(crate) fn render_attachments(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let items: Vec<AnyElement> = (row.attachments.iter())
            .map(|f| {
                f.voice
                    .and_then(|voice| self.render_voice_message(row, pane, f, voice, cx))
                    .or_else(|| self.render_video_message(row, pane, f, cx))
                    .unwrap_or_else(|| {
                        let menu = RowMenu::of_file(row.local_id, pane, f.id);
                        self.render_attachment(f, pane, Some(menu), &t, cx)
                    })
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .pt(Theme::space(1))
            .children(items)
    }

    /// The edited message's files, each with a button to remove it on save; removed
    /// ones are hidden, with a way to bring them back.
    pub(crate) fn render_attachments_editing(
        &mut self,
        files: &[AttachmentDto],
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let removed = self
            .editing
            .as_ref()
            .map(|e| e.removed.clone())
            .unwrap_or_default();
        let going = files.iter().filter(|f| removed.contains(&f.id));
        let going = files_said(&going.cloned().collect::<Vec<_>>());
        let mut items = Vec::new();
        for (i, f) in files.iter().enumerate() {
            if removed.contains(&f.id) {
                continue;
            }
            let item = self.render_attachment(f, pane, None, &t, cx);
            let id = f.id;
            items.push(
                div()
                    .relative()
                    .flex()
                    .child(item)
                    .child(
                        div().absolute().top(px(6.0)).left(px(6.0)).child(
                            IconButton::new(("remove-file", i), Icon::Delete, "Remove file")
                                .over(c.bg)
                                .framed(c.line)
                                .build(&t)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.toggle_removed(id, cx)),
                                ),
                        ),
                    )
                    .into_any_element(),
            );
        }
        div()
            // Keep focus in the edit box (a click on a row focuses the message list).
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .pt(Theme::space(1))
            .children(items)
            .when_some(going, |d, what| {
                d.child(
                    div()
                        .flex()
                        .gap(px(3.0))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(note(format!("{what} will be removed when you save ·"), &t))
                        .child(
                            div()
                                .id("undo-remove")
                                .role(Role::Button)
                                .aria_label("Undo: keep the files")
                                .map(reachable)
                                .text_color(c.accent_text)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    for f in removed.clone() {
                                        this.toggle_removed(f, cx);
                                    }
                                }))
                                .child("Undo"),
                        ),
                )
            })
            .into_any_element()
    }

    /// One file: an image at its fitted size (a sticker smaller, without a frame), or
    /// anything else as a name, size and "Save…". `menu` is what a right-click on it
    /// opens; without one it opens the message's.
    fn render_attachment(
        &mut self,
        file: &AttachmentDto,
        pane: ComposeTarget,
        menu: Option<RowMenu>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match file.image {
            Some(info) if file.sticker => {
                let (w, h) = fit_within(info.width, info.height, STICKER_MAX, STICKER_MAX);
                self.render_image(file, pane, menu, (w, h), false, cx)
            }
            Some(info) => {
                let (w, h) = fit_within(info.width, info.height, IMAGE_MAX_W, IMAGE_MAX_H);
                self.render_image(file, pane, menu, (w, h), true, cx)
            }
            None => self.render_file(file, menu, None, t, cx),
        }
    }

    /// An image, `framed` (rounded, on a backdrop while it loads) unless it's a sticker.
    fn render_image(
        &mut self,
        file: &AttachmentDto,
        pane: ComposeTarget,
        menu: Option<RowMenu>,
        (w, h): (f32, f32),
        framed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let id = file.id;
        let selector = format!("picture-{}", file.name);
        let frame = div()
            .id(SharedString::from(format!("att-{id}")))
            .debug_selector(move || selector.clone())
            .w(px(w))
            .h(px(h))
            .when(framed, |d| as_card(d, &t))
            .cursor_pointer()
            .focus_visible(|s| s.border_2().border_color(c.focus_ring));
        let frame = Self::with_file_menu(frame, menu.clone(), cx);
        let opened = file.clone();
        let kept = self.local_file(file, cx);
        let just_sent = self.picture_just_sent(id, kept.clone(), cx);
        match (kept, self.local_files.get(&id)) {
            // Clickable frames are buttons, so assistive technology can find and press them.
            (Some(path), _) => {
                let (picture, play) = match gif_play::may_move(&file.content_type) {
                    _ if just_sent.is_some() => {
                        let picture = div().size_full().children(just_sent);
                        (picture.into_any_element(), None)
                    }
                    true if file.sticker => (self.render_sticker(file, path), None),
                    true => {
                        let source = gif_play::Source::File(path);
                        self.render_picture(gif_play::Which::File(id), source, &file.name, cx)
                    }
                    false => {
                        let picture = img(path).size_full();
                        let picture = picture.with_fallback(move || damaged_in_place(&t));
                        (picture.into_any_element(), None)
                    }
                };
                let frame = frame
                    .role(Role::Button)
                    .aria_label(format!("Open {}", file.name))
                    .map(reachable)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // The row under it would take the keys back for the list.
                        cx.stop_propagation();
                        this.open_image_viewer_from(opened.clone(), pane, window, cx)
                    }))
                    .child(picture);
                // Beside the frame, not in it: a button in a button can't be told apart.
                let face = Face {
                    fill: c.hover,
                    round: px(if framed { t.radius.md } else { 0.0 }),
                    picture: None,
                    draws: None,
                };
                let cards = &self.beside.cards;
                let lies = cards.lies(pane, Card::Picture(id, pane), face);
                div()
                    .relative()
                    .w(px(w))
                    // It's in the viewer, or on its way: its place is kept.
                    .when(self.beside.has_picture(id, pane), |d| d.opacity(0.0))
                    .child(frame)
                    .child(lies)
                    .children(play)
                    .into_any_element()
            }
            (None, Some(LocalFile::Failed)) => frame
                .role(Role::Button)
                .aria_label(format!("Couldn't load {}. Try again", file.name))
                .map(reachable)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child("Couldn't load · click to retry")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.local_files.remove(&id);
                    cx.notify();
                }))
                .into_any_element(),
            (None, Some(LocalFile::Damaged)) => self.render_file(file, menu, Some(DAMAGED), &t, cx),
            (None, _) => frame.children(just_sent).into_any_element(),
        }
    }

    /// A sticker, moving if it does, but not in Focus.
    fn render_sticker(&self, file: &AttachmentDto, path: PathBuf) -> AnyElement {
        let t = self.theme;
        let dressed = |picture: Img| {
            let picture = picture.size_full();
            picture.with_fallback(move || damaged_in_place(&t))
        };
        match self.tone_here() {
            Tone::Focus => dressed(img(path)).into_any_element(),
            _ => {
                let id = SharedString::from(format!("sticker-{}", file.id));
                moving_picture(id, path, dressed).into_any_element()
            }
        }
    }

    /// A file as its name, size and "Save…", with what's `wrong` in place of the size.
    fn render_file(
        &self,
        file: &AttachmentDto,
        menu: Option<RowMenu>,
        wrong: Option<&'static str>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = t.colors;
        let save = file.clone();
        let selector = format!("file-{}", file.name);
        let card = div().id(SharedString::from(format!("file-{}", file.id)));
        Self::with_file_menu(card, menu, cx)
            .debug_selector(move || selector.clone())
            .when_some(wrong, |d, wrong| {
                d.role(Role::Group)
                    .aria_label(format!("{}. {wrong}", file.name))
            })
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .max_w(px(IMAGE_MAX_W))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .child(
                div()
                    .flex_none()
                    .size(px(36.0))
                    .rounded(px(t.radius.sm))
                    .bg(c.hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::File, 18.0, c.muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(file.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(wrong.map_or_else(|| format_size(file.size), Into::into)),
                    ),
            )
            .child(
                icon_button(
                    SharedString::from(format!("save-{}", file.id)),
                    Icon::Download,
                    "Save…",
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.save_file(save.clone(), cx))),
            )
            .into_any_element()
    }

    /// `target`'s draft's files as cards: a thumbnail (or a file icon), the name and
    /// size, and a way to take each off.
    pub(crate) fn render_pending_files(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let sending = self.is_sending(target);
        let files = (self.composer(target))
            .map(|c| c.model().attachments().to_vec())
            .unwrap_or_default();
        let limit = self.client.upload_limit();
        let in_chat =
            (self.timeline_of(target)).is_some_and(|t| self.pictures_sent.has_those_of(t));
        let gliding = Gliding::default();
        div()
            .id("draft-files")
            .relative()
            .role(Role::List)
            .aria_label("Files to send")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(3))
            .pb(px(10.0))
            .child(gliding.top_mark())
            .children(
                files
                    .iter()
                    .enumerate()
                    .filter(|_| !in_chat)
                    .map(|(i, file)| {
                        let over = too_large(&file.name, file.bytes, limit);
                        let picture = if let Some(path) = self.draft_pictures.of(file) {
                            img(path)
                                .size(px(34.0))
                                .rounded(px(t.radius.sm))
                                .object_fit(ObjectFit::Cover)
                                .into_any_element()
                        } else {
                            div()
                                .size(px(34.0))
                                .flex_none()
                                .rounded(px(t.radius.sm))
                                .bg(c.hover)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(Icon::File, 16.0, c.soft))
                                .into_any_element()
                        };
                        let path = file.path.display();
                        let place = SharedString::from(format!("draft-file-place-{path}"));
                        let card = div()
                            .id(("draft-file", i))
                            .role(Role::ListItem)
                            .aria_label(SharedString::from(over.clone().unwrap_or_else(|| {
                                format!("{}, {}", file.name, format_size(file.bytes))
                            })))
                            .group("draft-file")
                            .w(px(196.0))
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .pl(px(5.0))
                            .pr(px(4.0))
                            .py(px(5.0))
                            .rounded(px(t.radius.md))
                            .border_1()
                            // A file the server is known to refuse is marked until
                            // it's taken off.
                            .border_color(if over.is_some() { c.danger } else { c.line })
                            .bg(c.bg)
                            .child(picture)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(t.size.small))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(file.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption - 0.5))
                                            .text_color(if over.is_some() {
                                                c.danger
                                            } else {
                                                c.muted
                                            })
                                            .child(match over {
                                                Some(_) => {
                                                    format!("{}, too large", size_text(file.bytes))
                                                }
                                                None => format_size(file.bytes),
                                            }),
                                    ),
                            )
                            .when(!sending, |d| {
                                d.child(
                                    icon_button(
                                        ("draft-file-remove", i),
                                        Icon::Close,
                                        "Remove file",
                                        &t,
                                    )
                                    .size(px(22.0))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.remove_attachment(target, i, cx),
                                    )),
                                )
                            });
                        gliding.pushed(place.into(), i, card)
                    }),
            )
            .when(sending, |d| {
                d.child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child("Sending…"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_file_named_without_an_extension_gets_the_suggested_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chosen = dir.path().join("æøå navn med mellomrom");
        assert_eq!(
            with_suggested_extension(chosen.clone(), "æøå navn med mellomrom.txt"),
            dir.path().join("æøå navn med mellomrom.txt")
        );
        assert_eq!(
            with_suggested_extension(dir.path().join("renamed"), "report.tar.gz"),
            dir.path().join("renamed.gz"),
            "only the last extension, as the dialog shows it"
        );
    }

    #[test]
    fn a_saved_file_keeps_the_extension_the_user_typed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chosen = dir.path().join("notes.md");
        assert_eq!(
            with_suggested_extension(chosen.clone(), "notes.txt"),
            chosen
        );
    }

    #[test]
    fn a_saved_file_without_a_suggested_extension_is_left_as_chosen() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chosen = dir.path().join("renamed");
        assert_eq!(with_suggested_extension(chosen.clone(), "Makefile"), chosen);
    }

    #[test]
    fn adding_the_extension_never_overwrites_a_file_the_dialog_did_not_ask_about() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("report.txt"), b"keep me").expect("write");
        let chosen = dir.path().join("report");
        assert_eq!(
            with_suggested_extension(chosen.clone(), "report.txt"),
            chosen,
            "report.txt is already there"
        );
    }

    #[test]
    fn images_shrink_to_fit_keeping_their_shape() {
        assert_eq!(
            fit_within(100, 50, 360.0, 280.0),
            (100.0, 50.0),
            "small stays"
        );
        assert_eq!(fit_within(720, 280, 360.0, 280.0), (360.0, 140.0), "wide");
        assert_eq!(fit_within(280, 1120, 360.0, 280.0), (70.0, 280.0), "tall");
        assert_eq!(
            fit_within(10_000, 1, 360.0, 280.0),
            (360.0, 1.0),
            "never below 1"
        );
    }

    #[test]
    fn pasted_images_are_named_by_time_and_format() {
        let at = jiff::civil::date(2026, 12, 13).at(15, 30, 12, 0);
        assert_eq!(
            pasted_image_name(ImageFormat::Png, &at),
            "Pasted image 2026-12-13 at 15.30.12.png"
        );
        assert_eq!(
            pasted_image_name(ImageFormat::Jpeg, &at).rsplit('.').next(),
            Some("jpg")
        );
        assert_eq!(
            pasted_image_name(ImageFormat::Webp, &at).rsplit('.').next(),
            Some("webp")
        );
    }

    #[test]
    fn a_file_over_the_limit_is_named_with_its_size_and_the_limit() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(
            too_large("big.bin", 30 * MB, Some(25 * MB)).as_deref(),
            Some("big.bin is 30 MB. Files can be up to 25 MB.")
        );
        assert_eq!(too_large("ok.bin", 25 * MB, Some(25 * MB)), None);
        assert_eq!(
            too_large("big.bin", 30 * MB, None),
            None,
            "before the server says its limit, the server decides"
        );
    }

    #[test]
    fn image_names_are_recognized_case_insensitively() {
        assert!(looks_like_image("cat.PNG"));
        assert!(looks_like_image("Pasted image 2026-12-13 at 15.30.12.jpg"));
        assert!(
            looks_like_image("a.jpeg") && looks_like_image("a.gif") && looks_like_image("a.webp")
        );
        assert!(!looks_like_image("notes.pdf"));
        assert!(!looks_like_image("png"));
    }

    /// A 2×1 image (red, then half-transparent blue) encoded as `format`.
    fn two_pixels(format: image::ImageFormat) -> Vec<u8> {
        let pixels = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128])
            .expect("2×1 RGBA buffer");
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut bytes, format)
            .expect("encode test image");
        bytes.into_inner()
    }

    fn pasted(format: ImageFormat, bytes: Vec<u8>) -> PendingFile {
        let at = jiff::civil::date(2026, 12, 15).at(23, 39, 25, 0);
        PendingFile::pasted(&Image::from_bytes(format, bytes), &at).expect("write pasted image")
    }

    #[test]
    fn a_pasted_bitmap_is_sent_as_a_png_with_the_same_pixels() {
        let file = pasted(ImageFormat::Bmp, two_pixels(image::ImageFormat::Bmp));

        assert_eq!(file.name(), "Pasted image 2026-12-15 at 23.39.25.png");
        assert!(looks_like_image(&file.name()));
        let written = std::fs::read(&file.path).expect("read pasted file");
        let decoded = image::load_from_memory_with_format(&written, image::ImageFormat::Png)
            .expect("a PNG")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.into_raw(), vec![255, 0, 0, 255, 0, 0, 255, 128]);
    }

    /// What GPUI makes of a Windows `CF_DIB` clipboard bitmap: a 40-byte
    /// BITMAPINFOHEADER, 32 bits per pixel, no compression, bottom-up rows, and the
    /// fourth byte of each pixel left at zero.
    fn windows_clipboard_bitmap() -> Vec<u8> {
        let mut dib = Vec::new();
        for v in [40u32, 2, 1] {
            dib.extend_from_slice(&v.to_le_bytes()); // header size, width, height
        }
        dib.extend_from_slice(&1u16.to_le_bytes()); // planes
        dib.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        dib.extend_from_slice(&[0; 24]); // BI_RGB, then sizes and palette counts
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]); // BGRx: red, blue
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&(14 + dib.len() as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes()); // pixels start after both headers
        bmp.extend_from_slice(&dib);
        bmp
    }

    #[test]
    fn a_windows_clipboard_bitmap_is_sent_as_an_opaque_png() {
        let file = pasted(ImageFormat::Bmp, windows_clipboard_bitmap());

        assert_eq!(file.name(), "Pasted image 2026-12-15 at 23.39.25.png");
        let written = std::fs::read(&file.path).expect("read pasted file");
        let decoded = image::load_from_memory_with_format(&written, image::ImageFormat::Png)
            .expect("a PNG")
            .to_rgba8();
        assert_eq!(decoded.into_raw(), vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn a_pasted_tiff_is_sent_as_a_png() {
        let file = pasted(ImageFormat::Tiff, two_pixels(image::ImageFormat::Tiff));

        assert_eq!(file.path.extension().and_then(|e| e.to_str()), Some("png"));
    }

    #[test]
    fn a_pasted_png_is_written_unchanged() {
        let bytes = two_pixels(image::ImageFormat::Png);
        let file = pasted(ImageFormat::Png, bytes.clone());

        assert_eq!(file.name(), "Pasted image 2026-12-15 at 23.39.25.png");
        assert_eq!(std::fs::read(&file.path).expect("read pasted file"), bytes);
    }

    #[test]
    fn a_bitmap_that_cannot_be_read_is_kept_as_it_came() {
        let file = pasted(ImageFormat::Bmp, b"BM not really a bitmap".to_vec());

        assert_eq!(file.name(), "Pasted image 2026-12-15 at 23.39.25.bmp");
        assert_eq!(
            std::fs::read(&file.path).expect("read pasted file"),
            b"BM not really a bitmap"
        );
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(2_411_724), "2.3 MB");
        assert_eq!(format_size(1 << 30), "1.0 GB");
    }
}
