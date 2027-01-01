//! The Roles page (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md), for those
//! who manage them: the roles of the workspace, and one of them open, with its
//! name and look, what it turns on in five cards that fold, a preview of the menu it gives,
//! and who has it. What a role is and does waits for Save; giving it counts at once.
//!
//! What may be done is [`role_rules`]'s to say, what's changed is kept in [`draft`], how the switches
//! are shown in [`catalog`], and how it all looks in `view` and `preview`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Global, SharedString,
    Subscription, Task, Window,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::{AccountKey, ClientError, ClientHandle, role_rules};
use yapp_domain::{
    ProfileColour, Role, RoleIcon, RoleId, RoleName, Standing, Switch, Switches, UserId,
    WorkspaceId,
};
use yapp_protocol::channel_access::ChannelAccessDto;
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{
    BuiltInRole, CreateRoleRequest, RoleDto, RolesWentResponse, StillRoleDto,
};

use crate::blocking::shown_name;
use crate::channel_access::words::opens;
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::person_roles::{now_holds, taken_line};
use crate::remote::Remote;
use crate::role_look::RoleLook;
use crate::shell::input_colors;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::trying_out::Trial;
use crate::ui::keys_to::KeysTo;

mod catalog;
mod draft;
pub(crate) mod keys;
mod preview;
mod starting;
#[cfg(test)]
pub(super) mod tests;
mod view;
mod worked;

use catalog::Category;
use draft::{Draft, Edits};
use keys::Place;
use worked::Worked;

/// What's changed in the roles of a workspace and not saved, by account, for this run of the
/// app: this page is made anew each time it opens, so it leaves them here when it goes
/// (in memory only, never written down).
#[derive(Default)]
struct Unsaved(HashMap<(AccountKey, WorkspaceId), HashMap<RoleId, Edits>>);

impl Global for Unsaved {}

/// At most this many cards are unfolded when a role opens.
const UNFOLDED: usize = 2;

pub(crate) enum RolesEvent {
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
    /// See the app as someone with only this role would.
    TryOut(Trial),
    /// A page inside this one opened: it starts at its top.
    Opened,
}

impl EventEmitter<RolesEvent> for RolesPage {}

/// The role on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Open {
    /// It isn't in the server's list: nobody gives or changes it.
    Owner,
    Role(RoleId),
}

/// Something the server was asked to do, and hasn't answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    Making,
    Saving(RoleId),
    Deleting(RoleId),
    /// Giving someone the role, or taking it from them.
    Giving(RoleId, UserId),
}

impl Doing {
    /// The role it's about, unless that's yet to be made.
    fn role(self) -> Option<RoleId> {
        match self {
            Doing::Making => None,
            Doing::Saving(id) | Doing::Deleting(id) | Doing::Giving(id, _) => Some(id),
        }
    }
}

/// The roles and the people who have them, fetched together.
struct Here {
    roles: Vec<RoleDto>,
    /// Everyone in the workspace, apps' bots aside: they hold no roles.
    people: Vec<MemberDto>,
    /// The channels you see where roles have a say, by name.
    channels: Vec<(ChannelSummary, ChannelAccessDto)>,
}

pub(crate) struct RolesPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    me: UserId,
    workspace: WorkspaceId,
    standing: Standing,
    here: Remote<Here>,
    /// The roles as they were last seen, to list until they're `here`: none can be opened or
    /// changed from it, since what they let people do isn't in it.
    seen: Option<Here>,
    open: Option<Open>,
    /// What's changed and not saved, by role: going to another role keeps it, and so does
    /// closing the page ([`Unsaved`]).
    drafts: HashMap<RoleId, Edits>,
    unfolded: HashSet<&'static str>,
    /// The icons and colours to pick from are shown.
    picking_look: bool,
    /// The starting points for a new role are shown.
    starting: bool,
    name: Entity<TextInput>,
    find: Entity<TextInput>,
    give_to: Entity<TextInput>,
    /// What came of the last thing about each role, until it's read; `None` for the list.
    notices: HashMap<Option<RoleId>, Result<String, String>>,
    /// Whom you just took a role from, for each role they gave themselves that still does
    /// the same.
    still: Vec<(UserId, StillRoleDto)>,
    /// The page itself has the keys: after its save bar went with the button pressed.
    focus: FocusHandle,
    /// Each role in the list.
    rows: HashMap<Open, FocusHandle>,
    /// The button that makes a new role.
    new_role: FocusHandle,
    keys_to: Option<KeysTo<Place>>,
    /// What's under way. Each has an answer of its own, so none waits for another.
    doing: Vec<Doing>,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    /// Why they couldn't be asked for again, while those from before show.
    pub(super) not_refreshed: Option<String>,
    /// Counts the changes to `here`, for [`Worked`].
    changes: u64,
    worked: Option<Rc<Worked>>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl RolesPage {
    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        standing: Standing,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: &'static str, label: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(placeholder, input_colors(&theme), cx);
                input.set_label(label, cx);
                input
            })
        };
        let name = input("Name", "The role's name. Everyone can read it", cx);
        let find = input("Find a permission", "Find a permission", cx);
        let give_to = input("Give it to…", "Give it to someone, by name", cx);
        let subs = vec![
            cx.subscribe(&name, |this, input, _: &Changed, cx| {
                let typed = input.read(cx).text().to_owned();
                this.change(|draft| draft.name = typed, cx);
            }),
            cx.subscribe(&find, |_, _, _: &Changed, cx| cx.notify()),
            cx.subscribe(&give_to, |_, _, _: &Changed, cx| cx.notify()),
            cx.on_release(|this, cx| {
                let drafts = std::mem::take(&mut this.drafts);
                if !drafts.is_empty() {
                    let whose = (this.client.account_key(), this.workspace);
                    cx.default_global::<Unsaved>().0.insert(whose, drafts);
                }
            }),
        ];
        let me = client.user_id();
        let seen = client.remembered_people(workspace).map(|people| Here {
            roles: people.roles,
            people: people.members,
            channels: Vec::new(),
        });
        // A server without roles has none to show.
        let seen = seen.filter(|seen| !seen.roles.is_empty());
        let whose = (client.account_key(), workspace);
        let left = cx.default_global::<Unsaved>().0.remove(&whose);
        RolesPage {
            theme,
            rt,
            me,
            client,
            workspace,
            standing,
            here: Remote::Loading,
            seen,
            open: None,
            drafts: left.unwrap_or_default(),
            unfolded: HashSet::new(),
            picking_look: false,
            starting: false,
            name,
            find,
            give_to,
            notices: HashMap::new(),
            still: Vec::new(),
            focus: cx.focus_handle(),
            rows: HashMap::new(),
            new_role: cx.focus_handle().tab_stop(true),
            keys_to: None,
            doing: Vec::new(),
            reloads: 0,
            not_refreshed: None,
            changes: 0,
            worked: None,
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.name, &self.find, &self.give_to] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    // ---- what's here -----------------------------------------------------------------

    /// The list of workspaces came again: if you stand elsewhere in this one, so may
    /// others. What isn't saved stays.
    pub(crate) fn follow_standing(&mut self, cx: &mut Context<Self>) {
        let before = self.standing;
        self.read_standing();
        if self.standing != before {
            self.reload(cx);
            cx.notify();
        }
    }

    /// Where you stand, unless that's now a role you're trying out: the page is put aside
    /// until that's over.
    fn read_standing(&mut self) {
        if self.client.is_trying_out() {
            return;
        }
        let listed = self.client.workspaces().unwrap_or_default();
        if let Some(w) = listed.iter().find(|w| w.id == self.workspace) {
            self.standing = w.standing;
        }
    }

    /// Fetch the roles and the people, and read again where you stand.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_standing();
        let (client, workspace) = (self.client.clone(), self.workspace);
        self.reloads += 1;
        let this_reload = self.reloads;
        let job = self.rt.spawn(async move {
            let roles = client.roles(workspace).await?;
            let people = client.members(workspace).await?;
            Ok::<_, ClientError>((roles, people))
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_reload != this.reloads {
                    return;
                }
                match result {
                    Ok(Ok((roles, people))) => this.arrived(roles, people, cx),
                    // What's here stays.
                    Ok(Err(e)) if this.here.loaded().is_some() => {
                        log::warn!("asking again for the roles: {e}");
                        this.not_refreshed = Some(errors::user_message(&e, "the server"));
                    }
                    Ok(Err(e)) => {
                        this.here = Remote::Failed(errors::user_message(&e, "the server"))
                    }
                    Err(e) => this.here = Remote::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn arrived(&mut self, roles: Vec<RoleDto>, people: Vec<MemberDto>, cx: &mut Context<Self>) {
        let people = people.into_iter().filter(|m| !m.user.bot).collect();
        self.drafts = (roles.iter())
            .filter_map(|r| Some((r.id, self.drafts.get(&r.id)?.left_for(r)?)))
            .collect();
        let open = self.open_role().map(|r| r.name.clone());
        let gone = |id: RoleId| roles.iter().all(|r| r.id != id);
        let open_is_gone = self.on_page().is_some_and(gone);
        let channels = self.channels_with_access();
        (self.seen, self.not_refreshed) = (None, None);
        self.here = Remote::Loaded(Here {
            roles,
            people,
            channels,
        });
        self.changes += 1;
        self.keep_rows(cx);
        if open_is_gone {
            self.show_list(cx);
            self.keys_to = Some(KeysTo::page().if_there());
            if let Some(name) = open {
                self.say(None, Ok(format!("{name} was deleted.")));
            }
        }
        self.show_name(cx);
    }

    fn channels_with_access(&self) -> Vec<(ChannelSummary, ChannelAccessDto)> {
        let listed = self.client.workspaces().unwrap_or_default();
        let here = listed.into_iter().find(|w| w.id == self.workspace);
        (here.into_iter())
            .flat_map(|w| w.channels)
            .map(|c| {
                let access = self.client.access_in(c.id);
                (c, access)
            })
            .filter(|(_, access)| !access.is_open())
            .collect()
    }

    /// What `role` gets someone in each channel where it's listed: that in words.
    fn channels_of(&self, role: RoleId) -> Vec<(&ChannelSummary, String)> {
        let channels = self.here.loaded().map_or(&[][..], |h| &h.channels);
        (channels.iter())
            .filter_map(|(channel, access)| Some((channel, opens(access, role)?)))
            .collect()
    }

    fn roles(&self) -> &[RoleDto] {
        self.here.loaded().map_or(&[], |h| &h.roles)
    }

    fn people(&self) -> &[MemberDto] {
        self.here.loaded().map_or(&[], |h| &h.people)
    }

    /// What's here, to change it as the server has by now.
    fn here_mut(&mut self) -> Option<&mut Here> {
        self.changes += 1;
        match &mut self.here {
            Remote::Loaded(here) => Some(here),
            _ => None,
        }
    }

    /// The role on the page, unless that's the owner's or none.
    fn open_role(&self) -> Option<&RoleDto> {
        let Some(Open::Role(id)) = self.open else {
            return None;
        };
        self.roles().iter().find(|r| r.id == id)
    }

    /// `role` as it is on the page: with what's changed and not saved.
    fn draft_of(&self, role: &RoleDto) -> Draft {
        match self.drafts.get(&role.id) {
            Some(edits) => edits.over(role),
            None => Draft::of(role),
        }
    }

    // ---- going around ----------------------------------------------------------------

    fn open_a_role(&mut self, open: Open, cx: &mut Context<Self>) {
        self.leave_notice();
        self.open = Some(open);
        (self.starting, self.picking_look) = (false, false);
        for input in [&self.find, &self.give_to] {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        self.unfolded = match self.open_role() {
            Some(role) => first_unfolded(&self.draft_of(role)),
            None => HashSet::new(),
        };
        self.show_name(cx);
        self.keys_to = Some(KeysTo::page());
        cx.emit(RolesEvent::Opened);
        cx.notify();
    }

    /// The page inside this one: a role, or the starting points for a new one.
    pub(super) fn inner_page(&self) -> Option<SharedString> {
        match self.open {
            Some(Open::Owner) => Some(RoleLook::owner().name),
            Some(Open::Role(_)) => self.open_role().map(|r| r.name.clone().into()),
            None => self.starting.then(|| "New role".into()),
        }
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        match self.open {
            Some(_) => self.close_role(cx),
            None if self.starting => {
                self.keys_to = Some(KeysTo::place(Place::NewRole));
                self.show_list(cx);
            }
            None => {}
        }
    }

    /// The starting points for a new role.
    fn show_starting(&mut self, cx: &mut Context<Self>) {
        self.leave_notice();
        (self.open, self.starting) = (None, true);
        self.keys_to = Some(KeysTo::page());
        cx.emit(RolesEvent::Opened);
        cx.notify();
    }

    /// Back to the list, on the role that was open.
    fn close_role(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open {
            self.keys_to = Some(KeysTo::place(Place::Row(open)));
            self.show_list(cx);
        }
    }

    fn show_list(&mut self, cx: &mut Context<Self>) {
        self.leave_notice();
        (self.open, self.starting) = (None, false);
        cx.notify();
    }

    // ---- what came of it ---------------------------------------------------------------

    /// The role on the page, for what's said about it; `None` on the list.
    fn on_page(&self) -> Option<RoleId> {
        match self.open {
            Some(Open::Role(id)) => Some(id),
            _ => None,
        }
    }

    /// What there is to say on the page that's open. Said of another role, it waits there;
    /// the list says what went wrong too, with the role's name.
    fn notice_here(&self) -> Option<Result<String, String>> {
        if self.open == Some(Open::Owner) {
            return None;
        }
        let wrong = |r: &RoleDto| match self.notices.get(&Some(r.id)) {
            Some(Err(why)) => Some(Err(format!("{}: {why}", r.name))),
            _ => None,
        };
        let elsewhere = || match self.open {
            None => self.roles().iter().find_map(wrong),
            Some(_) => None,
        };
        elsewhere().or_else(|| self.notices.get(&self.on_page()).cloned())
    }

    /// Leaving the page it's on, it has been read.
    fn leave_notice(&mut self) {
        if self.open != Some(Open::Owner) {
            self.notices.remove(&self.on_page());
        }
        self.still.clear();
    }

    /// Say what came of something about the role `about`. What went wrong stays until the
    /// next press about it, whatever else went well meanwhile.
    fn say(&mut self, about: Option<RoleId>, said: Result<String, String>) {
        let wrong = matches!(self.notices.get(&about), Some(Err(_)));
        if !(wrong && said.is_ok()) {
            self.notices.insert(about, said);
        }
    }

    /// Put the open role's name, as changed so far, in its field.
    fn show_name(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.open_role().map(|r| self.draft_of(r).name) else {
            return;
        };
        self.name.update(cx, |i, cx| i.set_text(name, cx));
    }

    fn fold(&mut self, category: Category, cx: &mut Context<Self>) {
        let title = category.title();
        if !self.unfolded.remove(title) {
            self.unfolded.insert(title);
        }
        cx.notify();
    }

    // ---- changing the open role --------------------------------------------------------

    fn change(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        let Some(role) = self.open_role().cloned() else {
            return;
        };
        let before = self.draft_of(&role);
        let mut draft = before.clone();
        change(&mut draft);
        // The name's field also says so when the page fills it in.
        if draft == before {
            return;
        }
        let edits = Edits::between(&Draft::of(&role), &draft);
        match edits.count() {
            0 => self.drafts.remove(&role.id),
            _ => self.drafts.insert(role.id, edits),
        };
        if matches!(self.notices.get(&Some(role.id)), Some(Err(_))) {
            self.notices.remove(&Some(role.id));
        }
        cx.notify();
    }

    fn flip(&mut self, switch: Switch, cx: &mut Context<Self>) {
        self.change(|draft| draft.flip(switch), cx);
    }

    fn pick_icon(&mut self, icon: RoleIcon, cx: &mut Context<Self>) {
        self.change(|draft| draft.icon = icon, cx);
    }

    fn pick_colour(&mut self, colour: Option<ProfileColour>, cx: &mut Context<Self>) {
        self.change(|draft| draft.colour = colour, cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.on_page() {
            if self.is_doing(Doing::Saving(id)) {
                return;
            }
            self.drafts.remove(&id);
        }
        self.show_name(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(role) = self.open_role().cloned() else {
            return;
        };
        let Some(sent) = self.drafts.get(&role.id).cloned() else {
            return;
        };
        let request = sent.request(&role);
        if let Some(Err(why)) = request.name.as_deref().map(RoleName::parse) {
            self.say(Some(role.id), Err(errors::sentence(&why.to_string())));
            return cx.notify();
        }
        let (client, workspace, id) = (self.client.clone(), self.workspace, role.id);
        self.act(
            Doing::Saving(id),
            async move { client.edit_role(workspace, id, &request).await },
            move |this, (), _| this.saved(id, &sent),
            cx,
        );
    }

    /// The server has `sent` for the role `id`: it's as saved from now on, without waiting
    /// for the list. What was changed while it was on its way is still to save.
    fn saved(&mut self, id: RoleId, sent: &Edits) {
        let Some(role) = self.roles().iter().find(|r| r.id == id) else {
            return;
        };
        let wanted = self.draft_of(role);
        let now = draft::saved(role, sent);
        let left = Edits::between(&Draft::of(&now), &wanted);
        let roles = self.here_mut().map(|here| here.roles.iter_mut());
        if let Some(role) = roles.into_iter().flatten().find(|r| r.id == id) {
            *role = now;
        }
        let said = match left.count() {
            0 => {
                self.drafts.remove(&id);
                "Saved. It counts from now on."
            }
            _ => {
                self.drafts.insert(id, left);
                "Saved, but for what you changed since."
            }
        };
        self.say(Some(id), Ok(said.into()));
    }

    /// ⌘S: as Save in the save bar.
    pub(super) fn save_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open_role()
            .is_some_and(|r| self.drafts.contains_key(&r.id))
        {
            self.save(cx);
            self.keep_keys(window, cx);
        }
    }

    /// The save bar goes with the button that was pressed: the keys stay on the page.
    fn keep_keys(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn is_doing(&self, what: Doing) -> bool {
        self.doing.contains(&what)
    }

    /// Have the server do `what` with `job`; what came of it goes to `done`, a failure on
    /// the page of its role. The same thing isn't asked for twice at once.
    fn act<T: Send + 'static>(
        &mut self,
        what: Doing,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_doing(what) {
            return;
        }
        let about = match what {
            Doing::Making => self.on_page(),
            _ => what.role(),
        };
        // Something about it that's still under way may have just failed: that stays.
        if !self.doing.iter().any(|doing| doing.role() == about) {
            self.notices.remove(&about);
            self.still.clear();
        }
        self.doing.push(what);
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.doing.retain(|doing| *doing != what);
                match result {
                    Ok(Ok(value)) => done(this, value, cx),
                    Ok(Err(e)) => this.say(about, Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.say(about, Err(e.to_string())),
                }
                this.reload(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- trying it out -----------------------------------------------------------------

    /// Where someone with only `role` would stand here, as it is on the page.
    fn standing_with(&self, role: &RoleDto) -> Standing {
        let mut roles = self.roles().iter();
        let everyone = roles.find(|r| r.built_in == Some(BuiltInRole::Everyone));
        let everyone = everyone.map_or(Switches::NONE, |r| self.draft_of(r).switches);
        let built_in = match role.built_in {
            Some(BuiltInRole::Admin) => return Standing::built_in(Role::Admin),
            Some(BuiltInRole::Moderator) => Role::Moderator,
            _ => Role::Member,
        };
        Standing::new(built_in, self.draft_of(role).switches, everyone)
    }

    fn trial(&self, role: &RoleDto) -> Trial {
        let who = match role.built_in {
            Some(BuiltInRole::Admin) => "an admin".to_owned(),
            Some(BuiltInRole::Moderator) => "a moderator".to_owned(),
            Some(_) => "a member".to_owned(),
            None => preview::with_article(&self.draft_of(role).name),
        };
        // Whoever stands above a moderator is one too, for what opens to moderators.
        let with_it = |r: &&RoleDto| {
            r.id == role.id
                || role.built_in == Some(BuiltInRole::Admin)
                    && r.built_in == Some(BuiltInRole::Moderator)
        };
        Trial {
            workspace: self.workspace,
            standing: self.standing_with(role),
            roles: self.roles().iter().filter(with_it).map(|r| r.id).collect(),
            who,
        }
    }

    fn try_out(&mut self, cx: &mut Context<Self>) {
        if let Some(role) = self.open_role() {
            cx.emit(RolesEvent::TryOut(self.trial(role)));
        }
    }

    // ---- making and deleting -----------------------------------------------------------

    fn make(&mut self, request: CreateRoleRequest, cx: &mut Context<Self>) {
        let (client, workspace) = (self.client.clone(), self.workspace);
        let from = (self.open, self.starting);
        self.act(
            Doing::Making,
            async move { client.create_role(workspace, &request).await },
            move |this, made, cx| {
                let id = made.id;
                if let Some(here) = this.here_mut() {
                    here.roles.push(made);
                }
                this.keep_rows(cx);
                // Unless you went on to something else: it's in the list.
                if (this.open, this.starting) == from {
                    this.open_a_role(Open::Role(id), cx);
                    this.keys_to = Some(KeysTo::place(Place::Name));
                }
                let said = "Your new role is ready. Name it, and choose what it may do.";
                this.say(Some(id), Ok(said.into()));
            },
            cx,
        );
    }

    fn ask_to_delete(&mut self, cx: &mut Context<Self>) {
        let Some(role) = self.open_role() else {
            return;
        };
        let (id, name) = (role.id, role.name.clone());
        let holders = |m: &&MemberDto| role_rules::holds(m, role);
        let ask = asks::delete_role(&name, self.people().iter().filter(holders).count());
        cx.emit(RolesEvent::Confirm(Confirmation::new(
            ask,
            cx,
            move |this: &mut Self, _, cx| this.delete(id, name.clone(), cx),
        )));
    }

    fn delete(&mut self, id: RoleId, name: String, cx: &mut Context<Self>) {
        let (client, workspace) = (self.client.clone(), self.workspace);
        self.act(
            Doing::Deleting(id),
            async move { client.delete_role(workspace, id).await },
            move |this, (), cx| {
                // Unless you went on to another one.
                if this.on_page() == Some(id) {
                    this.close_role(cx);
                }
                this.drafts.remove(&id);
                this.notices.remove(&Some(id));
                if let Some(here) = this.here_mut() {
                    here.roles.retain(|r| r.id != id);
                }
                this.keep_rows(cx);
                this.say(None, Ok(format!("{name} is deleted.")));
            },
            cx,
        );
    }

    // ---- giving -------------------------------------------------------------------------

    /// Give the role `id` to `person` (`held`), or take it from them, at once.
    fn give(&mut self, id: RoleId, person: &MemberDto, held: bool, cx: &mut Context<Self>) {
        let Some(role) = self.roles().iter().find(|r| r.id == id) else {
            return;
        };
        let (user, who) = (person.user.id, shown_name(&person.user).to_owned());
        let name = role.name.clone();
        let (client, workspace) = (self.client.clone(), self.workspace);
        self.act(
            Doing::Giving(id, user),
            async move { client.set_role_held(workspace, user, id, held).await },
            move |this, said: RolesWentResponse, cx| {
                if held {
                    this.give_to.update(cx, |i, cx| i.set_text("", cx));
                }
                let people = this.here_mut().map(|here| here.people.iter_mut());
                if let Some(person) = people.into_iter().flatten().find(|m| m.user.id == user) {
                    now_holds(person, id, held, &said.went);
                }
                let line = match held {
                    true => format!("{who} has {name} now."),
                    false => taken_line(&who, &name, &said.went),
                };
                this.say(Some(id), Ok(line));
                if this.on_page() == Some(id) {
                    let still = said.still.into_iter().map(|role| (user, role));
                    this.still.extend(still);
                }
            },
            cx,
        );
    }
}

/// The cards unfolded when a role opens: the first ones with something on.
fn first_unfolded(draft: &Draft) -> HashSet<&'static str> {
    let on = |c: &Category| c.switches().iter().any(|s| draft.switches.has(*s));
    let first = Category::ALL.into_iter().filter(on).take(UNFOLDED);
    first.map(Category::title).collect()
}

/// Which categories `role` has cards for: Everyone's have nothing that makes people staff.
fn categories(role: Option<&RoleDto>) -> Vec<Category> {
    let everyone = role.is_some_and(|r| r.built_in == Some(BuiltInRole::Everyone));
    Category::ALL
        .into_iter()
        .filter(|c| !everyone || c.everyday())
        .collect()
}
