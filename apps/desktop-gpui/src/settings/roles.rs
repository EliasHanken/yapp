//! Settings › This workspace › Roles (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md),
//! for those who manage them: the roles of the workspace, and one of them open, with its
//! name and look, what it turns on in five cards that fold, a preview of the menu it gives,
//! and who has it. What a role is and does waits for Save; giving it counts at once.
//!
//! What may be done is [`role_rules`]'s to say, what's changed is kept in [`draft`], how the switches
//! are shown in [`catalog`], and how it all looks in `view` and `preview`.

use std::collections::{HashMap, HashSet};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Subscription, Task, Window,
};
use yapp_client_core::{ClientError, ClientHandle, role_rules};
use yapp_domain::{
    Level, ProfileColour, Role, RoleIcon, RoleId, RoleName, Standing, Switch, Switches, UserId,
    WorkspaceId,
};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{
    BuiltInRole, CreateRoleRequest, RoleDto, RolesWentResponse, StillRoleDto,
};

use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::person_roles::taken_line;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::trying_out::Trial;

mod catalog;
mod draft;
pub(super) mod keys;
mod preview;
mod starting;
#[cfg(test)]
pub(super) mod tests;
mod view;

use catalog::Category;
use draft::{Draft, Edits};
use keys::Keys;

/// At most this many cards are unfolded when a role opens.
const UNFOLDED: usize = 2;

pub(crate) enum RolesEvent {
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
    /// See the app as someone with only this role would.
    TryOut(Trial),
    /// Another role, or the list, is on the page: it starts at its top.
    Turned,
}

impl EventEmitter<RolesEvent> for RolesPage {}

/// The role on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Open {
    /// It isn't in the server's list: nobody gives or changes it.
    Owner,
    Role(RoleId),
}

/// The roles and the people who have them, fetched together.
struct Here {
    roles: Vec<RoleDto>,
    /// Everyone in the workspace, apps' bots aside: they hold no roles.
    people: Vec<MemberDto>,
}

pub(crate) struct RolesPage {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    me: UserId,
    workspace: WorkspaceId,
    standing: Standing,
    here: Remote<Here>,
    open: Option<Open>,
    /// What's changed and not saved, by role: going to another role keeps it.
    drafts: HashMap<RoleId, Edits>,
    unfolded: HashSet<&'static str>,
    /// The icons and colours to pick from are shown.
    picking_look: bool,
    /// The starting points for a new role are shown.
    starting: bool,
    name: Entity<TextInput>,
    find: Entity<TextInput>,
    give_to: Entity<TextInput>,
    notice: Option<Result<String, String>>,
    /// Whom you just took a role from, if roles they gave themselves still do the same.
    still: Option<(UserId, Vec<StillRoleDto>)>,
    /// The page itself has the keys: after its save bar went with the button pressed.
    focus: FocusHandle,
    /// Each role in the list.
    rows: HashMap<Open, FocusHandle>,
    keys_to: Option<Keys>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl RolesPage {
    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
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
        ];
        RolesPage {
            theme,
            rt,
            me: client.user_id(),
            client,
            workspace,
            standing,
            here: Remote::Loading,
            open: None,
            drafts: HashMap::new(),
            unfolded: HashSet::new(),
            picking_look: false,
            starting: false,
            name,
            find,
            give_to,
            notice: None,
            still: None,
            focus: cx.focus_handle(),
            rows: HashMap::new(),
            keys_to: None,
            busy: false,
            reloads: 0,
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    /// The server has custom roles: the tab shows only then.
    pub(super) fn offered(&self) -> bool {
        self.client.server_has_roles()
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

    /// Fetch the roles and the people, and read again where you stand.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let listed = self.client.workspaces().unwrap_or_default();
        if let Some(w) = listed.iter().find(|w| w.id == self.workspace) {
            self.standing = w.standing;
        }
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
        let gone = |id: RoleId| roles.iter().all(|r| r.id != id);
        let open_is_gone = matches!(self.open, Some(Open::Role(id)) if gone(id));
        self.here = Remote::Loaded(Here { roles, people });
        self.keep_rows(cx);
        if open_is_gone {
            self.show_list(cx);
        }
        self.show_name(cx);
    }

    fn roles(&self) -> &[RoleDto] {
        self.here.loaded().map_or(&[], |h| &h.roles)
    }

    fn people(&self) -> &[MemberDto] {
        self.here.loaded().map_or(&[], |h| &h.people)
    }

    /// The role on the page, unless that's the owner's or none.
    fn open_role(&self) -> Option<&RoleDto> {
        let Some(Open::Role(id)) = self.open else {
            return None;
        };
        self.roles().iter().find(|r| r.id == id)
    }

    fn holders<'a>(&'a self, role: &'a RoleDto) -> impl Iterator<Item = &'a MemberDto> {
        self.people().iter().filter(|m| role_rules::holds(m, role))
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
        self.open = Some(open);
        (self.starting, self.picking_look) = (false, false);
        (self.notice, self.still) = (None, None);
        for input in [&self.find, &self.give_to] {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        self.unfolded = match self.open_role() {
            Some(role) => first_unfolded(&self.draft_of(role)),
            None => HashSet::new(),
        };
        self.show_name(cx);
        self.keys_to = Some(Keys::Page);
        cx.emit(RolesEvent::Turned);
        cx.notify();
    }

    /// Back to the list, on the role that was open.
    fn close_role(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open {
            self.keys_to = Some(Keys::Row(open));
            self.show_list(cx);
        }
    }

    fn show_list(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        cx.emit(RolesEvent::Turned);
        cx.notify();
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
        let mut draft = self.draft_of(&role);
        change(&mut draft);
        let edits = Edits::between(&Draft::of(&role), &draft);
        match edits.count() {
            0 => self.drafts.remove(&role.id),
            _ => self.drafts.insert(role.id, edits),
        };
        if matches!(self.notice, Some(Err(_))) {
            self.notice = None;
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
        if self.busy {
            return;
        }
        if let Some(Open::Role(id)) = self.open {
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
            self.notice = Some(Err(sentence(&why.to_string())));
            return cx.notify();
        }
        let (client, workspace, id) = (self.client.clone(), self.workspace, role.id);
        self.act(
            async move { client.edit_role(workspace, id, &request).await },
            move |this, (), _| this.saved(id, &sent),
            cx,
        );
    }

    /// The server has `sent` for the role `id`: it's as saved from now on, without waiting
    /// for the list. What was changed while it was on its way is still to save.
    fn saved(&mut self, id: RoleId, sent: &Edits) {
        let Remote::Loaded(here) = &mut self.here else {
            return;
        };
        let Some(role) = here.roles.iter_mut().find(|r| r.id == id) else {
            return;
        };
        let wanted = match self.drafts.get(&id) {
            Some(edits) => edits.over(role),
            None => Draft::of(role),
        };
        *role = draft::saved(role, sent);
        let left = Edits::between(&Draft::of(role), &wanted);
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
        self.notice = Some(Ok(said.into()));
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

    /// Run `job`, one at a time; what came of it goes to `done`, a failure on the page.
    fn act<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        (self.notice, self.still) = (None, None);
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(value)) => done(this, value, cx),
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                this.reload(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- trying it out -----------------------------------------------------------------

    /// How someone with only `role` would stand here, as it is on the page.
    fn trial(&self, role: &RoleDto) -> Trial {
        let mut roles = self.roles().iter();
        let everyone = roles.find(|r| r.built_in == Some(BuiltInRole::Everyone));
        let everyone = everyone.map_or(Switches::NONE, |r| self.draft_of(r).switches);
        let draft = self.draft_of(role);
        let has = draft.switches.and(everyone);
        let level = match has.make_staff() {
            true => Level::Staff,
            false => Level::Member,
        };
        let (standing, who) = match role.built_in {
            Some(BuiltInRole::Admin) => (Standing::built_in(Role::Admin), "an admin".to_owned()),
            Some(BuiltInRole::Moderator) => (
                Standing::said(Role::Moderator, level, has),
                "a moderator".to_owned(),
            ),
            Some(_) => (
                Standing::said(Role::Member, level, has),
                "a member".to_owned(),
            ),
            None => {
                let who = preview::with_article(&draft.name);
                (Standing::said(Role::Member, level, has), who)
            }
        };
        Trial {
            workspace: self.workspace,
            standing,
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
        self.act(
            async move { client.create_role(workspace, &request).await },
            |this, made, cx| {
                let id = made.id;
                if let Remote::Loaded(here) = &mut this.here {
                    here.roles.push(made);
                }
                this.open_a_role(Open::Role(id), cx);
                this.keys_to = Some(Keys::Name);
                this.notice = Some(Ok(
                    "Your new role is ready. Name it, and choose what it may do.".into(),
                ));
            },
            cx,
        );
    }

    fn ask_to_delete(&mut self, cx: &mut Context<Self>) {
        let Some(role) = self.open_role() else {
            return;
        };
        let (id, name) = (role.id, role.name.clone());
        let ask = asks::delete_role(&name, self.holders(role).count());
        cx.emit(RolesEvent::Confirm(Confirmation::new(
            ask,
            cx,
            move |this: &mut Self, _, cx| this.delete(id, name.clone(), cx),
        )));
    }

    fn delete(&mut self, id: RoleId, name: String, cx: &mut Context<Self>) {
        let (client, workspace) = (self.client.clone(), self.workspace);
        self.act(
            async move { client.delete_role(workspace, id).await },
            move |this, (), cx| {
                this.close_role(cx);
                this.notice = Some(Ok(format!("{name} is deleted.")));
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
            async move { client.set_role_held(workspace, user, id, held).await },
            move |this, said: RolesWentResponse, cx| {
                this.give_to.update(cx, |i, cx| i.set_text("", cx));
                this.notice = Some(Ok(match held {
                    true => format!("{who} has {name} now."),
                    false => taken_line(&who, &name, &said.went),
                }));
                this.still = (!said.still.is_empty()).then_some((user, said.still));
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

/// `text`, an error's words, as a sentence.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Which categories `role` has cards for: Everyone's have nothing that makes people staff.
fn categories(role: Option<&RoleDto>) -> Vec<Category> {
    let everyone = role.is_some_and(|r| r.built_in == Some(BuiltInRole::Everyone));
    Category::ALL
        .into_iter()
        .filter(|c| !everyone || c.everyday())
        .collect()
}
