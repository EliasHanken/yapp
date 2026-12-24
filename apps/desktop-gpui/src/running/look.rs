//! The Look page: a workspace's icon, colour and name, with how it will look drawn on top.
//! Nothing changes for anyone else until Save, but for putting the look before this one
//! back, which can be put back itself. Who has the switch for the look and who may give the
//! workspace a new name can be different people: each has their part.

mod draft;
mod left;
mod view;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    PathPromptOptions, Pixels, RenderImage, Subscription, Task, Window, actions,
};
use yapp_client_core::{ClientError, ClientHandle, LookPlace};
use yapp_domain::{
    IconLetters, IconShape, Power, ProfileColour, Standing, UserId, WorkspaceId, WorkspaceName,
};
use yapp_protocol::look::{LookDto, LookPageDto};

use crate::avatar::{Cut, CutFor, LookBanners, ProfileImages, cut_file, cut_pasted};
use crate::emoji_picker::{EmojiEvent, EmojiPicker, Kind, Offer};
use crate::errors;
use crate::remote::Remote;
use crate::text_input::{Changed, PastedFile, TextInput, pasted_files};
use crate::theme::Theme;
use draft::{Draft, Sent, Shows, Under};
use left::{Left, NewName, Whose};

actions!(look_page, [PastePicture]);

/// Around the page: what's pasted while none of its boxes has the keys is a picture.
pub(crate) const KEY_CONTEXT: &str = "Look";

/// What it says to a second picture while the first is being made ready.
const STILL_AT_IT: &str =
    "The picture before this one isn't ready yet. Add this one again in a moment.";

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

/// What's in the two boxes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Boxes {
    letters: String,
    name: String,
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
    /// Someone else gave it another name while a new one was typed here.
    name_changed_too: bool,
    draft: Draft,
    letters: Entity<TextInput>,
    name: Entity<TextInput>,
    /// What was last seen in those. The page fills them in too, which isn't typing.
    seen: Boxes,
    /// Open while an emoji is being picked.
    picker: Option<(Entity<EmojiPicker>, Subscription)>,
    images: ProfileImages,
    /// The banner on the server, for the drawing.
    banners: LookBanners,
    /// The picked pictures as of the last drawing.
    tried: Vec<Arc<RenderImage>>,
    /// Where the picked picture goes that's being made ready.
    cutting: Option<LookPlace>,
    busy: bool,
    /// How the last thing done here went.
    note: Option<Result<String, String>>,
    tz: jiff::tz::TimeZone,
    focus: FocusHandle,
    /// The button that opens the emoji, which gets the keys back.
    emoji_button: FocusHandle,
    picture_button: FocusHandle,
    /// It was opened to add a picture, with the keys there. It can show that once it knows
    /// how the workspace looks.
    adds_picture: Option<FocusHandle>,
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
            this.unsaved_now(cx).keep(this.whose(), cx);
            this.banners.let_go(cx);
            this.give_back(Vec::new(), cx);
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
            seen: Boxes {
                name: name.clone(),
                ..Boxes::default()
            },
            saved_name: name,
            name_changed_too: false,
            draft: Draft::default(),
            letters,
            name: name_input,
            picker: None,
            images: ProfileImages::default(),
            banners: LookBanners::default(),
            tried: Vec::new(),
            cutting: None,
            busy: false,
            note: None,
            tz: jiff::tz::TimeZone::system(),
            focus: cx.focus_handle(),
            emoji_button: cx.focus_handle().tab_stop(true),
            picture_button: cx.focus_handle().tab_stop(true),
            adds_picture: None,
            drawing_height: Rc::default(),
            _tasks: Vec::new(),
        }
    }

    fn whose(&self) -> Whose {
        (self.client.user_id(), self.workspace)
    }

    /// Go on with what wasn't saved when the page last closed.
    fn take_up(&mut self, cx: &mut Context<Self>) {
        let whose = self.whose();
        let Some(left) = Left::take(whose, cx) else {
            return;
        };
        self.draft = left.draft;
        if let Some(page) = self.saved.loaded() {
            self.draft.follow(page, whose.0);
        }
        self.show_letters(cx);
        if let Some(name) = left.name {
            self.name_changed_too = name.changed_too || name.instead_of != self.saved_name;
            self.show_name(name.typed, cx);
        }
        // The save it closed on isn't done yet: it tells this one how it went.
        self.busy = left.saving;
        if self.busy {
            left::wait(whose, cx.weak_entity(), cx);
        }
        cx.notify();
    }

    /// What isn't saved.
    fn unsaved_now(&self, cx: &App) -> Left {
        Left {
            draft: self.draft.clone(),
            name: self.renames(cx).then(|| NewName {
                typed: self.new_name(cx),
                instead_of: self.saved_name.clone(),
                changed_too: self.name_changed_too,
            }),
            saving: self.busy,
        }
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
        let changed = std::mem::replace(&mut self.may, may) != may;
        if (changed || self.is_stale()) && !self.busy {
            self.reload(cx);
        }
        self.follow_name(name, cx);
        // Who can't change the look sees the one it has.
        cx.notify();
    }

    /// The workspace list says it looks different from what this page was told, or this page
    /// couldn't be told.
    fn is_stale(&self) -> bool {
        match &self.saved {
            Remote::Loaded(page) => page.look != self.client.look(self.workspace),
            Remote::Failed(_) => true,
            Remote::Loading => false,
        }
    }

    fn follow_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if name == self.saved_name || self.busy {
            return;
        }
        let untouched = !self.renames(cx);
        self.saved_name = name.to_owned();
        self.name_changed_too = !untouched;
        if untouched {
            self.show_name(name.to_owned(), cx);
        }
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

    /// The server says it looks like `page`: what isn't changed here follows. An answer that
    /// was overtaken by a newer one says nothing.
    fn told(&mut self, page: LookPageDto, cx: &mut Context<Self>) {
        let held = self
            .saved
            .loaded()
            .filter(|held| held.version > page.version);
        let page = held.cloned().unwrap_or(page);
        let letters = self.draft.letters.clone();
        self.draft.follow(&page, self.client.user_id());
        if self.draft.letters != letters {
            self.show_letters(cx);
        }
        self.saved = Remote::Loaded(page);
        cx.notify();
    }

    /// Have the box say the letters the icon has.
    fn show_letters(&mut self, cx: &mut Context<Self>) {
        let letters = self.draft.letters.clone().unwrap_or_default();
        self.seen.letters.clone_from(&letters);
        self.letters.update(cx, |i, cx| i.set_text(letters, cx));
    }

    /// Have the box say it's called `name`.
    fn show_name(&mut self, name: String, cx: &mut Context<Self>) {
        self.seen.name.clone_from(&name);
        self.name.update(cx, |i, cx| i.set_text(name, cx));
    }

    fn new_name(&self, cx: &App) -> String {
        self.name.read(cx).text().trim().to_owned()
    }

    fn renames(&self, cx: &App) -> bool {
        self.may.name && !self.is_name_locked() && self.new_name(cx) != self.saved_name
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let now = Boxes {
            letters: self.letters.read(cx).text().to_owned(),
            name: self.name.read(cx).text().to_owned(),
        };
        if now == self.seen {
            return;
        }
        self.draft.type_letters(&now.letters);
        self.seen = now;
        self.note = None;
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

    fn put_under(&mut self, under: Under, cx: &mut Context<Self>) {
        self.change(|draft| draft.under = under, cx);
    }

    /// Someone came to add a picture: show where, with the keys on the button.
    pub(super) fn add_picture(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.adds_picture = window.focused(cx);
        cx.notify();
    }

    /// While drawing: do that, now that there's a look to change. What isn't saved yet stays
    /// in sight, and keys that went elsewhere meanwhile stay there.
    fn show_where_to_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved.loaded().is_none() {
            return;
        }
        let Some(keys) = self.adds_picture.take() else {
            return;
        };
        if !self.changes_look() || !self.draft.changes().is_empty() {
            return;
        }
        self.draft.shows = Shows::Picture;
        if keys.is_focused(window) {
            window.focus(&self.picture_button, cx);
        }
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

    /// Ask for a file, and show it at `place`.
    fn choose_picture(&mut self, place: LookPlace, cx: &mut Context<Self>) {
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
            let _ = this.update(cx, |this, cx| {
                this.take_file(place, paths.into_iter().next(), cx)
            });
        }));
    }

    fn dropped(&mut self, place: LookPlace, paths: &ExternalPaths, cx: &mut Context<Self>) {
        self.take_file(place, paths.paths().first().cloned(), cx);
    }

    fn paste_picture(&mut self, place: LookPlace, cx: &mut Context<Self>) {
        let pasted = cx.read_from_clipboard().map(|item| pasted_files(&item));
        match pasted.unwrap_or_default().into_iter().next() {
            Some(PastedFile::Path(path)) => self.take_file(place, Some(path), cx),
            Some(PastedFile::Image(image)) => {
                self.take(place, cut_pasted(image, size_at(place)), cx);
            }
            None => {
                self.note = Some(Err("There's no picture to paste. Copy one first.".into()));
                cx.notify();
            }
        }
    }

    fn take_file(&mut self, place: LookPlace, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(path) = path {
            self.take(place, cut_file(path, size_at(place)), cx);
        }
    }

    /// Show the picture `making` makes at `place`, once it's made.
    fn take(
        &mut self,
        place: LookPlace,
        making: impl Future<Output = Result<Cut, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.may.look || self.is_locked() || self.busy {
            return;
        }
        if self.cutting.is_some() {
            self.note = Some(Err(STILL_AT_IT.into()));
            return cx.notify();
        }
        self.cutting = Some(place);
        self.note = None;
        let job = self.rt.spawn(making);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let made = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.cutting = None;
                this.note = None;
                match (made, place) {
                    (Ok(cut), LookPlace::Icon) => this.draft.picked(cut),
                    (Ok(cut), LookPlace::Banner) => this.draft.picked_banner(cut),
                    (Err(why), _) => this.note = Some(Err(why)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Only the pictures in `now` are tried out from here on: the others are given back to
    /// GPUI, or the GPU keeps its copies.
    fn give_back(&mut self, now: Vec<Arc<RenderImage>>, cx: &mut App) {
        for old in std::mem::replace(&mut self.tried, now) {
            if !self.tried.contains(&old) {
                cx.drop_image(old, None);
            }
        }
    }

    // ---- saving --------------------------------------------------------------------------

    fn is_locked(&self) -> bool {
        self.saved.loaded().is_some_and(|page| page.locked)
    }

    fn is_name_locked(&self) -> bool {
        self.saved.loaded().is_some_and(|page| page.name_locked)
    }

    /// The look can be changed here now.
    fn changes_look(&self) -> bool {
        self.saved.loaded().is_some() && self.may.look && !self.is_locked()
    }

    /// The look to draw: as it's being changed, or as it is where that can't be.
    fn shown(&self) -> Cow<'_, Draft> {
        match self.changes_look() {
            true => Cow::Borrowed(&self.draft),
            false => Cow::Owned(Draft::of(&self.client.look(self.workspace))),
        }
    }

    /// What's changed and not saved, in words.
    fn unsaved(&self, cx: &App) -> Vec<&'static str> {
        let mut changes = match self.changes_look() {
            true => self.draft.changes(),
            false => Vec::new(),
        };
        if self.renames(cx) {
            changes.push("the name");
        }
        changes
    }

    /// What was changed meanwhile, elsewhere, of what's changed here: a save undoes that.
    fn changed_too(&self, cx: &App) -> Option<String> {
        let mut said = match self.changes_look() {
            true => self.draft.changed_too(),
            false => Vec::new(),
        };
        if self.name_changed_too && self.renames(cx) {
            let name = &self.saved_name;
            said.push(format!("Someone changed the name too, to {name}."));
        }
        (!said.is_empty()).then(|| format!("{} Saving uses yours.", said.join(" ")))
    }

    /// What's wrong with the letters, if they're what's shown.
    fn letters_problem(&self) -> Option<String> {
        let shown = self.changes_look() && self.draft.shows == Shows::Letters;
        let letters = self.draft.letters.as_ref().filter(|_| shown);
        let wrong = letters.and_then(|letters| IconLetters::parse(letters).err());
        wrong.map(|e| errors::sentence(&e.to_string()))
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(page) = self.saved.loaded() {
            self.draft = Draft::at(page);
            self.picker = None;
            self.show_letters(cx);
        }
        self.name_changed_too = false;
        self.show_name(self.saved_name.clone(), cx);
        self.note = None;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.cutting.is_some() || self.unsaved(cx).is_empty() {
            return;
        }
        // Both are looked at first, so it's all saved or nothing is.
        let name = (self.renames(cx)).then(|| WorkspaceName::parse(&self.new_name(cx)));
        let (name, name_problem) = match name.transpose() {
            Ok(name) => (name, None),
            Err(e) => (None, Some(errors::sentence(&e.to_string()))),
        };
        if let Some(why) = self.letters_problem().or(name_problem) {
            self.note = Some(Err(why));
            return cx.notify();
        }
        let look = (self.saved.loaded())
            .filter(|_| self.changes_look() && !self.draft.changes().is_empty())
            .map(|page| (self.draft.clone(), page.version));
        let name = name.map(|name| name.as_str().to_owned());
        let (client, ws) = (self.client.clone(), self.workspace);
        self.run(async move { save_all(&client, ws, look, name).await }, cx);
    }

    /// Make the look before this one the look again.
    fn put_back(&mut self, cx: &mut Context<Self>) {
        let page = self.saved.loaded();
        let Some((version, last)) = page.and_then(|p| Some((p.version, p.last.clone()?))) else {
            return;
        };
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = async move {
            let done = client.put_look_back(ws, version).await;
            Went::with_look(&client, ws, version, Some(&last.look), done).await
        };
        self.run(job, cx);
    }

    /// Do `job`, one at a time, and show how it went.
    fn run(&mut self, job: impl Future<Output = Went> + Send + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let sent = self.unsaved_now(cx);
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
                Some(this) => this.update(cx, |this, cx| this.went(went, &sent, cx)),
                None => cx.update(|cx| left::saved_after_closing(whose, went, &sent, cx)),
            }
        })
        .detach();
        cx.notify();
    }

    /// What was `sent` came to its end. What's typed since then stays.
    fn went(&mut self, went: Went, sent: &Left, cx: &mut Context<Self>) {
        self.busy = false;
        if let Some(page) = went.page {
            if went.look_done {
                self.picker = None;
                self.draft.saved(&sent.draft, &page);
                self.show_letters(cx);
            }
            self.told(page, cx);
        }
        if let Some(name) = went.name {
            let typed = self.new_name(cx);
            if sent.name.as_ref().is_some_and(|sent| sent.typed == typed) {
                self.show_name(name.clone(), cx);
            }
            self.saved_name = name;
            self.name_changed_too = false;
        }
        if self.is_stale() {
            self.reload(cx);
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
    /// What came of changing the look from `version` to `asked` (`None` if it didn't come to
    /// asking). When it failed the server is asked how it looks now.
    async fn with_look(
        client: &ClientHandle,
        workspace: WorkspaceId,
        version: u32,
        asked: Option<&LookDto>,
        done: Result<LookPageDto, ClientError>,
    ) -> Went {
        let why = match done {
            Ok(page) => return Went::done(page),
            Err(e) => errors::user_message(&e, "the server"),
        };
        let now = client.look_page(workspace).await.ok();
        Went::refused(why, now, (version, asked), client.user_id())
    }

    fn done(page: LookPageDto) -> Went {
        Went {
            page: Some(page),
            look_done: true,
            ..Went::default()
        }
    }

    /// `asked`, changed from `version`, failed for `why`, and it looks like `now`. Someone
    /// else may have changed it first, or it may be locked. If it looks like what was asked
    /// for, only the answer got lost.
    fn refused(
        why: String,
        now: Option<LookPageDto>,
        (version, asked): (u32, Option<&LookDto>),
        you: UserId,
    ) -> Went {
        let changed = |page: &LookPageDto| page.version != version && !page.locked;
        let failed = match now {
            Some(page) if changed(&page) && asked == Some(&page.look) => return Went::done(page),
            Some(ref page) if changed(page) => match &page.changed_by {
                Some(who) if who.id == you => "You changed the look somewhere else meanwhile, so \
                     this isn't saved. Save again to use this one."
                    .to_owned(),
                who => format!(
                    "{} changed the look while you did, so yours isn't saved. Save again to use \
                     yours.",
                    who.as_ref().map_or("Someone", crate::blocking::shown_name)
                ),
            },
            _ => why,
        };
        Went {
            page: now,
            failed: Some(failed),
            ..Went::default()
        }
    }
}

/// How big a picture at `place` is.
fn size_at(place: LookPlace) -> CutFor {
    match place {
        LookPlace::Icon => CutFor::ICON,
        LookPlace::Banner => CutFor::BANNER,
    }
}

/// Send the look changed from a version of it, with its new pictures first, then the name.
/// The name isn't tried after a look that failed.
async fn save_all(
    client: &ClientHandle,
    workspace: WorkspaceId,
    look: Option<(Draft, u32)>,
    name: Option<String>,
) -> Went {
    let mut went = Went::default();
    if let Some((draft, version)) = look {
        let look = async {
            let send = async |place, cut: Option<&Cut>| match cut {
                Some(cut) => {
                    let sent = client.send_look_picture(workspace, place, cut.file.clone());
                    sent.await.map(Some)
                }
                None => Ok(None),
            };
            let sent = Sent {
                icon: send(LookPlace::Icon, draft.to_send()).await?,
                banner: send(LookPlace::Banner, draft.banner_to_send()).await?,
            };
            Ok::<_, ClientError>(draft.look(sent))
        };
        let (asked, done) = match look.await {
            Ok(look) => {
                let done = client.set_look(workspace, look.clone(), version).await;
                (Some(look), done)
            }
            Err(e) => (None, Err(e)),
        };
        went = Went::with_look(client, workspace, version, asked.as_ref(), done).await;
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
