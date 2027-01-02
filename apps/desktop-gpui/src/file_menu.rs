//! What you can do with a picture, a video or a file, in words: the rows a right-click on
//! one adds over its message's own (`message_row/toolbar.rs`), those of the opened picture's
//! menu (`image_viewer/menu.rs`) and the buttons over it. They're one list, so the same thing
//! has the same name and the same place everywhere.

use std::path::PathBuf;

use gpui::{
    ClipboardItem, Context, Image, ImageFormat, InteractiveElement, MouseButton, MouseDownEvent,
    Window,
};
use yapp_client_core::cache::MessageView;
use yapp_protocol::http::AttachmentDto;

use crate::attachments::LocalFile;
use crate::composer::ComposeTarget;
use crate::icons::Icon;
use crate::message_row::RowMenu;
use crate::shell::Shell;
use crate::ui::menu::{MenuItem, ShowMenu};

/// What a button shows, and its name.
pub(crate) type Named = (Icon, &'static str);

/// One thing to do with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileAction {
    /// Fetch a picture again that didn't load.
    TryAgain,
    /// Show a picture in the viewer.
    Open,
    /// A video's play button, as it is now.
    Watch(Named),
    /// The button of a video's sound, as it is now.
    Sound(Named),
    Copy,
    Save,
    ShowInFolder,
    OpenExternally,
}

/// What a file is here and now, which decides what it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Thing {
    Picture(Held),
    Video {
        watch: Named,
        sound: Named,
    },
    /// Anything that can only be saved, a damaged picture or video too.
    File,
}

/// Whether a picture is on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    Here,
    Coming,
    Failed,
}

/// What `thing` offers, in the order it's listed.
pub(crate) fn rows(thing: Thing) -> Vec<FileAction> {
    use FileAction::*;
    match thing {
        Thing::Picture(Held::Here) => vec![Open, Copy, Save, ShowInFolder, OpenExternally],
        Thing::Picture(Held::Failed) => vec![TryAgain, Save],
        Thing::Picture(Held::Coming) | Thing::File => vec![Save],
        Thing::Video { watch, sound } => vec![Watch(watch), Sound(sound), Save],
    }
}

impl FileAction {
    pub(crate) fn look(self) -> Named {
        match self {
            FileAction::TryAgain => (Icon::Retry, "Try again"),
            FileAction::Open => (Icon::Enlarge, "Open"),
            FileAction::Watch(look) | FileAction::Sound(look) => look,
            FileAction::Copy => (Icon::Copy, "Copy image"),
            FileAction::Save => (Icon::Download, "Save…"),
            FileAction::ShowInFolder => (Icon::ShowInFolder, "Show in folder"),
            FileAction::OpenExternally => (Icon::OpenExternally, "Open in default app"),
        }
    }

    /// Its row in a menu that hears it as `action`.
    pub(crate) fn item<A>(self, action: A) -> MenuItem<A> {
        let (glyph, label) = self.look();
        MenuItem::new(action, label).icon(glyph)
    }
}

/// What a menu for `file` is called.
pub(crate) fn menu_name(file: &AttachmentDto) -> String {
    let kind = match (file.image, file.video) {
        (Some(_), _) => "Image",
        (None, Some(_)) => "Video",
        (None, None) => "File",
    };
    format!("{kind}: {}", crate::invite_offer::plain_line(&file.name))
}

impl Shell {
    /// What `file`, a picture, is now.
    pub(crate) fn picture_thing(&self, file: &AttachmentDto) -> Thing {
        match self.local_files.get(&file.id) {
            Some(LocalFile::Ready(_)) => Thing::Picture(Held::Here),
            Some(LocalFile::Failed) => Thing::Picture(Held::Failed),
            Some(LocalFile::Damaged) => Thing::File,
            Some(LocalFile::Loading) | None => Thing::Picture(Held::Coming),
        }
    }

    /// What `file` in `row` is now, as `pane` shows it.
    pub(crate) fn file_thing(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
    ) -> Thing {
        match (self.video_thing(row, pane, file), file.image) {
            (Some(video), _) => video,
            (None, Some(_)) => self.picture_thing(file),
            (None, None) => Thing::File,
        }
    }

    /// `el`, a file in a message, with `menu` on a right-click, the Menu key and ⇧F10. The
    /// message under it keeps its own for everywhere else.
    pub(crate) fn with_file_menu<E: InteractiveElement>(
        el: E,
        menu: Option<RowMenu>,
        cx: &mut Context<Self>,
    ) -> E {
        let Some(menu) = menu else { return el };
        let by_key = menu.clone();
        el.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.row_menu.right_clicked(menu.clone(), press, window, cx);
                cx.notify();
            }),
        )
        .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
            this.row_menu.keyed(by_key.clone(), window, cx);
            cx.notify();
        }))
    }

    /// Do `action` with `file`; `shown` is the message it's in and the pane, for what plays
    /// there.
    pub(crate) fn run_file(
        &mut self,
        action: FileAction,
        file: &AttachmentDto,
        shown: Option<(ComposeTarget, &MessageView)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = match self.local_files.get(&file.id) {
            Some(LocalFile::Ready(path)) => Some(path.clone()),
            _ => None,
        };
        match (action, path) {
            (FileAction::TryAgain, _) => {
                self.local_files.remove(&file.id);
                self.forget_image_failure(cx);
                cx.notify();
            }
            (FileAction::Open, _) => {
                let pane = shown.map_or(ComposeTarget::Channel, |(pane, _)| pane);
                self.open_image_viewer_from(file.clone(), pane, window, cx)
            }
            (FileAction::Watch(_), _) => {
                if let Some((pane, row)) = shown {
                    self.watch_or_pause(row, pane, file, window, cx);
                }
            }
            (FileAction::Sound(_), _) => self.mute_videos(cx),
            (FileAction::Save, _) => self.save_file(file.clone(), cx),
            (FileAction::Copy, Some(path)) => self.copy_image(file, path, cx),
            (FileAction::ShowInFolder, Some(path)) => cx.reveal_path(&path),
            (FileAction::OpenExternally, Some(path)) => cx.open_with_system(&path),
            // Not offered then.
            (FileAction::Copy | FileAction::ShowInFolder | FileAction::OpenExternally, None) => {}
        }
    }

    /// Put the pixels of `file`, held at `path`, on the clipboard, read off the UI thread.
    fn copy_image(&mut self, file: &AttachmentDto, path: PathBuf, cx: &mut Context<Self>) {
        let Some(format) = ImageFormat::from_mime_type(&file.content_type) else {
            let why = "Couldn't copy: this kind of image can't go on the clipboard";
            return self.say_in_sight(Err(why), cx);
        };
        let read = cx
            .background_executor()
            .spawn(async move { std::fs::read(path) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(bytes) => {
                    let image = Image::from_bytes(format, bytes);
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    this.say_in_sight(Ok("Copied the image"), cx);
                }
                Err(e) => {
                    log::warn!("reading an image to copy: {e}");
                    this.say_in_sight(Err("Couldn't copy: the file couldn't be read"), cx);
                }
            });
        })
        .detach();
    }

    /// Say how something with a file went, where you look: under the picture while the
    /// viewer is open, which covers the rest.
    pub(crate) fn say_in_sight(
        &mut self,
        went: Result<&'static str, &'static str>,
        cx: &mut Context<Self>,
    ) {
        match (self.image_viewer.is_some(), went) {
            (true, went) => self.say_in_viewer(went, cx),
            (false, Ok(done)) => self.show_toast(done, None, cx),
            (false, Err(why)) => {
                self.show_problem(why);
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(thing: Thing) -> Vec<&'static str> {
        rows(thing).into_iter().map(|a| a.look().1).collect()
    }

    #[test]
    fn what_needs_the_picture_waits_until_its_here() {
        assert_eq!(
            labels(Thing::Picture(Held::Here)),
            [
                "Open",
                "Copy image",
                "Save…",
                "Show in folder",
                "Open in default app"
            ]
        );
        assert_eq!(labels(Thing::Picture(Held::Coming)), ["Save…"]);
        assert_eq!(labels(Thing::Picture(Held::Failed)), ["Try again", "Save…"]);
    }

    #[test]
    fn a_video_says_what_its_buttons_say() {
        let video = Thing::Video {
            watch: (Icon::Pause, "Pause"),
            sound: (Icon::Silent, "Sound on"),
        };
        assert_eq!(labels(video), ["Pause", "Sound on", "Save…"]);
    }

    #[test]
    fn a_file_can_be_saved() {
        assert_eq!(labels(Thing::File), ["Save…"]);
    }
}
