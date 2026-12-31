//! `#123` in a channel that has a repository on GitHub: a link to that issue or pull
//! request, made here from the channel's repository, whoever wrote the message. While the
//! pointer rests on it, a hint says which repository's it is and, once the server knows,
//! its title and state. Drawing one asks nobody anything; only resting on it does.

use gpui::{
    AnyView, App, AppContext as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, Repository};
use yapp_protocol::link_cards::LinkCardDto;

use crate::link_card;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::tooltip;

/// What the numbers in a message mean.
pub(crate) struct Numbers {
    channel: ChannelId,
    pub(crate) repository: Repository,
}

impl Shell {
    /// What `#123` means in `row`: nothing in a channel without a repository, nor in what was
    /// forwarded, whose numbers were about where it was written.
    pub(crate) fn numbers_in(&self, row: &MessageView) -> Option<Numbers> {
        if row.forwarded.is_some() {
            return None;
        }
        let channel = self.channel?;
        let repository = self.client.channel_repository(channel)?;
        Some(Numbers {
            channel,
            repository,
        })
    }

    /// The hint of one of `numbers`.
    pub(crate) fn number_hint(
        &self,
        numbers: &Numbers,
    ) -> impl Fn(u32, &mut Window, &mut App) -> AnyView + 'static {
        let (channel, repository) = (numbers.channel, numbers.repository.to_string());
        let (client, rt, theme) = (self.client.clone(), self.rt.clone(), self.theme);
        move |number, _, cx| {
            let place = format!("{repository} #{number}");
            cx.new(|cx| NumberHint::new(place, theme, (client.clone(), &rt, channel, number), cx))
                .into()
        }
    }
}

struct NumberHint {
    /// "acme/app #123".
    place: String,
    theme: Theme,
    card: Option<LinkCardDto>,
}

impl NumberHint {
    fn new(
        place: String,
        theme: Theme,
        (client, rt, channel, number): (ClientHandle, &crate::job::Jobs, ChannelId, u32),
        cx: &mut Context<Self>,
    ) -> Self {
        let job = rt.spawn(async move { client.number_leads_to(channel, number).await });
        cx.spawn(async move |this, cx| {
            // Without an answer the hint still says where the link goes.
            let Ok(Ok(Some(card))) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.card = Some(card);
                cx.notify();
            });
        })
        .detach();
        NumberHint {
            place,
            theme,
            card: None,
        }
    }
}

impl Render for NumberHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let place = match self.card.as_ref().and_then(link_card::state_word) {
            Some(state) => format!("{} · {state}", self.place),
            None => self.place.clone(),
        };
        let line = |said: String| {
            let words = said.clone();
            div()
                .debug_selector(|| format!("hint: {words}"))
                .child(said)
        };
        let title = self.card.as_ref().map(|card| card.title.clone());
        // Under a title the place is said quietly; without one it's all there is.
        let place = match title {
            Some(_) => line(place)
                .text_size(px(t.size.caption))
                .text_color(t.colors.toast_muted),
            None => line(place),
        };
        tooltip::chip(&t)
            .flex_col()
            .max_w(px(tooltip::WIDEST))
            .child(place)
            .children(title.map(|title| line(title).line_clamp(3)))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, point};
    use time::macros::datetime;
    use yapp_domain::Role;
    use yapp_protocol::forward::ForwardedDto;
    use yapp_protocol::link_cards::{LinkCardKind, LinkCardState};

    use super::*;
    use crate::shell_fixture::{Opened, message, open, person, workspace};

    fn drawn(o: &mut Opened<'_>, what: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
        o.cx.debug_bounds(String::leak(what.to_owned()))
    }

    /// #general of a workspace, with these messages, forwarded or not.
    fn channel<'a>(cx: &'a mut TestAppContext, bodies: &[(&str, bool)]) -> (Opened<'a>, ChannelId) {
        let here = workspace("Gamers", Role::Member, &["general"]);
        let general = here.channels[0].id;
        let ana = person("Ana");
        let messages = bodies.iter().zip(1..).map(|(&(body, forwarded), n)| {
            let mut message = message(general, n, &ana, body);
            message.forwarded = forwarded.then_some(ForwardedDto { from: None });
            message
        });
        let messages = messages.collect();
        let mut o = open(cx, vec![here], messages);
        o.shell(|s, _, cx| s.select_channel(general, cx));
        (o, general)
    }

    fn set(o: &mut Opened<'_>, channel: ChannelId, repository: Option<&str>) {
        let repository = repository.map(|name| Repository::parse(name).expect("a name"));
        o.shell(|s, _, cx| {
            s.client.pretend_repository(channel, repository.as_ref());
            cx.notify();
        });
    }

    /// The pointer comes to rest on `what`.
    fn rest_on(o: &mut Opened<'_>, what: &str) {
        let at = drawn(o, what).expect("drawn").center();
        for x in [1.0, 0.0] {
            let to = at + point(px(x), px(0.0));
            o.cx.simulate_mouse_move(to, None, Modifiers::none());
            o.cx.run_until_parked();
        }
        o.cx.executor().advance_clock(Duration::from_millis(600));
        o.cx.run_until_parked();
    }

    #[gpui::test]
    fn a_number_opens_its_page_only_where_a_repository_was_chosen(cx: &mut TestAppContext) {
        let said = [("Fixed in #12, not `#13`", false), ("About #14", true)];
        let (mut o, general) = channel(cx, &said);
        assert!(drawn(&mut o, "number: 12").is_none(), "no repository");
        set(&mut o, general, Some("acme/app"));
        assert!(drawn(&mut o, "number: 13").is_none(), "in code");
        assert!(drawn(&mut o, "number: 14").is_none(), "forwarded");
        let at = drawn(&mut o, "number: 12").expect("a link").center();
        o.cx.simulate_click(at, Modifiers::none());
        assert_eq!(
            o.cx.opened_url().as_deref(),
            Some("https://github.com/acme/app/issues/12"),
            "at once: nobody else chose where it goes"
        );
        set(&mut o, general, None);
        assert!(drawn(&mut o, "number: 12").is_none(), "taken away again");
    }

    #[gpui::test]
    fn resting_on_a_number_says_its_title_and_state(cx: &mut TestAppContext) {
        let (mut o, general) = channel(cx, &[("#12 and #13", false)]);
        set(&mut o, general, Some("acme/app"));
        let card = LinkCardDto {
            kind: LinkCardKind::PullRequest,
            repo: "acme/app".into(),
            number: 12,
            url: "https://github.com/acme/app/pull/12".into(),
            title: "Make **login** faster".into(),
            state: LinkCardState::Merged,
            as_of: datetime!(2026-12-22 14:05 UTC),
            assignees: Vec::new(),
            workflow: None,
            branch: None,
            name: None,
            author: None,
            lines: None,
            picture: None,
        };
        o.shell(|s, _, _| {
            s.client.pretend_number(general, 12, Some(card));
            s.client.pretend_number(general, 13, None);
        });
        rest_on(&mut o, "number: 12");
        o.run_jobs();
        assert!(drawn(&mut o, "hint: acme/app #12 · Merged").is_some());
        assert!(
            drawn(&mut o, "hint: Make **login** faster").is_some(),
            "a stranger's title is plain text"
        );
        rest_on(&mut o, "number: 13");
        o.run_jobs();
        assert!(drawn(&mut o, "hint: acme/app #12 · Merged").is_none());
        assert!(
            drawn(&mut o, "hint: acme/app #13").is_some(),
            "nothing is known of it, but where it leads"
        );
    }
}
