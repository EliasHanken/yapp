//! The details panel beside a channel: what's going on there (`rows`, `going_on`), then
//! who can read it: people with their status, then the apps (`apps`). Pressing a person
//! opens their profile card, an app its app card. What kind of channel it is its icon
//! says, and its menu what you hear from it.

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, Status};
use yapp_protocol::http::UserDto;

use crate::ahead::{Part, Ready, opens_card};
use crate::errors;
use crate::icons::{Icon, icon};
use crate::people::conversation_name;
use crate::profile_card::Opener;
use crate::remote::Known;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::focus::reachable;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::voice;

mod apps;
mod going_on;
mod panels;
mod rows;
#[cfg(test)]
mod shell_tests;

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
fn people_here(people: usize, online: usize) -> String {
    match online {
        0 => format!("People · {people}"),
        _ => format!("People · {online} of {people} online"),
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

/// How many pictures a voice room shows before the count.
pub(crate) const STACKED: usize = 3;

impl Shell {
    pub(crate) fn render_details(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        if let Some(channel) = self.channel {
            self.look_at(channel, cx);
        }
        let (title, sections) = match self.current_channel().cloned() {
            Some(ch) => self.channel_details(ch, cx),
            None => self.conversation_details(cx),
        };
        div()
            .id("inspector")
            .role(Role::Complementary)
            .aria_label("Details")
            .flex_none()
            .w(px(t.layout.inspector_width))
            .h_full()
            .bg(c.bg)
            .border_l_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(t.layout.header_height))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(4))
                    .border_b_1()
                    .border_color(c.line)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .children(self.render_newer(cx)),
            )
            .child(
                div()
                    .id("details-body")
                    .flex_1()
                    .min_h_0()
                    .p(Theme::space(4))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(5))
                    .text_size(px(t.size.body))
                    .children(sections)
                    .scrolls(&t),
            )
            .into_any_element()
    }

    /// The panel's title for `ch`, and what's going on there: who's in voice, what it's
    /// for, what's pinned, what came lately, what its apps show, which panels it has if you
    /// may add some, and then its people.
    fn channel_details(
        &mut self,
        ch: ChannelSummary,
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
        let topic = (!ch.topic.is_empty()).then(|| {
            div()
                .text_color(c.soft)
                .child(ch.topic.clone())
                .into_any_element()
        });
        let people_known = members.value().is_some();
        let people = match members {
            Known::Unknown => section_label("People", &t).into_any_element(),
            Known::Failed(why) => div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(section_label("People", &t))
                .child(problem(why, &t))
                .into_any_element(),
            Known::Seen(list) | Known::Here(list) => self.render_people(list, cx),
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
                .aria_label(says)
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(says)
                .into_any_element()
        });
        let mut sections: Vec<AnyElement> = self.render_rooms_alive(cx).into_iter().collect();
        sections.extend(topic);
        sections.extend(self.render_pinned(cx));
        sections.extend(self.render_found(cx));
        sections.extend(self.render_widgets(cx));
        sections.extend(self.render_panels_kept(ch.id, cx));
        sections.extend(private);
        sections.extend(not_refreshed.map(IntoElement::into_any_element));
        sections.push(people);
        (title, sections)
    }

    /// The same for the open conversation, if one is.
    fn conversation_details(&mut self, cx: &mut Context<Self>) -> (AnyElement, Vec<AnyElement>) {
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
            div()
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(readers(&direct.others))
                .into_any_element(),
        );
        let mut people = direct.others.clone();
        people.push(self.client.user());
        sections.push(self.render_people(people, cx));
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
                div()
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .when(i > 0, |d| d.ml(px(-6.0)))
                    .child(self.render_avatar(u, size, cx))
                    .into_any_element()
            })
            .collect();
        div().flex_none().flex().children(faces).into_any_element()
    }

    /// Everyone who can read the open channel or conversation: the people, then the
    /// apps, each group under its own count.
    fn render_people(&mut self, list: Vec<UserDto>, cx: &mut Context<Self>) -> AnyElement {
        let (people, bots) = people_and_bots(list);
        let people = self.render_persons(people, cx);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(people)
            .children(self.render_apps(bots, cx))
            .into_any_element()
    }

    /// The people, those here first, with their status on their picture.
    fn render_persons(&mut self, mut list: Vec<UserDto>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let size = AvatarSize::List;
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
        let rows: Vec<AnyElement> = list
            .iter()
            .enumerate()
            .map(|(ix, u)| {
                let level = my_call_here
                    .then(|| self.speaking_level(u.id, cx))
                    .flatten();
                let picture = crate::voice::speaking_ring(
                    self.render_avatar(u, size.px(), cx).into_any_element(),
                    size.px(),
                    level,
                    self.voice_ring(u.id),
                );
                let shown = self.client.status_of(u.id);
                let person = u.clone();
                let menu_for = u.clone();
                div()
                    .id(("details-person", ix))
                    .debug_selector(|| format!("details-person-{}", u.username))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{}, {}. View profile",
                        u.display_name,
                        status::label(shown)
                    )))
                    .map(reachable)
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .py(px(2.0))
                    .px(Theme::space(1))
                    .mx(-Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .text_color(c.soft)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover).text_color(c.text))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .map(|d| opens_card(d, u, cx))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        let opener = Opener::DetailsPanel;
                        this.listed_person_clicked(person.clone(), opener, click, window, cx)
                    }))
                    // Their menu, as on a message's author or a sidebar conversation; the
                    // keys reach the same actions through the card's More.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.open_person_menu(menu_for.clone(), press, window, cx)
                        }),
                    )
                    .when(shown == Status::Offline, |d| d.opacity(0.6))
                    .child(avatar::with_status(picture, size, shown, c.bg, &t))
                    .child(div().min_w_0().truncate().child(u.display_name.clone()))
                    .into_any_element()
            })
            .collect();
        div()
            .id("details-members")
            .role(Role::List)
            .aria_label("People")
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(section_label(people_here(list.len(), online), &t))
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::UserId;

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
        assert_eq!(people_here(14, 2), "People · 2 of 14 online");
        assert_eq!(people_here(14, 0), "People · 14");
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
