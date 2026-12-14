//! Files in the desktop app (M1 slice 7): pick or drop files to send with a message,
//! see images inline (animated GIF and WebP play), save other files.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, FontWeight, Image, ImageFormat, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, PathPromptOptions, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::error::ClientError;
use yapp_domain::{ChannelId, MAX_ATTACHMENTS_PER_MESSAGE};
use yapp_protocol::http::AttachmentDto;

use crate::errors;
use crate::form;
use crate::icons::{Icon, icon, icon_button};
use crate::shell::Shell;
use crate::text_input::PastedFile;
use crate::theme::Theme;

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

/// A file waiting to go with the next message. A pasted image is written to a
/// temporary folder of its own, removed when this is dropped (sent, removed from the
/// composer, or abandoned).
pub struct PendingFile {
    pub path: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

impl PendingFile {
    fn on_disk(path: PathBuf) -> Self {
        PendingFile { path, _temp: None }
    }

    /// Write pasted image data to a temporary file named like a screenshot.
    fn pasted(image: &Image, at: &jiff::civil::DateTime) -> std::io::Result<Self> {
        let dir = tempfile::Builder::new().prefix("yapp-paste-").tempdir()?;
        let path = dir.path().join(pasted_image_name(image.format, at));
        std::fs::write(&path, &image.bytes)?;
        Ok(PendingFile {
            path,
            _temp: Some(dir),
        })
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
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

/// A file's local copy, as far as the UI knows.
pub enum LocalFile {
    Loading,
    Ready(PathBuf),
    Failed,
}

impl Shell {
    /// "Attach": pick files to send with the next message.
    pub(crate) fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |s, cx| s.add_files(paths, cx));
            }
        })
        .detach();
    }

    /// Files picked or dropped: they go with the next message.
    pub(crate) fn add_files(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let files = paths
            .into_iter()
            .filter(|p| p.is_file())
            .map(PendingFile::on_disk);
        self.add_pending(files, cx);
    }

    /// Pasted into the composer: copied files go as they are; image data is written
    /// to a temporary file first (off the UI thread).
    pub(crate) fn add_pasted(&mut self, pasted: Vec<PastedFile>, cx: &mut Context<Self>) {
        let mut images = Vec::new();
        let mut paths = Vec::new();
        for file in pasted {
            match file {
                PastedFile::Path(path) => paths.push(path),
                PastedFile::Image(image) => images.push(image),
            }
        }
        self.add_files(paths, cx);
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
            let _ = this.update(cx, |s, cx| match result {
                Ok(Ok(files)) => s.add_pending(files, cx),
                Ok(Err(e)) => s.show_composer_error(format!("Couldn't paste the image: {e}"), cx),
                Err(e) => s.show_composer_error(format!("Couldn't paste the image: {e}"), cx),
            });
        })
        .detach();
    }

    fn add_pending(
        &mut self,
        files: impl IntoIterator<Item = PendingFile>,
        cx: &mut Context<Self>,
    ) {
        for file in files {
            if self.pending_files.len() >= MAX_ATTACHMENTS_PER_MESSAGE {
                self.composer_error = Some(format!(
                    "A message carries at most {MAX_ATTACHMENTS_PER_MESSAGE} files"
                ));
                break;
            }
            if !self.pending_files.iter().any(|f| f.path == file.path) {
                self.pending_files.push(file);
            }
        }
        cx.notify();
    }

    fn show_composer_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.composer_error = Some(message);
        cx.notify();
    }

    /// Upload the picked files, then send them with `text`. The draft and the files stay
    /// until it is sent, so nothing is lost if an upload fails.
    pub(crate) fn send_with_files(
        &mut self,
        channel: ChannelId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.uploading {
            return;
        }
        self.uploading = true;
        self.composer_error = None;
        let files: Vec<PathBuf> = self.pending_files.iter().map(|f| f.path.clone()).collect();
        let client = self.client.clone();
        let reply_to = self.replying_to.as_ref().map(|r| r.id);
        let job = self.rt.spawn(async move {
            let mut uploaded = Vec::with_capacity(files.len());
            for file in &files {
                uploaded.push(client.upload_attachment(channel, file).await?);
            }
            match reply_to {
                Some(to) => client.send_reply(channel, to, &text, uploaded).await,
                None => client.send_message_with(channel, &text, uploaded).await,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.uploading = false;
                match result {
                    Ok(Ok(_)) => {
                        s.pending_files.clear();
                        // Only the reply just sent: another may have begun meanwhile.
                        if s.replying_to.as_ref().map(|r| r.id) == reply_to {
                            s.replying_to = None;
                        }
                        s.composer.update(cx, |c, cx| c.clear(window, cx));
                    }
                    Ok(Err(e)) => {
                        s.composer_error = Some(format!(
                            "Not sent: {}",
                            errors::user_message(&e, "the server")
                        ))
                    }
                    Err(e) => s.composer_error = Some(format!("Not sent: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The local copy of `file` if it's here; otherwise start fetching it (the list
    /// redraws when it arrives).
    fn local_file(&mut self, file: &AttachmentDto, cx: &mut Context<Self>) -> Option<PathBuf> {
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
            .spawn(async move { client.attachment_file(&wanted).await });
        let id = file.id;
        cx.spawn(async move |this, cx| {
            let state = match job.await {
                Ok(Ok(path)) => LocalFile::Ready(path),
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
        let target = cx.prompt_for_new_path(&dir, Some(&file.name));
        let client = self.client.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = target.await else {
                return;
            };
            let job = rt.spawn(async move {
                let src = client.attachment_file(&file).await?;
                tokio::fs::copy(&src, &dest).await?;
                Ok::<_, ClientError>(())
            });
            let err = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |s, cx| {
                s.composer_error = Some(format!("Not saved: {err}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// A message's files: images inline at their fitted size (click opens them in the
    /// system viewer), other files as a name, size and "Save…".
    pub(crate) fn render_attachments(
        &mut self,
        files: &[AttachmentDto],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let items: Vec<AnyElement> = files
            .iter()
            .map(|f| self.render_attachment(f, &t, cx))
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let removed = self
            .editing
            .as_ref()
            .map(|e| e.removed.clone())
            .unwrap_or_default();
        let mut items = Vec::new();
        for (i, f) in files.iter().enumerate() {
            if removed.contains(&f.id) {
                continue;
            }
            let item = self.render_attachment(f, &t, cx);
            let id = f.id;
            items.push(
                div()
                    .relative()
                    .flex()
                    .child(item)
                    .child(
                        div().absolute().top(px(6.0)).left(px(6.0)).child(
                            icon_button(("remove-file", i), Icon::Delete, "Remove file", &t)
                                .bg(c.surface_base)
                                .border_color(c.line)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.toggle_removed(id, cx)),
                                ),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let n = removed.len();
        div()
            // Keep focus in the edit box (a click on a row focuses the message list).
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .pt(Theme::space(1))
            .children(items)
            .when(n > 0, |d| {
                let what = if n == 1 {
                    "1 file".to_owned()
                } else {
                    format!("{n} files")
                };
                d.child(
                    div()
                        .flex()
                        .gap(px(3.0))
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(format!("{what} will be removed when you save ·"))
                        .child(
                            div()
                                .id("undo-remove")
                                .role(Role::Button)
                                .tab_stop(true)
                                .text_color(c.accent)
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
    /// anything else as a name, size and "Save…".
    fn render_attachment(
        &mut self,
        file: &AttachmentDto,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match file.image {
            Some(info) if file.sticker => {
                let (w, h) = fit_within(info.width, info.height, STICKER_MAX, STICKER_MAX);
                self.render_image(file, w, h, false, cx)
            }
            Some(info) => {
                let (w, h) = fit_within(info.width, info.height, IMAGE_MAX_W, IMAGE_MAX_H);
                self.render_image(file, w, h, true, cx)
            }
            None => self.render_file(file, t, cx),
        }
    }

    /// An image, `framed` (rounded, on a backdrop while it loads) unless it's a sticker.
    fn render_image(
        &mut self,
        file: &AttachmentDto,
        w: f32,
        h: f32,
        framed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let id = file.id;
        let frame = div()
            .id(SharedString::from(format!("att-{id}")))
            .w(px(w))
            .h(px(h))
            .when(framed, |d| {
                d.rounded(px(t.radius.md))
                    .overflow_hidden()
                    .bg(c.surface_hover)
            })
            .cursor_pointer();
        match (self.local_file(file, cx), self.local_files.get(&id)) {
            // Clickable frames are buttons, so assistive technology can find and press them.
            (Some(path), _) => frame
                .role(Role::Button)
                .aria_label(format!("Open {}", file.name))
                .on_click(cx.listener({
                    let path = path.clone();
                    move |_, _, _, cx| cx.open_with_system(&path)
                }))
                // An id lets an animated image play (GPUI keeps its frame there).
                .child(
                    img(path)
                        .id(SharedString::from(format!("att-img-{id}")))
                        .size_full(),
                )
                .into_any_element(),
            (None, Some(LocalFile::Failed)) => frame
                .role(Role::Button)
                .aria_label(format!("Couldn't load {}. Try again", file.name))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(t.size.caption))
                .text_color(c.ink_muted)
                .child("Couldn't load · click to retry")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.local_files.remove(&id);
                    cx.notify();
                }))
                .into_any_element(),
            (None, _) => frame.into_any_element(),
        }
    }

    fn render_file(&self, file: &AttachmentDto, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = t.colors;
        let save = file.clone();
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .max_w(px(IMAGE_MAX_W))
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .child(icon(Icon::File, 24.0, c.ink_muted))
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
                            .text_color(c.ink_muted)
                            .child(format_size(file.size)),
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

    /// The files waiting to go with the next message, each removable.
    pub(crate) fn render_pending_files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let uploading = self.uploading;
        div()
            .flex()
            .flex_wrap()
            .gap(Theme::space(2))
            .pb(Theme::space(2))
            .children(self.pending_files.iter().enumerate().map(|(i, file)| {
                let name = file.name();
                let thumbnail = looks_like_image(&name).then(|| {
                    img(file.path.clone())
                        .size(px(28.0))
                        .rounded(px(t.radius.sm))
                        .object_fit(ObjectFit::Cover)
                });
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(2))
                    .py(px(2.0))
                    .rounded(px(t.radius.sm))
                    .bg(c.surface_hover)
                    .text_size(px(t.size.small))
                    .children(thumbnail)
                    .child(div().max_w(px(220.0)).truncate().child(name))
                    .when(!uploading, |d| {
                        d.child(
                            form::link(("pending-remove", i), "×", c.ink_muted, &t)
                                .aria_label("Remove file")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.pending_files.len() {
                                        this.pending_files.remove(i);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
            }))
            .when(uploading, |d| {
                d.child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.ink_muted)
                        .child("Uploading…"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn image_names_are_recognized_case_insensitively() {
        assert!(looks_like_image("cat.PNG"));
        assert!(looks_like_image("Pasted image 2026-12-13 at 15.30.12.jpg"));
        assert!(
            looks_like_image("a.jpeg") && looks_like_image("a.gif") && looks_like_image("a.webp")
        );
        assert!(!looks_like_image("notes.pdf"));
        assert!(!looks_like_image("png"));
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(2_411_724), "2.3 MB");
        assert_eq!(format_size(1 << 30), "1.0 GB");
    }
}
