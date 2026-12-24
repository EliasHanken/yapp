//! The Look page: a workspace's icon, colour and name, with how it will look drawn on top.
//! Nothing changes for anyone else until Save, but for putting the look before this one
//! back, which can be put back itself. Who has the switch for the look and who may give the
//! workspace a new name can be different people: each has their part.

mod draft;
mod left;
mod view;

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    PathPromptOptions, Pixels, Subscription, Task, Window, actions,
};
use yapp_client_core::{ClientError, ClientHandle, LookPlace};
use yapp_domain::{IconLetters, IconShape, Power, ProfileColour, Standing, WorkspaceId};
use yapp_protocol::look::{LookDto, LookPageDto};

use crate::avatar::{Cut, CutFor, ProfileImages, cut, cut_file};
use crate::emoji_picker::{EmojiEvent, EmojiPicker, Kind, Offer};
use crate::errors;
use crate::remote::Remote;
use crate::text_input::{Changed, PastedFile, TextInput, pasted_files};
use crate::theme::Theme;
use draft::{Draft, Shows};
use left::{Left, Whose};

actions!(look_page, [PastePicture]);

/// Around the page: what's pasted while none of its boxes has the keys is a picture.
pub(crate) const KEY_CONTEXT: &str = "Look";

/// What someone may do on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct May {
    look: bool,
    name: bool,
}

impl May {
    fn of(standing: Standing) -> May {
        May {
            look: standing.may(Power::ChangeLook),
            name: standing.may(Power::ManageSettings),
        }
    }
}

pub(crate) struct LookPage {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    may: May,
    /// The look as the server last said.
    saved: Remote<LookPageDto>,
    saved_name: String,
    draft: Draft,
    letters: Entity<TextInput>,
    name: Entity<TextInput>,
    /// Open while an emoji is being picked.
    picker: Option<(Entity<EmojiPicker>, Subscription)>,
    images: ProfileImages,
    /// A picked picture is being made ready.
    cutting: bool,
    busy: bool,
    /// How the last thing done here went.
    note: Option<Result<String, String>>,
    tz: jiff::tz::TimeZone,
    focus: FocusHandle,
    /// The button that opens the emoji, which gets the keys back.
    emoji_button: FocusHandle,
    /// How high the drawing on top was when last drawn.
    drawing_height: Rc<Cell<Pixels>>,
    _tasks: Vec<Task<()>>,
}

impl Focusable for LookPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LookPage {
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        (workspace, name): (WorkspaceId, String),
        standing: Standing,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = crate::shell::input_colors(&theme);
        let letters = cx.new(|cx| TextInput::new("From the name", colors, cx));
        let name_input = cx.new(|cx| TextInput::new("What it's called", colors, cx));
        name_input.update(cx, |input, cx| input.set_text(name.clone(), cx));
        let typed = |this: &mut Self, _, _: &Changed, cx: &mut Context<Self>| this.typed(cx);
        cx.subscribe(&letters, typed).detach();
        cx.subscribe(&name_input, typed).detach();
        cx.on_release(|this, cx| {
            let left = Left {
                draft: this.draft.clone(),
                name: this.renames(cx).then(|| this.new_name(cx)),
            };
            left.keep(this.whose(), cx);
        })
        .detach();
        // Opened in place of another, this one is made before that one goes.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.take_up(cx));
        });
        LookPage {
            theme,
            rt,
            client,
            workspace,
            may: May::of(standing),
            saved: Remote::Loading,
            saved_name: name,
            draft: Draft::default(),
            letters,
            name: name_input,
            picker: None,
            images: ProfileImages::default(),
            cutting: false,
            busy: false,
            note: None,
            tz: jiff::tz::TimeZone::system(),
            focus: cx.focus_handle(),
            emoji_button: cx.focus_handle().tab_stop(true),
            drawing_height: Rc::default(),
            _tasks: Vec::new(),
        }
    }

    fn whose(&self) -> Whose {
        (self.client.user_id(), self.workspace)
    }

    /// Go on with what wasn't saved when the page last closed.
    fn take_up(&mut self, cx: &mut Context<Self>) {
        let Some(Left { draft, name }) = Left::take(self.whose(), cx) else {
            return;
        };
        self.draft = draft;
        if let Some(page) = self.saved.loaded() {
            self.draft.follow(&page.look);
        }
        self.show_letters(cx);
        if let Some(name) = name {
            self.name.update(cx, |i, cx| i.set_text(name, cx));
        }
        cx.notify();
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = crate::shell::input_colors(&theme);
        for input in [&self.letters, &self.name] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    /// Something about the workspace changed, maybe by someone else: what it's called (`name`),
    /// how it looks, or where you stand and so which part of the page is yours.
    pub(super) fn follow(&mut self, name: &str, standing: Standing, cx: &mut Context<Self>) {
        let may = May::of(standing);
        let seen = self.saved.loaded().map(|page| &page.look);
        let stale = seen.is_some_and(|look| *look != self.client.look(self.workspace));
        if (stale || self.may != may) && !self.busy {
            self.may = may;
            self.reload(cx);
        }
        self.follow_name(name, cx);
    }

    fn follow_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if name == self.saved_name || self.busy {
            return;
        }
        let untouched = !self.renames(cx);
        self.saved_name = name.to_owned();
        if untouched {
            self.name
                .update(cx, |i, cx| i.set_text(name.to_owned(), cx));
        }
        cx.notify();
    }

    /// Ask how it looks now. What's changed here and not saved stays.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.may.look {
            return;
        }
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move { client.look_page(ws).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let answer = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| match answer {
                Remote::Loaded(page) => this.told(page, cx),
                // What's here already stays, and saving says what's wrong.
                other if this.saved.loaded().is_none() => {
                    this.saved = other;
                    cx.notify();
                }
                _ => {}
            });
        }));
    }

    /// The server says it looks like `page`.
    fn told(&mut self, page: LookPageDto, cx: &mut Context<Self>) {
        self.follow_look(&page.look, cx);
        self.saved = Remote::Loaded(page);
        cx.notify();
    }

    /// It looks like `look` now: what isn't changed here follows.
    fn follow_look(&mut self, look: &LookDto, cx: &mut Context<Self>) {
        let letters = self.draft.letters.clone();
        self.draft.follow(look);
        if self.draft.letters != letters {
            self.show_letters(cx);
        }
    }

    /// Change `look` from here on.
    fn start_from(&mut self, look: &LookDto, cx: &mut Context<Self>) {
        self.picker = None;
        self.draft = Draft::of(look);
        self.show_letters(cx);
    }

    /// Have the box say the letters the icon has.
    fn show_letters(&mut self, cx: &mut Context<Self>) {
        let letters = self.draft.letters.clone().unwrap_or_default();
        self.letters.update(cx, |i, cx| i.set_text(letters, cx));
    }

    fn new_name(&self, cx: &App) -> String {
        self.name.read(cx).text().trim().to_owned()
    }

    fn renames(&self, cx: &App) -> bool {
        self.may.name && !self.is_name_locked() && self.new_name(cx) != self.saved_name
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.draft.type_letters(self.letters.read(cx).text());
        // A box filled in with what was saved says nothing new.
        if !self.unsaved(cx).is_empty() {
            self.note = None;
        }
        cx.notify();
    }

    /// Change what isn't saved yet with `change`.
    fn change(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        change(&mut self.draft);
        self.note = None;
        cx.notify();
    }

    fn show(&mut self, shows: Shows, cx: &mut Context<Self>) {
        self.picker = None;
        self.change(|draft| draft.shows = shows, cx);
    }

    fn pick_shape(&mut self, shape: IconShape, cx: &mut Context<Self>) {
        self.change(|draft| draft.shape = Some(shape), cx);
    }

    fn pick_colour(&mut self, colour: ProfileColour, cx: &mut Context<Self>) {
        self.change(|draft| draft.colour = Some(colour), cx);
    }

    fn shuffle(&mut self, cx: &mut Context<Self>) {
        let id = self.workspace;
        self.change(|draft| draft.shuffle(id), cx);
    }

    fn make_up(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        self.change(Draft::make_up, cx);
        self.show_letters(cx);
    }

    // ---- an emoji ------------------------------------------------------------------------

    fn toggle_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            return cx.notify();
        }
        // A workspace's own emoji can be deleted while the icon stays.
        let offer = Offer {
            custom: Vec::new(),
            stickers: None,
            gifs: None,
            kind: Kind::Emoji,
        };
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        let picker = cx.new(|cx| EmojiPicker::new(client, rt, theme, offer, window, cx));
        window.focus(&picker.focus_handle(cx), cx);
        let events = cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
            if let EmojiEvent::Picked(emoji) = event {
                this.change(|draft| draft.emoji = Some(emoji.clone()), cx);
            }
            this.picker = None;
            window.focus(&this.emoji_button, cx);
            cx.notify();
        });
        self.picker = Some((picker, events));
        cx.notify();
    }

    // ---- a picture -----------------------------------------------------------------------

    /// Ask for a file, and show it.
    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.take_file(paths.into_iter().next(), cx));
        }));
    }

    fn dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.take_file(paths.paths().first().cloned(), cx);
    }

    fn paste_picture(&mut self, cx: &mut Context<Self>) {
        let pasted = cx.read_from_clipboard().map(|item| pasted_files(&item));
        match pasted.unwrap_or_default().into_iter().next() {
            Some(PastedFile::Path(path)) => self.take_file(Some(path), cx),
            Some(PastedFile::Image(image)) => {
                let bytes = crate::attachments::web_ready(&image).1.into_owned();
                self.take(cut(bytes, CutFor::ICON), cx);
            }
            None => {
                self.note = Some(Err("There's no picture to paste. Copy one first.".into()));
                cx.notify();
            }
        }
    }

    fn take_file(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(path) = path {
            self.take(cut_file(path, CutFor::ICON), cx);
        }
    }

    /// Show the picture `making` makes, once it's made.
    fn take(
        &mut self,
        making: impl Future<Output = Result<Cut, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.may.look || self.is_locked() || self.busy || self.cutting {
            return;
        }
        self.cutting = true;
        self.note = None;
        let job = self.rt.spawn(making);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let made = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.cutting = false;
                match made {
                    Ok(cut) => this.draft.picked(cut),
                    Err(why) => this.note = Some(Err(why)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- saving --------------------------------------------------------------------------

    fn is_locked(&self) -> bool {
        self.saved.loaded().is_some_and(|page| page.locked)
    }

    fn is_name_locked(&self) -> bool {
        self.saved.loaded().is_some_and(|page| page.name_locked)
    }

    /// What's changed and not saved, in words.
    fn unsaved(&self, cx: &App) -> Vec<&'static str> {
        let look = self.saved.loaded().is_some() && self.may.look && !self.is_locked();
        let mut changes = match look {
            true => self.draft.changes(),
            false => Vec::new(),
        };
        if self.renames(cx) {
            changes.push("the name");
        }
        changes
    }

    /// What's wrong with the letters, if they're what's shown.
    fn letters_problem(&self) -> Option<String> {
        let letters = (self.draft.letters.as_ref()).filter(|_| self.draft.shows == Shows::Letters);
        let wrong = letters.and_then(|letters| IconLetters::parse(letters).err());
        wrong.map(|e| errors::sentence(&e.to_string()))
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(look) = self.saved.loaded().map(|page| page.look.clone()) {
            self.start_from(&look, cx);
        }
        let name = self.saved_name.clone();
        self.name.update(cx, |i, cx| i.set_text(name, cx));
        self.note = None;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.cutting || self.unsaved(cx).is_empty() {
            return;
        }
        if let Some(why) = self.letters_problem() {
            self.note = Some(Err(why));
            return cx.notify();
        }
        let look = (self.saved.loaded())
            .filter(|_| self.may.look && !self.draft.changes().is_empty())
            .map(|page| (self.draft.clone(), page.version));
        let name = self.renames(cx).then(|| self.new_name(cx));
        let (client, ws) = (self.client.clone(), self.workspace);
        self.run(async move { save_all(&client, ws, look, name).await }, cx);
    }

    /// Make the look before this one the look again.
    fn put_back(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.saved.loaded().map(|page| page.version) else {
            return;
        };
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = async move {
            let done = client.put_look_back(ws, version).await;
            Went::with_look(&client, ws, version, done).await
        };
        self.run(job, cx);
    }

    /// Do `job`, one at a time, and show how it went.
    fn run(&mut self, job: impl Future<Output = Went> + Send + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.note = None;
        let job = self.rt.spawn(job);
        let whose = self.whose();
        cx.spawn(async move |this, cx| {
            let went = job.await.unwrap_or_else(|e| Went {
                failed: Some(e.to_string()),
                ..Went::default()
            });
            match this.upgrade() {
                Some(this) => this.update(cx, |this, cx| this.went(went, cx)),
                None => cx.update(|cx| left::saved_after_closing(whose, &went, cx)),
            }
        })
        .detach();
        cx.notify();
    }

    fn went(&mut self, went: Went, cx: &mut Context<Self>) {
        self.busy = false;
        if let Some(page) = went.page {
            match went.look_done {
                true => self.start_from(&page.look, cx),
                false => self.follow_look(&page.look, cx),
            }
            self.saved = Remote::Loaded(page);
        }
        if let Some(name) = went.name {
            self.name.update(cx, |i, cx| i.set_text(name.clone(), cx));
            self.saved_name = name;
        }
        self.note = Some(match went.failed {
            Some(why) => Err(why),
            None => Ok("Saved.".to_owned()),
        });
        cx.notify();
    }
}

/// What came of a save.
#[derive(Default)]
struct Went {
    /// The look now, if it was told.
    page: Option<LookPageDto>,
    /// The look asked for is that one.
    look_done: bool,
    /// The new name, if it has it.
    name: Option<String>,
    failed: Option<String>,
}

impl Went {
    /// What came of changing the look from `version`. When it failed the server is asked how
    /// it looks now: someone else may have changed it first, or it may be locked.
    async fn with_look(
        client: &ClientHandle,
        workspace: WorkspaceId,
        version: u32,
        done: Result<LookPageDto, ClientError>,
    ) -> Went {
        let failed = match done {
            Ok(page) => {
                return Went {
                    page: Some(page),
                    look_done: true,
                    ..Went::default()
                };
            }
            Err(e) => errors::user_message(&e, "the server"),
        };
        let page = client.look_page(workspace).await.ok();
        let changed = page.as_ref().filter(|p| p.version != version && !p.locked);
        let failed = changed.map_or(failed, |page| {
            let who = (page.changed_by.as_ref())
                .map_or("Someone", crate::blocking::shown_name)
                .to_owned();
            format!(
                "{who} changed the look while you did, so yours isn't saved. Save again to use \
                 yours."
            )
        });
        Went {
            page,
            failed: Some(failed),
            ..Went::default()
        }
    }
}

/// Send the look changed from a version of it, with its new picture first, then the name.
/// The name isn't tried after a look that failed.
async fn save_all(
    client: &ClientHandle,
    workspace: WorkspaceId,
    look: Option<(Draft, u32)>,
    name: Option<String>,
) -> Went {
    let mut went = Went::default();
    if let Some((draft, version)) = look {
        let done = async {
            let sent = match draft.to_send() {
                Some(cut) => {
                    let file = cut.file.clone();
                    Some((client.send_look_picture(workspace, LookPlace::Icon, file)).await?)
                }
                None => None,
            };
            client.set_look(workspace, draft.look(sent), version).await
        };
        went = Went::with_look(client, workspace, version, done.await).await;
        if went.failed.is_some() {
            return went;
        }
    }
    if let Some(name) = name {
        match client.rename_workspace(workspace, &name).await {
            Ok(()) => went.name = Some(name),
            Err(e) => went.failed = Some(errors::user_message(&e, "the server")),
        }
    }
    went
}
