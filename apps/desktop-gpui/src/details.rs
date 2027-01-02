//! The details panel beside a channel: what's going on there (`rows`, `going_on`), then
//! who can read it: agents (`agents`), people with their status, then the apps (`apps`).
//! Pressing a person opens their profile card, an app or an agent its app card. What kind of
//! channel it is its icon says, and its menu what you hear from it.

use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, Status, UserId};
use yapp_protocol::http::UserDto;

use crate::ahead::{Part, Ready, opens_card};
use crate::errors;
use crate::icons::{Icon, icon};
use crate::people::conversation_name;
use crate::person_menu::MenuPlace;
use crate::popover::pressed_at;
use crate::profile_card::Opener;
use crate::remote::Known;
use crate::shell::Shell;
use crate::small_moves::glide::Gliding;
use crate::status;
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::cut;
use crate::ui::icon_button::IconButton;
use crate::ui::list::{Asked, Doing, PeopleKey, Person};
use crate::ui::menu::UnderButton;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::voice;

mod agents;
mod apps;
mod going_on;
mod panels;
mod rows;
#[cfg(test)]
mod shell_tests;

pub(crate) use agents::AgentsBeside;
pub(crate) use going_on::GoingOn;

/// Who can read the open channel: fetched the first time the panel asks, and again at the
/// next ask after channels or people changed. Those from before show until then.
pub struct ChannelMembers {
    channel: Option<ChannelId>,
    /// Only those the server just said are the ones who read it now.
    members: Known<Vec<UserDto>>,
    /// Why it couldn't be asked who reads it now, while those from before show.
    not_refreshed: Option<String>,
    /// They may have changed since they were asked for.
    old: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    asks: u64,
}

impl Default for ChannelMembers {
    fn default() -> Self {
        ChannelMembers {
            channel: None,
            members: Known::Unknown,
            not_refreshed: None,
            old: false,
            asks: 0,
        }
    }
}

impl ChannelMembers {
    /// What people are called may have changed.
    pub fn may_be_old(&mut self) {
        self.old = true;
    }

    /// Who reads what may have changed: those here are from before until the server says,
    /// and an answer on its way may be from before too.
    pub fn readers_may_differ(&mut self) {
        self.members.may_be_old();
        self.asks += 1;
        self.old = true;
    }

    /// Who reads `channel` came, asked for before it opened.
    pub fn came(&mut self, channel: ChannelId, people: &[UserDto]) {
        if self.channel == Some(channel) && !self.old {
            self.asks += 1;
            self.members = Known::Here(people.to_vec());
            self.not_refreshed = None;
        }
    }

    /// `channel`'s members as far as they're here; starts fetching them, and redraws the
    /// view (whose cache `slot` finds) when they arrive. `ahead`: were they asked for before
    /// it opened, and who `came` then.
    fn get<V: 'static>(
        &mut self,
        channel: ChannelId,
        client: &ClientHandle,
        rt: &crate::job::Jobs,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ChannelMembers,
        (ahead, came): (Ready, Option<&Vec<UserDto>>),
    ) -> &Known<Vec<UserDto>> {
        if self.channel != Some(channel) {
            self.channel = Some(channel);
            self.members = match (ahead, came) {
                (Ready::Here, Some(now)) => Known::Here(now.clone()),
                // Who could read it when last asked, until the newest is here.
                _ => Known::from_seen(client.remembered_readers(channel)),
            };
            self.not_refreshed = None;
            self.asks += 1;
            self.old = match ahead {
                Ready::No => true,
                Ready::Coming => false,
                Ready::Here => came.is_none(),
            };
        }
        if std::mem::take(&mut self.old) {
            self.asks += 1;
            let this_ask = self.asks;
            let client = client.clone();
            let job = rt.spawn(async move { client.channel_members(channel).await });
            cx.spawn(async move |this, cx| {
                let answer =
                    (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
                let _ = this.update(cx, |view, cx| {
                    let cache = slot(view);
                    if this_ask != cache.asks {
                        return;
                    }
                    let why = answer.as_ref().err();
                    let why = why.map(|e| errors::user_message(e, "the server"));
                    cache.members.answered(answer);
                    cache.not_refreshed = why.filter(|_| cache.members.value().is_some());
                    cx.notify();
                });
            })
            .detach();
        }
        &self.members
    }
}

/// The panel's title: what it's about.
fn title(glyph: Option<Icon>, name: String, t: &Theme) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .children(glyph.map(|glyph| icon(glyph, 14.0, t.colors.muted)))
        .child(div().min_w_0().truncate().child(name))
        .into_any_element()
}

/// The heading over the people: how many of them are here now.
fn people_here(online: usize) -> String {
    match online {
        0 => "People".to_owned(),
        _ => format!("People, {online} online"),
    }
}

/// Who can read a direct conversation, besides you.
fn readers(others: &[UserDto]) -> String {
    let names: Vec<&str> = others.iter().map(|u| u.display_name.as_str()).collect();
    match names.as_slice() {
        [] => "Only you can read it".into(),
        [rest @ .., last] => {
            let mut all = vec!["you"];
            all.extend(rest);
            format!("Only {} and {last} can read it", all.join(", "))
        }
    }
}

/// People who are here first (online, then idle, then busy), then the rest; by name
/// within each.
fn present_first(members: &mut [UserDto], status: impl Fn(&UserDto) -> Status) {
    let rank = |s: Status| match s {
        Status::Online => 0,
        Status::Idle => 1,
        Status::DoNotDisturb => 2,
        // Neither here nor gone: after those who are, before those who aren't.
        Status::Unknown => 3,
        Status::Offline => 4,
    };
    members.sort_by_cached_key(|u| (rank(status(u)), u.display_name.to_lowercase()));
}

/// `list` as people, then apps' bots.
fn people_and_bots(list: Vec<UserDto>) -> (Vec<UserDto>, Vec<UserDto>) {
    list.into_iter().partition(|u| !u.bot)
}

/// Left and right of everything in the panel.
const AROUND: f32 = 20.0;

/// How many pictures a voice room shows before the count.
pub(crate) const STACKED: usize = 3;

impl Shell {
    pub(crate) fn render_details(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        if let Some(channel) = self.channel {
            self.look_at(channel, cx);
        }
        let (title, sections) = match self.current_channel().cloned() {
            Some(ch) => self.channel_details(ch, window, cx),
            None => self.conversation_details(window, cx),
        };
        div()
            .id("inspector")
            .role(Role::Complementary)
            .aria_label("Details")
            .flex_none()
            .w(px(t.layout.inspector_width))
            .h_full()
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(t.layout.header_height))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(px(AROUND))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .children(self.render_newer(cx)),
            )
            .child(
                div()
                    .id("details-body")
                    .flex_1()
                    .min_h_0()
                    .px(px(AROUND))
                    .py(Theme::space(4))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(5))
                    .text_size(px(t.size.body))
                    .children(sections)
                    .scrolls_with(&self.details_scroll, &t),
            )
            .into_any_element()
    }

    /// The panel's title for `ch`, and what's going on there: what it's for, the
    /// agents and what they do, who's in voice, what's pinned, what came lately, what its apps show,
    /// which panels it has and which agents may add some if you say so, and then its people.
    fn channel_details(
        &mut self,
        ch: ChannelSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let t = self.theme;
        let c = t.colors;
        let title = title(Some(voice::channel_icon(&ch)), ch.name.clone(), &t);
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let now = cx.background_executor().now();
        let ahead = self.ahead.ready(ch.id, Part::People, now);
        let ahead = (ahead, self.channel_people.get(&ch.id));
        let members = self
            .channel_members
            .get(ch.id, &client, &rt, cx, |s| &mut s.channel_members, ahead)
            .clone();
        // What changes while there's no connection isn't heard of.
        let now = matches!(members, Known::Here(_)) && self.connection == ConnectionState::Online;
        let not_refreshed = self.channel_members.not_refreshed.clone();
        let not_refreshed = not_refreshed
            .map(|why| problem(format!("Couldn't check who can read it now. {why}"), &t));
        let topic = (!ch.topic.is_empty())
            .then(|| (note(ch.topic.clone(), &t).text_color(c.soft)).into_any_element());
        let people_known = members.value().is_some();
        let mut agents = None;
        let people = match members {
            Known::Unknown => section_label("People", &t).into_any_element(),
            Known::Failed(why) => div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(section_label("People", &t))
                .child(problem(why, &t))
                .into_any_element(),
            Known::Seen(list) | Known::Here(list) => {
                let (theirs, others) = self.render_people(list, window, cx);
                agents = theirs;
                others
            }
        };
        let private = (ch.kind != ChannelKind::Public).then(|| {
            let says = match people_known {
                true if now => "Private: only the people here can read it.",
                true => "Private: who could read it when last seen.",
                false => "Private: not everyone here can read it.",
            };
            div()
                .id("details-private")
                .role(Role::Label)
                .aria_value(says)
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(says)
                .into_any_element()
        });
        let mut sections: Vec<AnyElement> = topic.into_iter().collect();
        sections.extend(agents);
        sections.extend(self.render_rooms_alive(cx));
        sections.extend(self.render_pinned(cx));
        sections.extend(self.render_found(cx));
        sections.extend(self.render_widgets(cx));
        sections.extend(self.render_panels_kept(ch.id, cx));
        sections.extend(self.render_tab_agents(ch.id, cx));
        sections.extend(private);
        sections.extend(not_refreshed.map(IntoElement::into_any_element));
        sections.push(people);
        (title, sections)
    }

    /// The same for the open conversation, if one is.
    fn conversation_details(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let t = self.theme;
        let open = self
            .channel
            .and_then(|id| self.directs.iter().find(|d| d.id == id));
        let Some(direct) = open.cloned() else {
            return (title(None, "Details".to_owned(), &t), Vec::new());
        };
        let mut sections: Vec<AnyElement> = self.render_pinned(cx).into_iter().collect();
        sections.extend(self.render_found(cx));
        sections.push(
            (note(readers(&direct.others), &t).text_size(px(t.size.small))).into_any_element(),
        );
        let mut people = direct.others.clone();
        people.push(self.client.user());
        let (agents, others) = self.render_people(people, window, cx);
        sections.extend(agents);
        sections.push(others);
        (title(None, conversation_name(&direct.others), &t), sections)
    }

    /// The first few of `people`, overlapping, on something in colour `ring`.
    pub(crate) fn render_faces(
        &mut self,
        people: &[UserDto],
        ring: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_stacked(&people[..people.len().min(STACKED)], ring, cx)
    }

    /// All of `people`, overlapping, on something in colour `ring`.
    pub(crate) fn render_stacked(
        &mut self,
        people: &[UserDto],
        ring: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = AvatarSize::Row.px();
        let faces: Vec<AnyElement> = (people.iter().enumerate())
            .map(|(i, u)| {
                let face = div()
                    .relative()
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .when(i > 0, |d| d.ml(px(-6.0)))
                    .child(self.render_avatar(u, size, cx));
                cut::from(face, ring, 2.0).into_any_element()
            })
            .collect();
        div().flex_none().flex().children(faces).into_any_element()
    }

    /// Everyone who can read the open channel or conversation: the agents, if some are there, and
    /// the people with the apps under them. The apps make room when the people before them grow in
    /// number, or close up.
    fn render_people(
        &mut self,
        list: Vec<UserDto>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, AnyElement) {
        let (people, bots) = people_and_bots(list);
        let split = self.agents_and_apps(bots, cx);
        // Another channel's groups, and those that were known only now, stand where they are.
        let (here, known) = (self.channel, split.is_some());
        let (agents, apps) = split.unwrap_or_default();
        let agents = (known.then(|| self.render_agents(agents, window, cx))).flatten();
        let groups = [
            Some(self.render_persons(people, window, cx)),
            self.render_apps(apps, window, cx),
        ];
        let gliding = Gliding::default();
        let group = |(nth, group): (usize, Option<AnyElement>)| {
            let id = format!("details-group-{nth}-{known}-{here:?}");
            Some(gliding.pushed(SharedString::from(id).into(), nth, group?))
        };
        let others = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(gliding.top_mark())
            .children(groups.into_iter().enumerate().filter_map(group));
        (agents, others.into_any_element())
    }

    /// The people, those here first, with their status on their picture.
    fn render_persons(
        &mut self,
        mut list: Vec<UserDto>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        present_first(&mut list, |u| self.client.status_of(u.id));
        // Who is speaking shows here while this is the voice channel your call is in.
        let my_call_here = self.client.my_voice_channel().is_some()
            && self.current_channel().map(|ch| ch.id) == self.client.my_voice_channel();
        let online = (list.iter())
            .filter(|u| {
                let status = self.client.status_of(u.id);
                !matches!(status, Status::Offline | Status::Unknown)
            })
            .count();
        // No event says that one ended.
        let ends = list
            .iter()
            .filter_map(|u| self.client.status_text_of(u.id)?.clear_at);
        self.details_sentence_ends.follow(ends.min(), cx);
        let list: Rc<[UserDto]> = list.into();
        let ids = list.iter().map(|u| u.id).collect();
        self.details_people.tells_apart(list.iter());
        self.details_people.show(ids, &self.focus, window, cx);
        // Lent out, as a picture may have to be asked for while they're drawn.
        let people = self.details_people.clone();
        let rows: Vec<AnyElement> = (list.iter().enumerate())
            .map(|(at, user)| {
                let person = Person::new(user)
                    .status(self.client.status_of(user.id), t.colors.sidebar)
                    .doing(self.at_now(user.id));
                let id = SharedString::from(format!("details-person-{}", user.id));
                let row = people.row(at, id, person, window, &t, |person| {
                    self.dress_person(person, user, my_call_here, cx)
                });
                let (person, menu_for, name) = (user.clone(), user.clone(), user.username.clone());
                row.debug_selector(move || format!("details-person-{name}"))
                    .map(|d| opens_card(d, user, cx))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        let opener = Opener::DetailsPanel;
                        this.listed_person_clicked(person.clone(), opener, click, window, cx)
                    }))
                    // Their menu, as on a message's author or a sidebar conversation.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.open_person_menu(menu_for.clone(), press, window, cx)
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        let shown = list.clone();
        let hears =
            move |this: &mut Self, key: PeopleKey, window: &mut Window, cx: &mut Context<Self>| {
                this.details_person_key(&shown, key, window, cx)
            };
        let rows = people
            .frame("details-members", "People", window, cx, hears)
            .children(rows);
        let all = match online {
            0 => format!("None of {} online", list.len()),
            _ => format!("{online} of {} online", list.len()),
        };
        let title = section_label(people_here(online), &t)
            .id("details-people-here")
            .role(Role::Label)
            .aria_value(SharedString::from(all.clone()))
            .tip(Tooltip::builder(all, t));
        listed(title, rows)
    }

    /// What someone is at: the voice channel they're in, else what they wrote themselves, else
    /// how they're shown. Online and offline need no word: their picture says it.
    fn at_now(&self, user: UserId) -> Option<Doing> {
        let room = self.client.voice_channel_of(user).and_then(|room| {
            let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
            channels.find(|channel| channel.id == room)
        });
        if let Some(room) = room {
            let word = SharedString::from(format!("In {}", room.name));
            return Some(Doing {
                said: word.clone(),
                word,
            });
        }
        if let Some(wrote) = self.client.status_text_of(user) {
            let said = Sentence::line_of(&wrote, OffsetDateTime::now_utc());
            return Some(Doing {
                word: wrote.text.into(),
                said: said.into(),
            });
        }
        let word = match self.client.status_of(user) {
            how @ (Status::Idle | Status::DoNotDisturb) => status::label(how),
            _ => return None,
        };
        Some(Doing {
            word: word.into(),
            // It's in the line already.
            said: SharedString::default(),
        })
    }

    /// `person`, who is `user`, with their picture and ⋯.
    fn dress_person<'a>(
        &mut self,
        person: Person<'a>,
        user: &UserDto,
        my_call_here: bool,
        cx: &mut Context<Self>,
    ) -> Person<'a> {
        let (t, id) = (self.theme, user.id);
        let level = my_call_here.then(|| self.speaking_level(id, cx)).flatten();
        let picture = crate::voice::speaking_ring(
            self.render_avatar(user, AvatarSize::Beside.px(), cx)
                .into_any_element(),
            AvatarSize::Beside.px(),
            level,
            self.voice_ring(id),
        );
        let under = UnderButton::default();
        let label = format!("Actions for {}", self.details_people.name_of(user));
        let button = IconButton::new(format!("details-more-{id}"), Icon::More, label);
        let (whose, name) = (user.clone(), user.username.clone());
        let more = (button.build(&t))
            .debug_selector(move || format!("details-more-{name}"))
            .relative()
            .child(under.watch())
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let (place, at) = (MenuPlace::Window, under.at());
                this.person_clicked(whose.clone(), place, at, pressed_at(click), window, cx)
            }));
        let is_open = self.person_menu.target().is_some_and(|m| m.user.id == id)
            || self.profile_card.is_of(id);
        (person.picture(picture).face(AvatarSize::Beside))
            .button(more)
            .tucked()
            .chosen(is_open)
    }

    /// A key in the list of people: Enter opens a card, the Menu key a menu.
    fn details_person_key(
        &mut self,
        shown: &[UserDto],
        key: PeopleKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(asked) = self.details_people.hears(key, window, cx) else {
            return;
        };
        let (Asked::Press(id, _) | Asked::Menu(id, _)) = asked;
        let Some(user) = shown.iter().find(|u| u.id == id).cloned() else {
            return;
        };
        match asked {
            Asked::Press(_, click) => {
                self.toggle_profile_card(user, Opener::DetailsPanel, &click, window, cx)
            }
            Asked::Menu(_, at) => {
                self.open_person_menu_at(user, at.bottom_left(), window, cx);
            }
        }
    }
}

/// A list under its `title`.
fn listed(title: impl IntoElement, rows: gpui::Stateful<gpui::Div>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(title)
        .child(rows)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.to_owned(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn a_conversation_says_who_can_read_it() {
        assert_eq!(readers(&[user("Bob")]), "Only you and Bob can read it");
        assert_eq!(
            readers(&[user("Bob"), user("Carol")]),
            "Only you, Bob and Carol can read it"
        );
        assert_eq!(readers(&[]), "Only you can read it");
    }

    #[test]
    fn the_people_s_heading_says_how_many_are_here() {
        assert_eq!(people_here(2), "People, 2 online");
        assert_eq!(people_here(0), "People");
    }

    #[test]
    fn apps_are_listed_apart_from_people() {
        let mut dice = user("Dice");
        dice.bot = true;
        let (people, bots) = people_and_bots(vec![user("Bob"), dice.clone(), user("Ann")]);
        let names = |v: &[UserDto]| v.iter().map(|u| u.display_name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&people), ["Bob", "Ann"]);
        assert_eq!(bots, [dice]);
        assert!(people_and_bots(vec![user("Bob")]).1.is_empty());
    }

    #[test]
    fn people_who_are_here_come_first_then_by_name() {
        let mut people = vec![
            user("zoe"),
            user("Bob"),
            user("alice"),
            user("Carol"),
            user("dave"),
        ];
        let status = |u: &UserDto| match u.display_name.as_str() {
            "zoe" | "Carol" => Status::Online,
            "dave" => Status::Idle,
            _ => Status::Offline,
        };
        present_first(&mut people, status);
        let names: Vec<_> = people.iter().map(|u| u.display_name.as_str()).collect();
        assert_eq!(names, ["Carol", "zoe", "dave", "alice", "Bob"]);
    }
}
