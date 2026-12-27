//! Making a sound out of a file on this device, or giving one another name and emoji. The
//! file is read here and never sent: what goes to the server is one YAPP makes of the part
//! you choose (`yapp_media_livekit::soundboard::Original`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point,
    SharedString, Subscription, Task, Window,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{MAX_SOUND_NAME_CHARS, ReactionEmoji, SoundName, WorkspaceId};
use yapp_media_livekit::soundboard::{NoSound, Original};
use yapp_protocol::soundboard::SoundDto;

use super::hearing::{Hearing, Hears};
use super::part::{BARS, Part};
use crate::emoji_picker::{EmojiEvent, EmojiPicker, Kind, Offer};
use crate::errors;
use crate::file_dialog;
use crate::job::Job;
use crate::popover::PopoverToggle;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;

pub(super) enum FormEvent {
    /// Nothing is to be made or changed after all.
    Left,
    Added(SoundDto),
    Changed(SoundDto),
}

impl EventEmitter<FormEvent> for SoundForm {}

impl Hears for SoundForm {
    fn hearing(&mut self) -> &mut Hearing {
        &mut self.hearing
    }

    fn not_heard(&mut self, why: String) {
        self.problem = Some(why);
    }
}

pub(super) struct SoundForm {
    pub(super) theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    pub(super) what: What,
    pub(super) name: Entity<TextInput>,
    /// The name it got from its file: the next file's takes its place, unless you typed one.
    name_from_file: String,
    pub(super) emoji: Option<ReactionEmoji>,
    pub(super) picker: Option<(Entity<EmojiPicker>, Subscription)>,
    /// Whether the picker is open, by its button.
    picks: PopoverToggle,
    pub(super) hearing: Hearing,
    /// Why the last thing you asked for didn't work.
    pub(super) problem: Option<String>,
    pub(super) choose: FocusHandle,
    pub(super) pick_emoji: FocusHandle,
    _subs: Vec<Subscription>,
    _choosing: Option<Task<()>>,
    saving: Option<Saving>,
}

/// It's being sent; given up when this is dropped.
struct Saving {
    _job: Job,
    _task: Task<()>,
}

pub(super) enum What {
    Add {
        workspace: WorkspaceId,
        file: Chosen,
        /// You made it, or may share it.
        may_share: bool,
    },
    Change(SoundDto),
}

/// The file a sound is made of.
#[derive(Default)]
pub(super) struct Chosen {
    /// It stays until another one is read.
    pub(super) read: Option<Read>,
    reading: Option<Task<()>>,
    /// Why the last one you chose isn't it.
    pub(super) refused: Option<String>,
}

impl Chosen {
    pub(super) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Whether there's no file and none is coming.
    pub(super) fn is_none(&self) -> bool {
        self.read.is_none() && !self.is_reading()
    }
}

pub(super) struct Read {
    original: Arc<Original>,
    /// What it's called on this device: only shown.
    pub(super) called: SharedString,
    pub(super) drawn: Vec<f32>,
    pub(super) part: Part,
}

impl Read {
    pub(super) fn whole(&self) -> std::time::Duration {
        self.original.length()
    }
}

/// A name for a sound made of the file at `path`: the file's, as far as one may be.
fn name_from_file(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let words: Vec<&str> = (stem.split(|c: char| c.is_whitespace() || "_-".contains(c)))
        .filter(|word| !word.is_empty())
        .collect();
    let name: String = words.join(" ").chars().take(MAX_SOUND_NAME_CHARS).collect();
    match SoundName::parse(&name) {
        Ok(name) => name.to_string(),
        Err(_) => String::new(),
    }
}

/// What a file has, and how loud each bar of its drawing is.
type Drawn = (Original, Vec<f32>);

/// The file at `path`, read and drawn. It isn't opened when it's larger than one may be, and
/// no more than that is read if it grows meanwhile.
fn read(path: &Path) -> Result<Drawn, String> {
    use std::io::Read as _;
    let not_opened = |e: std::io::Error| format!("The file couldn't be read: {e}");
    let about = std::fs::metadata(path).map_err(not_opened)?;
    if !about.is_file() {
        return Err(NoSound::OtherFile.to_string());
    }
    if about.len() > Original::MAX_BYTES {
        return Err(NoSound::TooLarge.to_string());
    }
    let file = std::fs::File::open(path).map_err(not_opened)?;
    let mut bytes = Vec::with_capacity(about.len() as usize);
    let mut file = file.take(Original::MAX_BYTES + 1);
    file.read_to_end(&mut bytes).map_err(not_opened)?;
    draw(&bytes).map_err(|e| e.to_string())
}

pub(super) fn draw(file: &[u8]) -> Result<Drawn, NoSound> {
    let original = Original::read(file)?;
    let drawn = original.waveform(BARS);
    Ok((original, drawn))
}

impl SoundForm {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        what: What,
        cx: &mut Context<Self>,
    ) -> Self {
        let (name, emoji) = match &what {
            What::Add { .. } => (String::new(), None),
            What::Change(sound) => (sound.name.to_string(), sound.emoji.clone()),
        };
        let colors = input_colors(&theme);
        let name = cx.new(|cx| TextInput::new("Airhorn, Drum roll…", colors, cx).with_text(name));
        let subs = vec![
            cx.subscribe(&name, |this, _, _: &Submit, cx| this.save(cx)),
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.problem = None;
                cx.notify();
            }),
        ];
        SoundForm {
            theme,
            rt,
            client,
            what,
            name,
            name_from_file: String::new(),
            emoji,
            picker: None,
            picks: PopoverToggle::default(),
            hearing: Hearing::default(),
            problem: None,
            choose: cx.focus_handle().tab_stop(true),
            pick_emoji: cx.focus_handle().tab_stop(true),
            _subs: subs,
            _choosing: None,
            saving: None,
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        self.name.update(cx, |name, cx| name.set_colors(colors, cx));
        // It takes the new one when it next opens.
        self.picker = None;
        self.picks.close();
        cx.notify();
    }

    /// The name of the page it's on.
    pub(super) fn title(&self) -> SharedString {
        match &self.what {
            What::Add { .. } => "Add a sound".into(),
            What::Change(sound) => sound.name.to_string().into(),
        }
    }

    pub(super) fn in_a_call(&self) -> bool {
        self.client.voice_here().is_some()
    }

    fn file_mut(&mut self) -> Option<&mut Chosen> {
        match &mut self.what {
            What::Add { file, .. } => Some(file),
            What::Change(_) => None,
        }
    }

    fn read_file(&self) -> Option<&Read> {
        match &self.what {
            What::Add { file, .. } => file.read.as_ref(),
            What::Change(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn pretend_no_problem(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
    }

    // ---- the file ----------------------------------------------------------------------

    /// Asks for a file, unless one is being read.
    pub(super) fn choose_file(&mut self, cx: &mut Context<Self>) {
        if self.file_mut().is_none_or(|file| file.is_reading()) {
            return;
        }
        let picked = file_dialog::one("Choose", cx);
        self._choosing = Some(cx.spawn(async move |this, cx| {
            if let Some(path) = picked.await {
                let _ = this.update(cx, |this, cx| this.take_file(path, cx));
            }
        }));
    }

    /// Read the file at `path`, to have it in place of the one there is.
    pub(super) fn take_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.problem = None;
        let job = self.rt.spawn({
            let path = path.clone();
            async move {
                let read = tokio::task::spawn_blocking(move || read(&path)).await;
                read.unwrap_or_else(|e| Err(e.to_string()))
            }
        });
        let Some(file) = self.file_mut() else {
            return;
        };
        file.refused = None;
        file.reading = Some(cx.spawn(async move |this, cx| {
            let read = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| this.file_read(&path, read, cx));
        }));
        cx.notify();
    }

    /// The file at `path` was read, or can't be used: then the one before stays, as it was cut.
    pub(super) fn file_read(
        &mut self,
        path: &Path,
        read: Result<Drawn, String>,
        cx: &mut Context<Self>,
    ) {
        // Such as that it was still being read.
        self.problem = None;
        let Some(file) = self.file_mut() else {
            return;
        };
        file.reading = None;
        match read {
            Ok((original, drawn)) => {
                let called = path.file_name().unwrap_or_default().to_string_lossy();
                file.read = Some(Read {
                    part: Part::of(original.length()),
                    called: called.into_owned().into(),
                    original: Arc::new(original),
                    drawn,
                });
                self.hearing.stop();
                let name = self.name.read(cx).text();
                if name.trim().is_empty() || name == self.name_from_file {
                    self.name_from_file = name_from_file(path);
                    let name = self.name_from_file.clone();
                    self.name.update(cx, |input, cx| input.set_text(name, cx));
                }
            }
            Err(why) => file.refused = Some(why),
        }
        cx.notify();
    }

    /// The part that's heard is another one now: what plays was the one before.
    pub(super) fn move_part(&mut self, part: Part, cx: &mut Context<Self>) {
        let Some(file) = self.file_mut() else {
            return;
        };
        if let Some(read) = file.read.as_mut().filter(|read| read.part != part) {
            read.part = part;
            // You go on with this one.
            file.refused = None;
            self.hearing.stop();
            self.problem = None;
            cx.notify();
        }
    }

    pub(super) fn hear(&mut self, cx: &mut Context<Self>) {
        if self.hearing.is_on() {
            self.hearing.stop();
            return cx.notify();
        }
        let Some(read) = self.read_file() else {
            return;
        };
        let (original, part) = (read.original.clone(), read.part);
        self.problem = None;
        let cut = async move { cut(original, part).await.map(Arc::from) };
        self.hearing.start(None, (&self.rt, &self.client), cut, cx);
    }

    // ---- what it's called --------------------------------------------------------------

    /// The picker's button was clicked, going down at `at` with the mouse.
    pub(super) fn toggle_picker(
        &mut self,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picks.clicked(at);
        if !self.picks.is_open() {
            return self.close_picker(window, cx);
        }
        // One of the workspace's own could be deleted under the sound.
        let offer = Offer {
            custom: Vec::new(),
            stickers: None,
            gifs: None,
            kind: Kind::Emoji,
        };
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        let picker = cx.new(|cx| EmojiPicker::new(client, rt, theme, offer, window, cx));
        let sub = cx.subscribe_in(&picker, window, |this, _, event, window, cx| match event {
            EmojiEvent::Picked(picked) => {
                this.emoji = ReactionEmoji::parse(picked).ok();
                this.close_picker(window, cx);
            }
            EmojiEvent::Dismiss => this.close_picker(window, cx),
            // It has neither stickers nor GIFs.
            EmojiEvent::Sticker(_) | EmojiEvent::Gif { .. } | EmojiEvent::Confirm(_) => {}
        });
        window.focus(&picker.focus_handle(cx), cx);
        self.picker = Some((picker, sub));
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.picks.close();
        window.focus(&self.pick_emoji, cx);
        cx.notify();
    }

    /// A press outside the picker; `at` as `popover::may_click` says. The keys go where that was.
    pub(super) fn pressed_outside(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.picks.pressed_outside(at);
        self.picker = None;
        cx.notify();
    }

    pub(super) fn no_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.emoji = None;
        window.focus(&self.pick_emoji, cx);
        cx.notify();
    }

    pub(super) fn flip_may_share(&mut self, cx: &mut Context<Self>) {
        if let What::Add { may_share, .. } = &mut self.what {
            *may_share = !*may_share;
            self.problem = None;
            cx.notify();
        }
    }

    /// Whether there's something here that would be lost.
    pub(super) fn is_begun(&self, cx: &App) -> bool {
        let name = self.name.read(cx).text();
        match &self.what {
            What::Add {
                file, may_share, ..
            } => {
                let nothing_yet = file.is_none() && name.trim().is_empty();
                !nothing_yet || self.emoji.is_some() || *may_share
            }
            What::Change(sound) => name != sound.name.as_str() || self.emoji != sound.emoji,
        }
    }

    // ---- saving ------------------------------------------------------------------------

    /// The name it's to have, or what is still missing.
    pub(super) fn ready(&self, cx: &App) -> Result<SoundName, String> {
        if let What::Add { file, .. } = &self.what {
            if file.is_reading() {
                return Err("The file is still being read.".into());
            }
            if file.read.is_none() {
                return Err("Choose a file first.".into());
            }
        }
        let name = self.name.read(cx).text();
        if name.trim().is_empty() {
            return Err("Give the sound a name.".into());
        }
        let name = SoundName::parse(name).map_err(|e| errors::sentence(&e.to_string()))?;
        match self.what {
            What::Add {
                may_share: false, ..
            } => Err("Say that you made it, or are allowed to share it here.".into()),
            _ => Ok(name),
        }
    }

    pub(super) fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Whether to leave is being asked. Sending it is given up: the server drops what it
    /// didn't get whole. The picker goes first: it would be over the question.
    pub(super) fn asked_to_leave(&mut self, cx: &mut Context<Self>) {
        self.saving = None;
        if let Some((picker, _)) = &self.picker {
            picker.update(cx, |_, cx| cx.emit(EmojiEvent::Dismiss));
        }
        cx.notify();
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        let name = match self.ready(cx) {
            Ok(name) => name,
            Err(missing) => {
                self.problem = Some(missing);
                return cx.notify();
            }
        };
        self.hearing.stop();
        let (client, emoji) = (self.client.clone(), self.emoji.clone());
        let said = |e| errors::user_message(&e, "the server");
        let job = match &self.what {
            What::Change(sound) => {
                let sound = sound.clone();
                self.rt.spawn(async move {
                    let changed = client.edit_sound(&sound, name, emoji).await;
                    changed.map(FormEvent::Changed).map_err(said)
                })
            }
            What::Add {
                workspace,
                file: Chosen {
                    read: Some(read), ..
                },
                ..
            } => {
                let (workspace, original, part) = (*workspace, read.original.clone(), read.part);
                self.rt.spawn(async move {
                    let file = cut(original, part).await?;
                    let added = client.add_sound(workspace, name, emoji, file).await;
                    added.map(FormEvent::Added).map_err(said)
                })
            }
            What::Add { .. } => return,
        };
        self.problem = None;
        let sending = Job(job.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                match result {
                    Ok(done) => cx.emit(done),
                    Err(why) => this.problem = Some(why),
                }
                cx.notify();
            });
        });
        self.saving = Some(Saving {
            _job: sending,
            _task: task,
        });
        cx.notify();
    }
}

/// The file YAPP makes of `part`, away from everything that mustn't wait.
async fn cut(original: Arc<Original>, part: Part) -> Result<Vec<u8>, String> {
    let made = tokio::task::spawn_blocking(move || original.cut(part.start(), part.length()));
    let made = made.await.map_err(|e| e.to_string())?;
    made.map_err(|e| e.to_string())
}

impl Focusable for SoundForm {
    /// What to do first.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.what {
            What::Add { .. } => self.choose.clone(),
            What::Change(_) => self.name.focus_handle(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_name_is_offered_as_the_sounds() {
        let name = |path: &str| name_from_file(Path::new(path));
        assert_eq!(name("/x/Sad_trombone-2.wav"), "Sad trombone 2");
        assert_eq!(name("/x/horn.final.ogg"), "horn.final");
        assert_eq!(name("/x/---.wav"), "");
        assert_eq!(name("/x/a\u{202E}b.wav"), "", "nothing hidden");
        assert_eq!(name(&format!("/x/{}.wav", "å".repeat(50))), "å".repeat(32));
    }

    #[test]
    fn what_isnt_a_file_or_is_too_large_isnt_read() {
        let dir = tempfile::tempdir().unwrap();
        let why = |path: &Path| read(path).err().unwrap();
        assert_eq!(why(dir.path()), NoSound::OtherFile.to_string());
        let large = dir.path().join("large.wav");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(Original::MAX_BYTES + 1).unwrap();
        assert_eq!(why(&large), NoSound::TooLarge.to_string());
        assert!(why(&dir.path().join("gone.wav")).contains("couldn't be read"));
    }
}
