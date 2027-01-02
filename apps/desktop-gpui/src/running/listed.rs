//! The people and apps on the People page: everyone in the workspace, who is in the open
//! private channel, and who could be added to it. All of them are lists of `ui::list::People`,
//! so a person looks and is reached the same way as anywhere else in the app.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{ChannelId, Level, Power, UserId};
use yapp_protocol::http::{MemberDto, UserDto};

use super::{PEOPLE_PLACE, Placed, RunPanel, entry_id, people_and_apps, section};
use crate::avatar;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::role_look::RoleLook;
use crate::theme::Theme;
use crate::ui::icon_button::{IconButton, danger_icon_button};
use crate::ui::in_view::in_view;
use crate::ui::list::{Asked, FACE, People, PeopleKey, Person, Room};
use crate::ui::problem::problem;
use crate::ui::waiting::waiting;

/// Which list of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    InChannel,
    ToAdd,
    Everyone,
    Apps,
}

/// The lists of the page, one for each [`Which`].
pub(super) struct Lists([People; 4]);

impl Lists {
    pub(super) fn new(scroll: &ScrollHandle, cx: &mut App) -> Lists {
        let mut list = || People::new(scroll.clone(), Room::Middle, cx);
        // In the order of `Which`. In a channel's lists a press gives or takes access.
        Lists([
            list().with_usernames(),
            list().with_usernames(),
            list(),
            list(),
        ])
    }

    fn of(&self, which: Which) -> &People {
        &self.0[which as usize]
    }

    /// Whether the row the keys are on is out of sight, if they're on one.
    #[cfg(test)]
    pub(super) fn hidden(&self, window: &Window) -> Option<bool> {
        self.0.iter().find_map(|list| list.hidden(window))
    }
}

impl RunPanel {
    /// Everyone here, with their roles; until that's known, as they were last seen.
    fn everyone(&self) -> &[MemberDto] {
        let seen = self.seen.as_ref().map(|seen| &seen.members);
        (self.members.loaded().or(seen)).map_or(&[], Vec::as_slice)
    }

    fn looks_of(&self, user: UserId) -> &[RoleLook] {
        let seen = self
            .seen
            .as_ref()
            .filter(|_| self.members.loaded().is_none());
        let looks = seen.map_or(&self.looks, |seen| &seen.looks);
        looks.get(&user).map_or(&[], Vec::as_slice)
    }

    /// The people here that are asked for in the field over them.
    fn found(&self, cx: &App) -> Placed<'_> {
        let people = people_and_apps(self.everyone()).0;
        if !self.finding.is_offered(people.len()) {
            return people;
        }
        let takes =
            |(_, m): &(usize, &MemberDto)| self.finding.takes(m, self.looks_of(m.user.id), cx);
        people.into_iter().filter(takes).collect()
    }

    /// Who is in the open private channel.
    fn in_channel(&self) -> &[UserDto] {
        let inside = self.channel_members.as_ref().and_then(Remote::loaded);
        inside.map_or(&[], Vec::as_slice)
    }

    /// Those here who aren't in the open private channel yet.
    fn to_add(&self) -> Vec<&UserDto> {
        let inside = self.channel_members.as_ref().and_then(Remote::loaded);
        let (Some(inside), Some(all)) = (inside, self.members.loaded()) else {
            return Vec::new();
        };
        let inside: std::collections::HashSet<UserId> = inside.iter().map(|u| u.id).collect();
        let outside = all.iter().filter(|m| !inside.contains(&m.user.id));
        outside.map(|m| &m.user).collect()
    }

    /// The keys are in one of the lists, or on a button of one that went, from which
    /// [`Self::settle_people`] takes them to the list. Whose row isn't drawn is by the next draw.
    pub(super) fn keys_in_a_list(&self, window: &Window) -> bool {
        let has = |list: &People| list.has_keys(window) || list.lost_button(window);
        self.lists.0.iter().any(has)
    }

    /// Before the page is drawn: its lists show who is here now, and the keys stay with whom
    /// they're on.
    pub(super) fn settle_people(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = |list: Placed<'_>| list.iter().map(|(_, m)| m.user.id).collect();
        let now: [(Which, Vec<UserId>); 4] = [
            (
                Which::InChannel,
                self.in_channel().iter().map(|u| u.id).collect(),
            ),
            (Which::ToAdd, self.to_add().iter().map(|u| u.id).collect()),
            (Which::Everyone, ids(self.found(cx))),
            (Which::Apps, ids(people_and_apps(self.everyone()).1)),
        ];
        let (people, apps) = people_and_apps(self.everyone());
        (self.lists.of(Which::InChannel)).tells_apart(self.in_channel().iter());
        (self.lists.of(Which::ToAdd)).tells_apart(self.to_add().into_iter());
        (self.lists.of(Which::Everyone)).tells_apart(people.into_iter().map(|(_, m)| &m.user));
        (self.lists.of(Which::Apps)).tells_apart(apps.into_iter().map(|(_, m)| &m.user));
        let page: FocusHandle = self.frame.page.clone();
        for (which, now) in now {
            self.lists.of(which).show(now, &page, window, cx);
        }
    }

    /// `rows` as the list `which`, called `name`.
    fn list_of(
        &self,
        which: Which,
        name: String,
        rows: Vec<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ("people-list", which as usize);
        let hears =
            move |this: &mut Self, key: PeopleKey, window: &mut Window, cx: &mut Context<Self>| {
                this.person_key(which, key, window, cx)
            };
        (self.lists.of(which))
            .frame(id, name, window, cx, hears)
            .children(rows)
    }

    /// A key in the list `which`. Enter on someone opens their menu, or where there's only one
    /// thing to do goes to its button.
    fn person_key(
        &mut self,
        which: Which,
        key: PeopleKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(asked) = self.lists.of(which).hears(key, window, cx) else {
            return;
        };
        let (Asked::Press(user, _) | Asked::Menu(user, _)) = asked;
        if let Which::InChannel | Which::ToAdd = which {
            return self.lists.of(which).pick(user, window, cx);
        }
        // Nothing is done to anyone from a list of those who were here before.
        let member = self.members.loaded();
        let member = member.and_then(|all| all.iter().find(|m| m.user.id == user));
        if let Some(member) = member.cloned() {
            self.person_keyed(&member, window, cx);
        }
    }

    fn face_of(&self, user: &UserDto) -> AnyElement {
        let picture = (user.avatar).and_then(|id| self.images.ready_picture(id, FACE.px()));
        let colour = avatar::chosen_colour(&self.client, user.id);
        avatar::avatar_in(user, picture, FACE.px(), colour)
    }

    pub(super) fn render_workspace(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let is_here = self.members.loaded().is_some();
        let why = match &self.members {
            Remote::Failed(e) => Some(problem(e.clone(), &t)),
            _ => (self.not_refreshed.as_ref())
                .map(|why| problem(format!("This list may be old. {why}"), &t)),
        };
        let title = format!("People in {}", self.target.workspace_name);
        let body = match is_here || self.seen.is_some() {
            false if why.is_some() => div(),
            false => div().child(waiting(
                SharedString::from(format!("people-coming-{}", self.target.workspace)),
                "Loading people…",
                PEOPLE_PLACE,
                &t,
            )),
            true => {
                let bar = self
                    .finding
                    .bar(people_and_apps(self.everyone()).0.len(), &t);
                let shown = self.found(cx);
                let none = shown.is_empty();
                let rows = self.member_rows(Which::Everyone, shown, window, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(bar.map(|bar| in_view("people-finding", bar)))
                    .child(self.list_of(Which::Everyone, title.clone(), rows, window, cx))
                    .when(none, |d| {
                        d.child(div().text_color(c.muted).child("Nobody like that here."))
                    })
            }
        };
        section(title, &t)
            .children(self.render_time_out(None, cx))
            .children(why)
            .child(body)
            .when(self.target.standing.level() != Level::Owner, |d| {
                let leave = form::link("leave-workspace", "Leave workspace", c.danger, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.leave_workspace(cx)));
                d.child(in_view("leave-part", leave))
            })
    }

    /// "Apps in …": the bots of the apps installed here, after the people; nothing when
    /// there are none.
    pub(super) fn render_workspace_apps(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let apps = people_and_apps(self.members.loaded()?).1;
        if apps.is_empty() {
            return None;
        }
        let rows = self.member_rows(Which::Apps, apps, window, cx);
        let title = format!("Apps in {}", self.target.workspace_name);
        let list = self.list_of(Which::Apps, title.clone(), rows, window, cx);
        Some(section(title, &self.theme).child(list))
    }

    fn member_rows(
        &self,
        which: Which,
        shown: Placed<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        (shown.into_iter().enumerate())
            .map(|(at, (_, m))| self.member_row(which, at, m, window, cx))
            .collect()
    }

    /// One member's row with what you may do to them, once that's known. An app's bot has no
    /// status (bots aren't online or away) and is managed on Apps.
    fn member_row(
        &self,
        which: Which,
        at: usize,
        m: &MemberDto,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, id) = (self.theme, m.user.id);
        let is_here = self.members.loaded().is_some();
        let person = Person::new(&m.user)
            .status(self.client.status_of(id), t.colors.bg)
            .official(self.apps.official(id))
            .roles(self.looks_of(id));
        let list = self.lists.of(which);
        let row = list.row(at, entry_id("member", id), person, window, &t, |person| {
            let person = person.picture(self.face_of(&m.user));
            if !is_here {
                // Its button's place is kept.
                return person;
            }
            let (member, label) = (m.clone(), format!("Actions for {}", list.name_of(&m.user)));
            let more = IconButton::new(entry_id("member-more", id), Icon::More, label)
                .build(&t)
                .on_click(cx.listener(move |this, click, window, cx| {
                    cx.stop_propagation();
                    this.person_button_clicked(&member, click, window, cx)
                }));
            let is_open = self.person_menu.target().is_some_and(|m| m.user.id == id);
            (person.button(more).chosen(is_open)).over(self.render_person_menu(id, cx))
        });
        let (for_press, for_click) = (m.clone(), m.clone());
        let row = row.when(is_here, |d| {
            d.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.person_right_clicked(&for_press, press, window, cx)
                }),
            )
            .on_click(cx.listener(move |this, click, window, cx| {
                this.person_pressed(&for_click, click, window, cx)
            }))
        });
        div()
            .flex()
            .flex_col()
            .child(in_view(entry_id("member-part", id), row))
            .children(self.render_time_out(Some(id), cx))
            .children(self.render_roles_of(id, cx))
            .into_any_element()
    }

    /// Someone of the open private channel, or who could be, with the one `button` there is.
    fn channel_row(
        &self,
        (which, at): (Which, usize),
        user: &UserDto,
        window: &Window,
        cx: &mut Context<Self>,
        button: impl FnOnce(&mut Context<Self>) -> Option<Stateful<Div>>,
    ) -> AnyElement {
        let (t, id) = (self.theme, user.id);
        let person = Person::new(user).status(self.client.status_of(id), t.colors.bg);
        let part = match which {
            Which::ToAdd => "channel-add-part",
            _ => "channel-part",
        };
        let list = self.lists.of(which);
        let row = list.row(at, entry_id("person", id), person, window, &t, |person| {
            let person = person.picture(self.face_of(user));
            match button(cx) {
                Some(button) => person.button(button),
                None => person,
            }
        });
        in_view(entry_id(part, id), row.cursor_default()).into_any_element()
    }

    pub(super) fn render_channel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (channel, name) = self.target.private_channel.clone()?;
        let in_channel = self.channel_members.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        // Its maker takes people out of a room, as those who manage channels do.
        let room = self.client.room(channel);
        let manages = self.target.standing.may(Power::ManageChannels)
            || room.is_some_and(|r| r.made_by == Some(self.me));
        let title = format!("People in #{name}");
        let body = match in_channel {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) => {
                let rows = (list.iter().enumerate()).map(|(at, user)| {
                    self.channel_row((Which::InChannel, at), user, window, cx, |cx| {
                        let may = manages || user.id == self.me;
                        may.then(|| self.take_out_button(channel, &name, user, cx))
                    })
                });
                let rows = rows.collect();
                div().child(self.list_of(Which::InChannel, title.clone(), rows, window, cx))
            }
        };
        let to_add: Vec<_> = (self.to_add().into_iter().enumerate())
            .map(|(at, user)| {
                self.channel_row((Which::ToAdd, at), user, window, cx, |cx| {
                    Some(self.add_button(channel, &name, user, cx))
                })
            })
            .collect();
        Some(
            section(title, &t)
                .child(body)
                .when(!to_add.is_empty(), |d| {
                    let from = "Add from the workspace";
                    d.child(
                        div()
                            .pt(Theme::space(2))
                            .text_size(px(t.size.caption))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.muted)
                            .child(from),
                    )
                    .child(self.list_of(
                        Which::ToAdd,
                        from.to_owned(),
                        to_add,
                        window,
                        cx,
                    ))
                }),
        )
    }

    fn take_out_button(
        &self,
        channel: ChannelId,
        name: &str,
        user: &UserDto,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (glyph, label) = match user.id == self.me {
            true => (Icon::SignOut, "Leave the channel".to_owned()),
            false => {
                let who = self.lists.of(Which::InChannel).name_of(user);
                let label = format!("Remove {who} from #{name}");
                (Icon::RemovePerson, label)
            }
        };
        let id = entry_id("channel-remove", user.id);
        let (user, name) = (user.clone(), name.to_owned());
        danger_icon_button(id, glyph, label, &self.theme).on_click(
            cx.listener(move |this, _, _, cx| {
                this.remove_from_channel((channel, &name), &user, cx)
            }),
        )
    }

    fn add_button(
        &self,
        channel: ChannelId,
        name: &str,
        user: &UserDto,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (t, id) = (&self.theme, user.id);
        let who = self.lists.of(Which::ToAdd).name_of(user);
        form::link(entry_id("channel-add", id), "Add", t.colors.accent_text, t)
            .aria_label(format!("Add {who} to #{name}"))
            .on_click(cx.listener(move |this, _, _, cx| this.add_to_channel(channel, id, cx)))
    }
}
