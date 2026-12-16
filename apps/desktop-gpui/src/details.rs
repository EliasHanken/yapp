//! The details panel beside a channel: what the channel is, its topic, and who can
//! read it, with their status.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Status};
use yapp_protocol::http::UserDto;

use crate::icons::icon;
use crate::people::conversation_name;
use crate::remote::Remote;
use crate::shell::Shell;
use crate::status;
use crate::theme::Theme;
use crate::voice;

/// A member's picture in the Members list, in points.
const MEMBER_AVATAR: f32 = 28.0;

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

/// The channel in words, as the panel's first line.
fn describe(kind: ChannelKind, medium: ChannelMedium) -> &'static str {
    match (kind, medium) {
        (ChannelKind::Public, ChannelMedium::Text) => "Public text channel",
        (ChannelKind::Private, ChannelMedium::Text) => "Private text channel",
        (ChannelKind::Public, ChannelMedium::Voice) => "Public voice channel",
        (ChannelKind::Private, ChannelMedium::Voice) => "Private voice channel",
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
        Status::Offline => 3,
    };
    members.sort_by_cached_key(|u| (rank(status(u)), u.display_name.to_lowercase()));
}

impl Shell {
    pub(crate) fn render_details(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let heading = |text: String| {
            div()
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.ink_muted)
                .child(text)
        };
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
            .text_size(px(t.size.small));
        if let Some(ch) = channel {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(1))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(icon(voice::channel_icon(&ch), 14.0, c.ink_muted))
                            .child(ch.name.clone()),
                    )
                    .child(
                        div()
                            .text_color(c.ink_muted)
                            .child(describe(ch.kind, ch.medium)),
                    )
                    .when(!ch.topic.is_empty(), |d| {
                        d.child(div().pt(Theme::space(2)).child(ch.topic.clone()))
                    }),
            );
            body = body.children(self.render_widgets(cx));
            let (client, rt) = (self.client.clone(), self.rt.clone());
            let members = match self
                .channel_members
                .get(ch.id, &client, &rt, cx, |s| &mut s.channel_members)
            {
                Remote::Loading => Remote::Loading,
                Remote::Failed(why) => Remote::Failed(why.clone()),
                Remote::Loaded(list) => Remote::Loaded(list.clone()),
            };
            body = body.child(match members {
                Remote::Loading => div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(heading("Members".into()))
                    .child(div().text_color(c.ink_muted).child("Loading…"))
                    .into_any_element(),
                Remote::Failed(why) => div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(heading("Members".into()))
                    .child(div().text_color(c.danger).child(why))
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
                        .child(div().text_color(c.ink_muted).child(readers(&direct.others))),
                )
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
            .bg(c.surface_side)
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
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Details"),
            )
            .child(body)
            .into_any_element()
    }
}

impl Shell {
    /// "Members · N": everyone who can read the open channel or conversation, people
    /// who are here first, with their status on their picture.
    fn render_people(&mut self, mut list: Vec<UserDto>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        present_first(&mut list, |u| self.client.status_of(u.id));
        // Who is speaking shows here while this is the voice channel your call is in.
        let my_call_here = self.client.my_voice_channel().is_some()
            && self.current_channel().map(|ch| ch.id) == self.client.my_voice_channel();
        let rows: Vec<AnyElement> = list
            .iter()
            .map(|u| {
                let level = my_call_here.then(|| self.speaking_level(u.id)).flatten();
                let picture = crate::voice::speaking_ring(
                    self.render_avatar(u, MEMBER_AVATAR, cx).into_any_element(),
                    MEMBER_AVATAR,
                    level,
                    &t,
                );
                let shown = self.client.status_of(u.id);
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .when(shown == Status::Offline, |d| d.opacity(0.6))
                    .child(status::with_status(
                        picture,
                        MEMBER_AVATAR,
                        shown,
                        c.surface_side,
                        &t,
                    ))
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
            .gap(Theme::space(2))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.ink_muted)
                    .child(format!("Members · {}", list.len())),
            )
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
