//! The Sounds page (docs/plans/2026-12-22-soundboard.md), for those who keep a workspace's
//! soundboard: whether it's on, for whoever manages the workspace, and the sounds, to hear for
//! yourself, add, change and delete. Making one, and changing one, are pages inside it
//! ([`form`]). The server checks every step again.

use std::collections::HashMap;
use std::future::Future;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, SharedString,
    Subscription, Task, Window,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{Level, MAX_SOUNDS_PER_WORKSPACE, Power, SoundId, Standing, UserId, WorkspaceId};
use yapp_protocol::soundboard::SoundDto;

use self::form::{FormEvent, SoundForm, What};
use self::hearing::{Hearing, Hears};
use crate::confirm::{Ask, Confirmation, asks};
use crate::errors;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::keys_to::{self, KeysTo};

mod form;
mod form_view;
mod hearing;
mod part;
#[cfg(test)]
pub(super) mod tests;
mod view;

/// What the page asks of the panel around it.
pub(super) enum SoundsEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
    /// A page inside it opened.
    Opened,
    /// Leave that one, asking first if something would be lost.
    Back,
}

impl EventEmitter<SoundsEvent> for SoundsPage {}

impl Hears for SoundsPage {
    fn hearing(&mut self) -> &mut Hearing {
        &mut self.hearing
    }

    fn not_heard(&mut self, why: String) {
        self.notice = Some(Err(why));
    }
}

/// Where the keys can go on the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Add,
    /// The start of its row.
    Row(SoundId),
    Change(SoundId),
    Form,
}

/// The buttons in a sound's row the keys can go to.
struct RowKeys {
    play: FocusHandle,
    change: FocusHandle,
}

pub(super) struct SoundsPage {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    workspace_name: String,
    /// Where you stand here.
    me: Standing,
    /// Everyone here: what they're called, and where they stand.
    people: Option<HashMap<UserId, (String, Level)>>,
    sounds: Remote<Vec<SoundDto>>,
    /// The page inside this one: a sound that's being made or changed.
    form: Option<(Entity<SoundForm>, Subscription)>,
    hearing: Hearing,
    /// The outcome of the last action.
    notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    focus: FocusHandle,
    add_button: FocusHandle,
    rows: HashMap<SoundId, RowKeys>,
    keys_to: Option<KeysTo<Place>>,
    /// The sound you're deleting, and where the keys go after it.
    going: Option<(SoundId, Place)>,
    _tasks: Vec<Task<()>>,
}

impl SoundsPage {
    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        (workspace, workspace_name): (WorkspaceId, String),
        me: Standing,
        cx: &mut Context<Self>,
    ) -> Self {
        SoundsPage {
            theme,
            rt,
            client,
            workspace,
            workspace_name,
            me,
            people: None,
            sounds: Remote::Loading,
            form: None,
            hearing: Hearing::default(),
            notice: None,
            busy: false,
            reloads: 0,
            focus: cx.focus_handle(),
            add_button: cx.focus_handle().tab_stop(true),
            rows: HashMap::new(),
            keys_to: None,
            going: None,
            _tasks: Vec::new(),
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Some((form, _)) = &self.form {
            form.update(cx, |form, cx| form.set_theme(theme, cx));
        }
        cx.notify();
    }

    pub(super) fn set_standing(&mut self, me: Standing, cx: &mut Context<Self>) {
        self.me = me;
        let still = self
            .form
            .as_ref()
            .is_none_or(|(form, _)| match &form.read(cx).what {
                What::Add { .. } => self.may_add(),
                What::Change(sound) => self.may_change(sound),
            });
        if !still {
            self.close_form("You can't do that here any more.".into());
        }
        cx.notify();
    }

    pub(super) fn set_people(
        &mut self,
        people: HashMap<UserId, (String, Level)>,
        cx: &mut Context<Self>,
    ) {
        self.people = Some(people);
        cx.notify();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reloads += 1;
        let (this_reload, workspace) = (self.reloads, self.workspace);
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.sounds(workspace).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_reload == this.reloads {
                    match list {
                        Ok(Ok(sounds)) => this.arrived(sounds.to_vec(), cx),
                        Ok(Err(e)) => this.not_fetched(errors::user_message(&e, "the server")),
                        Err(e) => this.not_fetched(e.to_string()),
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn arrived(&mut self, sounds: Vec<SoundDto>, cx: &mut Context<Self>) {
        let there = |id: SoundId| sounds.iter().any(|s| s.id == id);
        // Taken down: gone at once, whatever you were doing with it.
        let before = self.sounds.loaded().into_iter().flatten();
        if before
            .into_iter()
            .any(|s| !there(s.id) && self.hearing.is_of(s.id))
        {
            self.hearing.stop();
        }
        let changing = self
            .form
            .as_ref()
            .and_then(|(form, _)| match &form.read(cx).what {
                What::Change(sound) => Some(sound.clone()),
                What::Add { .. } => None,
            });
        if let Some(sound) = changing.filter(|s| !there(s.id)) {
            self.close_form(format!("{} was deleted.", sound.name));
        }
        if let Some((going, _)) = self.going.filter(|(going, _)| !there(*going)) {
            self.went(going);
        }
        self.rows.retain(|id, _| there(*id));
        for sound in &sounds {
            self.rows.entry(sound.id).or_insert_with(|| RowKeys {
                play: cx.focus_handle().tab_stop(true),
                change: cx.focus_handle().tab_stop(true),
            });
        }
        self.sounds = Remote::Loaded(sounds);
    }

    /// The page inside closes by itself, and `why`.
    fn close_form(&mut self, why: String) {
        self.form = None;
        self.keys_to = Some(KeysTo::page().if_there());
        self.notice = Some(Err(why));
    }

    /// What's known stays: it may be only the connection.
    fn not_fetched(&mut self, why: String) {
        if self.sounds.loaded().is_none() {
            self.sounds = Remote::Failed(why);
        }
    }

    /// Off the screen: nothing goes on being heard.
    pub(super) fn left(&mut self, cx: &mut Context<Self>) {
        self.hearing.stop();
        self.notice = None;
        self.keys_to = None;
        if let Some((form, _)) = &self.form {
            form.update(cx, |form, cx| {
                form.hearing.stop();
                cx.notify();
            });
        }
        cx.notify();
    }

    // ---- what you may do -----------------------------------------------------------------

    fn may_switch(&self) -> bool {
        self.me.may(Power::ManageSettings)
    }

    fn may_add(&self) -> bool {
        self.me.may(Power::ManageEmoji)
    }

    /// Yours and those of people below you, or all of them if you manage the workspace.
    fn may_change(&self, sound: &SoundDto) -> bool {
        let maker = sound.created_by;
        let mine = maker == Some(self.client.user_id());
        let yours = || match (maker, &self.people) {
            // Until it's known who is here, only yours are.
            (Some(_), None) => mine,
            (maker, people) => {
                let here = people.as_ref().zip(maker);
                let level = here.and_then(|(people, maker)| people.get(&maker));
                super::may_undo(self.me, mine, level.map(|(_, level)| *level))
            }
        };
        self.may_switch() || self.may_add() && yours()
    }

    fn is_full(&self) -> bool {
        (self.sounds.loaded()).is_some_and(|sounds| sounds.len() >= MAX_SOUNDS_PER_WORKSPACE)
    }

    /// What whoever added `sound` is called, once it's known who is here.
    fn added_by(&self, sound: &SoundDto) -> Option<&str> {
        let people = self.people.as_ref()?;
        let maker = sound.created_by.and_then(|maker| people.get(&maker));
        Some(maker.map_or("someone who left", |(name, _)| name))
    }

    // ---- the pages inside ----------------------------------------------------------------

    pub(super) fn inner_page(&self, cx: &gpui::App) -> Option<SharedString> {
        let (form, _) = self.form.as_ref()?;
        Some(form.read(cx).title())
    }

    /// What leaving the page inside would lose, as a question, and what staying is called.
    pub(super) fn loses(&self, cx: &gpui::App) -> Option<(Ask, &'static str)> {
        let (form, _) = self.form.as_ref()?;
        let form = form.read(cx);
        let ask = match &form.what {
            What::Add { .. } => asks::discard_sound(),
            What::Change(sound) => asks::discard_sound_changes(sound.name.as_str()),
        };
        form.is_begun(cx).then_some((ask, "Keep it"))
    }

    /// Whether to leave is being asked: nothing is sent behind the question.
    pub(super) fn asked_to_leave(&mut self, cx: &mut Context<Self>) {
        if let Some((form, _)) = &self.form {
            form.update(cx, |form, cx| form.asked_to_leave(cx));
        }
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some((form, _)) = self.form.take() else {
            return;
        };
        self.keys_to = Some(KeysTo::place(match &form.read(cx).what {
            What::Add { .. } => Place::Add,
            What::Change(sound) => Place::Change(sound.id),
        }));
        cx.notify();
    }

    /// Make a sound, if you may add one and there's room. One that's being made stays.
    pub(super) fn add(&mut self, cx: &mut Context<Self>) {
        if self.may_add() && !self.is_full() && self.loses(cx).is_none() {
            let what = What::Add {
                workspace: self.workspace,
                file: Default::default(),
                may_share: false,
            };
            self.open(what, cx);
        }
    }

    fn change(&mut self, sound: SoundDto, cx: &mut Context<Self>) {
        self.open(What::Change(sound), cx);
    }

    fn open(&mut self, what: What, cx: &mut Context<Self>) {
        self.hearing.stop();
        self.notice = None;
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let form = cx.new(|cx| SoundForm::new(rt, client, theme, what, cx));
        let sub = cx.subscribe(&form, |this, _, event, cx| this.form_done(event, cx));
        self.form = Some((form, sub));
        self.keys_to = Some(KeysTo::place(Place::Form));
        cx.emit(SoundsEvent::Opened);
        cx.notify();
    }

    fn form_done(&mut self, event: &FormEvent, cx: &mut Context<Self>) {
        if matches!(event, FormEvent::Left) {
            return cx.emit(SoundsEvent::Back);
        }
        self.go_back(cx);
        let said = match event {
            FormEvent::Left => return,
            FormEvent::Changed(sound) => format!("{} is saved.", sound.name),
            FormEvent::Added(sound) if self.client.soundboard_is_on(self.workspace) => {
                format!("{} is added.", sound.name)
            }
            FormEvent::Added(sound) => {
                format!("{} is added. Sounds are off here for now.", sound.name)
            }
        };
        self.notice = Some(Ok(said));
        self.reload(cx);
    }

    /// The keys to where they belong since the page changed.
    fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.keys_to.take() else {
            return;
        };
        let form = self.form.as_ref().map(|(form, _)| form.focus_handle(cx));
        let find = |place| match place {
            Place::Add => (!self.is_full()).then(|| self.add_button.clone()),
            Place::Row(sound) => self.rows.get(&sound).map(|keys| keys.play.clone()),
            Place::Change(sound) => self.rows.get(&sound).map(|keys| keys.change.clone()),
            Place::Form => form,
        };
        keys_to::hand(to, &self.focus, find, window, cx);
    }

    // ---- doing something -----------------------------------------------------------------

    /// Do `job`, one at a time, and `then` once it went well.
    fn act(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        then: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.notice = None;
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => then(this),
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                this.reload(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Turn the soundboard on or off for everyone here.
    fn switch(&mut self, cx: &mut Context<Self>) {
        let (client, workspace) = (self.client.clone(), self.workspace);
        let on = !client.soundboard_is_on(workspace);
        self.act(
            async move { client.set_soundboard(workspace, on).await },
            |_| {},
            cx,
        );
    }

    /// Hear `sound` for yourself, or stop.
    fn hear(&mut self, sound: &SoundDto, cx: &mut Context<Self>) {
        if self.hearing.is_of(sound.id) {
            self.hearing.stop();
            return cx.notify();
        }
        self.notice = None;
        let (client, id) = (self.client.clone(), sound.id);
        let file = async move {
            let file = client.sound_file(id).await;
            file.map_err(|e| errors::user_message(&e, "the server"))
        };
        self.hearing
            .start(Some(id), (&self.rt, &self.client), file, cx);
    }

    fn ask_to_delete(&mut self, sound: SoundDto, cx: &mut Context<Self>) {
        let ask = asks::delete_sound(sound.name.as_str(), &self.workspace_name);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            if this.hearing.is_of(sound.id) {
                this.hearing.stop();
            }
            let (client, removed) = (this.client.clone(), sound.clone());
            this.going = Some((sound.id, this.after(sound.id)));
            let sound = sound.clone();
            this.act(
                async move { client.remove_sound(&removed).await },
                move |this| {
                    this.went(sound.id);
                    this.notice = Some(Ok(format!("{} is deleted.", sound.name)));
                },
                cx,
            );
        });
        cx.emit(SoundsEvent::Confirm(confirmation));
    }

    /// Where the keys go once `sound` is gone: to the one after it, or to adding one.
    fn after(&self, sound: SoundId) -> Place {
        let mut from = (self.sounds.loaded().into_iter().flatten()).skip_while(|s| s.id != sound);
        from.nth(1).map_or(Place::Add, |next| Place::Row(next.id))
    }

    /// `sound` is gone: said by the server's answer or by the list, whichever is first. The keys
    /// go on from there.
    fn went(&mut self, sound: SoundId) {
        if let Some((_, next)) = self.going.take_if(|(going, _)| *going == sound) {
            self.keys_to = Some(KeysTo::place(next).if_there());
        }
    }
}
