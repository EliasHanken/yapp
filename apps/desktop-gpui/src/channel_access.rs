//! Who can see and use a channel (`channel.access.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 7), for those who manage channels:
//! a page of Edit channel, in the look of the Roles page. Which roles see it and what only
//! some may do waits for Save; people are added to a private channel one at a time, at once.
//!
//! What's changed is kept in [`draft`], how it all looks in `view`, and what everyone in the
//! channel is told of it in [`words`].

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, ScrollHandle,
    Subscription, Task, Window,
};
use yapp_client_core::{AccountKey, ClientError, ClientHandle, role_rules};
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, Level, RoleId, UserId, WorkspaceId};
use yapp_protocol::channel_access::ChannelAccessResponse;
use yapp_protocol::http::{MemberDto, UserDto};
use yapp_protocol::roles::{BuiltInRole, RoleDto};

use crate::errors;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, TextInput};
use crate::theme::Theme;

mod draft;
#[cfg(test)]
mod tests;
mod view;
pub(crate) mod words;

use draft::Draft;
pub(crate) use view::role_chip;

/// The channel the page is about.
#[derive(Clone)]
pub(crate) struct AccessTarget {
    pub workspace: WorkspaceId,
    pub channel: ChannelId,
    pub name: String,
    pub medium: ChannelMedium,
}

pub(crate) enum AccessEvent {
    /// Back to Edit channel.
    Back,
    Close,
}

impl EventEmitter<AccessEvent> for AccessPage {}

/// What was chosen on pages that closed before it was saved, by whose account and which channel,
/// for this run of the app.
#[derive(Default)]
struct Unsaved(HashMap<(AccountKey, ChannelId), Chosen>);

impl Global for Unsaved {}

/// What's chosen and not saved, and the version of the channel's access it was chosen on.
#[derive(Clone)]
struct Chosen {
    draft: Draft,
    on: i32,
}

/// What the server says, fetched together.
struct Here {
    access: ChannelAccessResponse,
    roles: Vec<RoleDto>,
    /// Everyone in the workspace, apps' bots aside: those are let in by their app.
    people: Vec<MemberDto>,
}

pub(crate) struct AccessPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    target: AccessTarget,
    here: Remote<Rc<Here>>,
    /// What's chosen and not saved. Closing the page keeps it ([`Unsaved`]).
    draft: Option<Chosen>,
    /// The voice room's own cards are shown.
    voice_unfolded: bool,
    add: Entity<TextInput>,
    /// What came of the last thing asked for.
    notice: Option<Result<String, String>>,
    saving: bool,
    /// Those being added or taken out.
    moving: Vec<UserId>,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    /// How far the cards are scrolled.
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl AccessPage {
    /// The page for `target`. Nothing is fetched until [`Self::reload`].
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        target: AccessTarget,
        cx: &mut Context<Self>,
    ) -> Self {
        let add = cx.new(|cx| {
            let mut input = TextInput::new("Add someone…", input_colors(&theme), cx);
            input.set_label("Add someone, by name", cx);
            input
        });
        let whose = (client.account_key(), target.channel);
        let subs = vec![
            cx.subscribe(&add, |_, _, _: &Changed, cx| cx.notify()),
            // Escape drops what's typed first, then closes the dialog.
            cx.subscribe(&add, |_, add, _: &Cancel, cx| {
                match add.read(cx).text().is_empty() {
                    true => cx.emit(AccessEvent::Close),
                    false => add.update(cx, |field, cx| field.set_text("", cx)),
                }
            }),
            cx.on_release(move |this: &mut Self, cx| {
                if let Some(draft) = this.draft.take() {
                    cx.default_global::<Unsaved>().0.insert(whose, draft);
                }
            }),
        ];
        let draft = cx.default_global::<Unsaved>().0.remove(&whose);
        AccessPage {
            theme,
            rt,
            client,
            target,
            here: Remote::Loading,
            draft,
            voice_unfolded: false,
            add,
            notice: None,
            saving: false,
            moving: Vec::new(),
            reloads: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reloads += 1;
        let this_reload = self.reloads;
        let (client, target) = (self.client.clone(), self.target.clone());
        let job = self.rt.spawn(async move {
            Ok::<_, ClientError>(Here {
                access: client.channel_access(target.channel).await?,
                roles: client.roles(target.workspace).await?,
                people: client.members(target.workspace).await?,
            })
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_reload == this.reloads {
                    match Remote::from_result(result) {
                        Remote::Loaded(here) => this.arrived(here),
                        // What's on the page stays, and says that it may be old.
                        Remote::Failed(why) if this.here.loaded().is_some() => {
                            this.notice.get_or_insert(Err(why));
                        }
                        Remote::Failed(why) => this.here = Remote::Failed(why),
                        Remote::Loading => {}
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn arrived(&mut self, mut here: Here) {
        here.people.retain(|m| !m.user.bot);
        // Changed meanwhile: yours was chosen on what no longer holds. Unless that was yours,
        // saved as the page closed.
        let is_old = |yours: &mut Chosen| yours.on != here.access.version;
        if let Some(old) = self.draft.take_if(is_old)
            && !old.draft.is_saved_in(&here.access)
        {
            let says = "Someone else changed this meanwhile. Here's how it is now.";
            self.notice = Some(Err(says.into()));
        }
        let now = self.chosen(&here);
        self.voice_unfolded |= draft::VOICE.iter().any(|u| now.limit(*u).is_some());
        self.here = Remote::Loaded(Rc::new(here));
    }

    /// What's chosen, saved or not.
    fn chosen(&self, here: &Here) -> Draft {
        match &self.draft {
            Some(chosen) => chosen.draft.clone(),
            None => Draft::of(&here.access),
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        let Some(here) = self.here.loaded().filter(|_| !self.saving).cloned() else {
            return;
        };
        let mut chosen = self.chosen(&here);
        change(&mut chosen);
        self.draft = (chosen != Draft::of(&here.access)).then_some(Chosen {
            draft: chosen,
            on: here.access.version,
        });
        self.notice = None;
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            (self.draft, self.notice) = (None, None);
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(here), Some(draft)) = (self.here.loaded(), &self.draft) else {
            return;
        };
        if self.saving {
            return;
        }
        let request = draft.draft.request(here.access.version);
        let (client, channel) = (self.client.clone(), self.target.channel);
        self.saving = true;
        self.notice = None;
        self.act(
            async move { client.set_channel_access(channel, &request).await },
            |this, result| {
                this.saving = false;
                if let Ok(now) = &result {
                    this.draft = None;
                    if let Remote::Loaded(here) = &this.here {
                        this.here = Remote::Loaded(Rc::new(Here {
                            access: now.clone(),
                            roles: here.roles.clone(),
                            people: here.people.clone(),
                        }));
                    }
                }
                result.map(|_| Some("Saved. It counts from now on.".to_owned()))
            },
            cx,
        );
    }

    /// Whether people are added and taken out at once: it's a private channel already, and
    /// isn't being opened.
    fn is_closed(here: &Here) -> bool {
        !here.access.everyone
    }

    /// Add someone by name: at once to a private channel, with Save to one being closed.
    fn add(&mut self, person: UserId, cx: &mut Context<Self>) {
        let Some(here) = self.here.loaded().cloned() else {
            return;
        };
        self.add.update(cx, |i, cx| i.set_text("", cx));
        match Self::is_closed(&here) {
            true => self.move_someone(person, true, cx),
            false => self.change(|d| d.add.push(person), cx),
        }
    }

    fn take_out(&mut self, person: UserId, cx: &mut Context<Self>) {
        let Some(here) = self.here.loaded().cloned() else {
            return;
        };
        match Self::is_closed(&here) {
            true => self.move_someone(person, false, cx),
            false => self.change(|d| d.add.retain(|p| *p != person), cx),
        }
    }

    fn move_someone(&mut self, person: UserId, into: bool, cx: &mut Context<Self>) {
        if self.moving.contains(&person) {
            return;
        }
        self.moving.push(person);
        self.notice = None;
        let (client, channel) = (self.client.clone(), self.target.channel);
        self.act(
            async move {
                match into {
                    true => client.add_channel_member(channel, person).await,
                    false => client.remove_channel_member(channel, person).await,
                }
            },
            move |this, result| {
                this.moving.retain(|p| *p != person);
                result.map(|()| None)
            },
            cx,
        );
    }

    /// Have the server do `job`; `done` says what to tell of it. Then what holds is fetched
    /// again.
    fn act<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, ClientError>) -> Result<Option<String>, ClientError>
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(result) => result,
                Err(e) => Err(ClientError::Server(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                match done(this, result) {
                    Ok(None) => {}
                    Ok(Some(said)) => this.notice = Some(Ok(said)),
                    Err(e) => {
                        let why = errors::user_message(&e, "the server");
                        this.notice = Some(Err(errors::sentence(&why)));
                    }
                }
                this.reload(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- what follows from it ----------------------------------------------------------

    /// The roles that may be listed for `what` (`None`: for seeing it). Everyone's own would
    /// be no limit, and admins pass every limit anyway: their role is offered only for
    /// seeing, or where another app listed it.
    fn offered<'a>(
        here: &'a Here,
        chosen: &[RoleId],
        what: Option<ChannelUse>,
    ) -> Vec<&'a RoleDto> {
        let may = |r: &&RoleDto| match r.built_in {
            Some(BuiltInRole::Everyone | BuiltInRole::Unknown) => false,
            Some(BuiltInRole::Admin) => what.is_none() || chosen.contains(&r.id),
            _ => true,
        };
        here.roles.iter().filter(may).collect()
    }

    /// The people in by name, as chosen.
    fn by_name(here: &Here, chosen: &Draft) -> Vec<UserDto> {
        let added = |id: &UserId| here.people.iter().find(|m| m.user.id == *id);
        let added = chosen.add.iter().filter_map(added).map(|m| m.user.clone());
        here.access.people.iter().cloned().chain(added).collect()
    }

    /// Whom closing the channel as chosen takes it from.
    fn losing(&self, here: &Here, chosen: &Draft) -> usize {
        if chosen.everyone || !here.access.everyone {
            return 0;
        }
        let me = self.client.user_id();
        let listed: Vec<&RoleDto> = (here.roles.iter())
            .filter(|r| chosen.roles.contains(&r.id))
            .collect();
        let stays = |m: &MemberDto| {
            m.user.id == me
                || chosen.add.contains(&m.user.id)
                || listed.iter().any(|r| lets_in(r, m))
        };
        here.people.iter().filter(|m| !stays(m)).count()
    }

    /// The save bar goes with the button that was pressed: the keys stay on the page.
    fn keep_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }
}

/// Whether `role`, listed on a channel, lets `member` in. Whoever stands above a moderator
/// counts as one there, though the list of members names only their own role.
fn lets_in(role: &RoleDto, member: &MemberDto) -> bool {
    let stands = |at: Level| member.role.level().is_at_least(at);
    match role.built_in {
        Some(BuiltInRole::Moderator) => stands(Level::Staff),
        Some(BuiltInRole::Admin) => stands(Level::Admin),
        _ => role_rules::holds(member, role),
    }
}

impl Focusable for AccessPage {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}
