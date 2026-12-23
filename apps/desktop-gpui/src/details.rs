//! The details panel beside a channel: its facts as key and value (type, topic,
//! members, notifications), then who can read it: people with their status, then the
//! apps (`apps`). Pressing a person opens their profile card, an app its app card.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Status};
use yapp_protocol::http::UserDto;

use crate::channel_menu::Notify;
use crate::icons::icon;
use crate::people::conversation_name;
use crate::profile_card::Opener;
use crate::remote::Remote;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::focus::reachable;
use crate::ui::problem::problem;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;
use crate::voice;

mod apps;

/// Who can read the open channel: fetched the first time the panel asks, and forgotten
/// when channels or people change so the next ask fetches again.
pub struct ChannelMembers {
    channel: Option<ChannelId>,
    members: Remote<Vec<UserDto>>,
}

impl Default for ChannelMembers {
    fn default() -> Self {
        ChannelMembers {
            channel: None,
            members: Remote::Loading,
        }
    }
}

impl ChannelMembers {
    pub fn forget(&mut self) {
        self.channel = None;
    }

    /// `channel`'s members as far as they're here; starts fetching them, and redraws the
    /// view (whose cache `slot` finds) when they arrive.
    fn get<V: 'static>(
        &mut self,
        channel: ChannelId,
        client: &ClientHandle,
        rt: &tokio::runtime::Handle,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ChannelMembers,
    ) -> &Remote<Vec<UserDto>> {
        if self.channel != Some(channel) {
            self.channel = Some(channel);
            self.members = Remote::Loading;
            let client = client.clone();
            let job = rt.spawn(async move { client.channel_members(channel).await });
            cx.spawn(async move |this, cx| {
                let result = Remote::from_result(job.await);
                let _ = this.update(cx, |view, cx| {
                    let cache = slot(view);
                    // A newer ask (another channel, or after a change) owns the cache.
                    if cache.channel == Some(channel) && matches!(cache.members, Remote::Loading) {
                        cache.members = result;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        &self.members
    }
}

/// The channel in words, as the panel's first line. Kinds and media this build doesn't
/// know never reach the sidebar (client-core leaves them out); were one to, it reads as
/// the plainest, most private channel.
fn describe(kind: ChannelKind, medium: ChannelMedium) -> &'static str {
    use ChannelKind::{Private, Public};
    use ChannelMedium::{Text, Voice};
    match (kind, medium) {
        (Public, Text | ChannelMedium::Unknown) => "Public text channel",
        (Private | ChannelKind::Unknown, Text | ChannelMedium::Unknown) => "Private text channel",
        (Public, Voice) => "Public voice channel",
        (Private | ChannelKind::Unknown, Voice) => "Private voice channel",
        (Public, ChannelMedium::Forum) => "Public forum",
        (Private | ChannelKind::Unknown, ChannelMedium::Forum) => "Private forum",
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

/// What notifications you get from a conversation, in words (a channel's are
/// [`Notify::label`]).
fn direct_notify_label(muted: bool) -> &'static str {
    match muted {
        true => "Nothing",
        false => "All messages",
    }
}

/// How many pictures the Members line shows before the count.
const STACKED: usize = 3;

impl Shell {
    pub(crate) fn render_details(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let channel = self.current_channel().cloned();
        let mut body = div()
            .id("details-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(Theme::space(4))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.body));
        let divider = || div().h(px(1.0)).bg(c.line);
        if let Some(ch) = channel {
            let (client, rt) = (self.client.clone(), self.rt.clone());
            let members = match self
                .channel_members
                .get(ch.id, &client, &rt, cx, |s| &mut s.channel_members)
            {
                Remote::Loading => Remote::Loading,
                Remote::Failed(why) => Remote::Failed(why.clone()),
                Remote::Loaded(list) => Remote::Loaded(list.clone()),
            };
            let count = match &members {
                Remote::Loaded(list) => self.member_stack(list, cx),
                Remote::Loading => div()
                    .text_color(c.muted)
                    .child("Loading…")
                    .into_any_element(),
                Remote::Failed(_) => div()
                    .text_color(c.muted)
                    .child("Unknown")
                    .into_any_element(),
            };
            let topic = match ch.topic.is_empty() {
                true => div().text_color(c.muted).child("None"),
                false => div().child(ch.topic.clone()),
            };
            body = body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(1))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon(voice::channel_icon(&ch), 14.0, c.muted))
                        .child(div().min_w_0().truncate().child(ch.name.clone())),
                )
                .child(
                    property_list(&t)
                        .child(property_row("Type", describe(ch.kind, ch.medium), &t))
                        .child(property_row("Topic", topic, &t))
                        .child(property_row("Members", count, &t))
                        .child(property_row("Notify", Notify::of(ch.muted).label(), &t)),
                )
                .children(self.render_widgets(cx))
                .child(divider())
                .child(match members {
                    Remote::Loading => section_label("Members", &t).into_any_element(),
                    Remote::Failed(why) => div()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .child(section_label("Members", &t))
                        .child(problem(why, &t))
                        .into_any_element(),
                    Remote::Loaded(list) => self.render_people(list, cx),
                });
        } else if let Some(direct) = self
            .channel
            .and_then(|id| self.directs.iter().find(|d| d.id == id))
            .cloned()
        {
            body = body
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(conversation_name(&direct.others)),
                        )
                        .child(div().text_color(c.muted).child(readers(&direct.others))),
                )
                .child(property_list(&t).child(property_row(
                    "Notify",
                    direct_notify_label(direct.muted),
                    &t,
                )))
                .child(divider())
                .child({
                    let mut people = direct.others.clone();
                    people.push(self.client.user());
                    self.render_people(people, cx)
                });
        }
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
                    .px(Theme::space(4))
                    .border_b_1()
                    .border_color(c.line)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Details"),
            )
            .child(body)
            .into_any_element()
    }

    /// The first few members' pictures, overlapping, then how many there are.
    fn member_stack(&mut self, list: &[UserDto], cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let size = AvatarSize::Row.px();
        let ring = t.colors.bg;
        let faces: Vec<AnyElement> = list
            .iter()
            .take(STACKED)
            .enumerate()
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
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(div().flex().children(faces))
            .child(list.len().to_string())
            .into_any_element()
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

    /// "Members · N": the people, here first, with their status on their picture.
    fn render_persons(&mut self, mut list: Vec<UserDto>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let size = AvatarSize::List;
        present_first(&mut list, |u| self.client.status_of(u.id));
        // Who is speaking shows here while this is the voice channel your call is in.
        let my_call_here = self.client.my_voice_channel().is_some()
            && self.current_channel().map(|ch| ch.id) == self.client.my_voice_channel();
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
                    .on_click(cx.listener(move |this, click, window, cx| {
                        let opener = Opener::DetailsPanel;
                        this.toggle_profile_card(person.clone(), opener, click, window, cx)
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
            .aria_label("Members")
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(section_label(format!("Members · {}", list.len()), &t))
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
    fn notifications_are_described_in_words() {
        assert_eq!(Notify::of(false).label(), "Mentions and unread count");
        assert_eq!(Notify::of(true).label(), "Mentions only");
        assert_eq!(direct_notify_label(false), "All messages");
        assert_eq!(direct_notify_label(true), "Nothing");
    }

    #[test]
    fn a_channel_is_described_in_words() {
        assert_eq!(
            describe(ChannelKind::Public, ChannelMedium::Text),
            "Public text channel"
        );
        assert_eq!(
            describe(ChannelKind::Private, ChannelMedium::Text),
            "Private text channel"
        );
        assert_eq!(
            describe(ChannelKind::Public, ChannelMedium::Voice),
            "Public voice channel"
        );
        assert_eq!(
            describe(ChannelKind::Private, ChannelMedium::Voice),
            "Private voice channel"
        );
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
