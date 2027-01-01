//! "Invite people to …" on the page Invites: you choose who the link is for before you copy
//! it, and read for how many people and how long (#864). What's made is `invite_form.rs`'s.

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role as AriaRole, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, div, px,
};
use yapp_domain::Level;

use super::invite_form::{LINK_HOURS, Link, NewPeople, SERVER_INVITE_USES, Who};
use super::{RunPage, RunPanel};
use crate::blocking::shown_name;
use crate::errors;
use crate::form::{choice_card, choice_card_off};
use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::problem::outcome;

/// The choice's name. A friend without an account is told to ask for a link with these words
/// (`invite_offer.rs`, and the server's page for a link), so they have to stay the same.
pub(super) const SOMEONE_NEW: &str = "Someone new to YAPP";
/// The other kind, in the list of open links.
pub(super) const WITH_AN_ACCOUNT: &str = "People with an account";
const HAS_ACCOUNT: &str = "People who already have an account here";
const QUESTION: &str = "Who is the link for?";

impl RunPanel {
    /// Ask the server what you may here, once its page is open and the list of links has
    /// come. The other pages don't need it.
    pub(super) fn ask_who_may(&mut self, cx: &mut Context<Self>) {
        let Some(owner_may) =
            (self.invite_form.owner_may()).filter(|_| self.frame.tab == RunPage::Invites)
        else {
            return;
        };
        let (client, this_load) = (self.client.clone(), self.loads);
        let workspace = self.target.workspace;
        let owner = self.target.standing.level() == Level::Owner;
        let job = (self.rt)
            .spawn(async move { NewPeople::ask(&client, workspace, owner, owner_may).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let said = job.await.unwrap_or(NewPeople::NotSaid);
            let _ = this.update(cx, |this, cx| {
                // After a later load it's asked again.
                if this_load == this.loads {
                    this.invite_form.set_new_people(said);
                    cx.notify();
                }
            });
        }));
    }

    /// The page is opened again: ask what the server didn't say before. Without the list of
    /// links that's for the list to say first.
    pub(super) fn ask_again_who_may(&mut self, cx: &mut Context<Self>) {
        match (self.invite_form.new_people(), self.invite_form.owner_may()) {
            (Some(NewPeople::NotSaid), Some(None)) => self.load(cx),
            (None | Some(NewPeople::NotSaid), _) => self.ask_who_may(cx),
            _ => {}
        }
    }

    pub(super) fn render_making_a_link(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let form = &self.invite_form;
        let link = form.link();
        // What you can choose comes first.
        let order = match form.new_people() {
            Some(_) if !form.offers(Who::New) => [Who::HasAccount, Who::New],
            _ => [Who::New, Who::HasAccount],
        };
        let button = match form.who() {
            Some(Who::New) => "Copy link for someone new",
            Some(Who::HasAccount) => "Copy link for people with an account",
            None => "Copy invite link",
        };
        let limits = link.as_ref().map(|link| {
            let [before, people, after] = link.limits();
            let bold = before.len()..before.len() + people.len();
            let strong = HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                ..HighlightStyle::default()
            };
            let words = SharedString::from([before, people, after].concat());
            div()
                .id("invite-limits")
                .role(AriaRole::Note)
                .aria_label(words.clone())
                .px(Theme::space(3))
                .py(Theme::space(2))
                .rounded(px(t.radius.md))
                .bg(c.hover)
                .child(StyledText::new(words).with_highlights([(bold, strong)]))
        });
        // An invite of whoever runs the server names no channel.
        let opens_in = (link != Some(Link::Server)).then(|| {
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(div().text_color(c.muted).child("Opens in"))
                .child(self.landing_picker.clone())
        });
        let title = format!("Invite people to {}", self.target.workspace_name);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .id("invite-title")
                    .role(AriaRole::Heading)
                    .aria_label(title.clone())
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .id("invite-who")
                    .role(AriaRole::RadioGroup)
                    .aria_label(QUESTION)
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(div().text_color(c.muted).child(QUESTION))
                    .children(order.map(|who| self.render_choice(who, cx))),
            )
            .children(limits)
            .children(opens_in)
            .child(
                div().flex().child(
                    button::primary_button("copy-join-link", button, link.is_some(), &t)
                        .debug_selector(|| "copy-join-link".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.copy_invite_link(cx))),
                ),
            )
            .children(self.invite_note.clone().map(|r| outcome(r, &t)))
            .into_any_element()
    }

    fn render_choice(&self, who: Who, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (id, glyph, title) = match who {
            Who::New => ("invite-someone-new", Icon::AddFriend, SOMEONE_NEW),
            Who::HasAccount => ("invite-has-account", Icon::Members, HAS_ACCOUNT),
        };
        let says = self.about_choice(who).into();
        if !self.invite_form.offers(who) {
            return choice_card_off(id, glyph, title, says, &t).into_any_element();
        }
        let chosen = self.invite_form.who() == Some(who);
        choice_card(id, glyph, title, says, chosen, &t)
            .debug_selector(|| id.to_owned())
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.invite_form.pick(who) {
                    // It's about a link of the other kind, maybe.
                    this.invite_note = None;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// What a link for `who` does, or whom to ask for one.
    fn about_choice(&self, who: Who) -> String {
        let here = &self.target.workspace_name;
        if who == Who::HasAccount {
            return "They sign in and join. The link doesn't work for anybody else.".into();
        }
        match self.invite_form.new_people() {
            None => "Asking the server whether you can make these links…".into(),
            Some(NewPeople::AsOwner | NewPeople::AsServer) => {
                format!("They make an account with the link, and are in {here} at once.")
            }
            Some(NewPeople::AskOwner) => match self.owner_name() {
                Some(owner) => format!(
                    "You can't make these links here. Ask {owner}, who owns {here}, for one."
                ),
                None => {
                    format!("You can't make these links here. Ask whoever owns {here} for one.")
                }
            },
            // Who that is isn't shown to people, so it isn't here either.
            Some(NewPeople::AskServer) => {
                "You can't make these links here. Ask whoever runs this server for one.".into()
            }
            Some(NewPeople::NotSaid) => {
                "The server didn't say whether you can make these links. Try again in a moment."
                    .into()
            }
        }
    }

    /// The workspace's owner, as its members see them.
    fn owner_name(&self) -> Option<String> {
        let members = match (self.members.loaded(), &self.seen) {
            (Some(members), _) => members,
            (None, Some(seen)) => &seen.members,
            (None, None) => return None,
        };
        let owner = members.iter().find(|m| m.stands_at() == Level::Owner)?;
        Some(shown_name(&owner.user).to_owned())
    }

    /// Make the link the form describes and put it on the clipboard (it is never shown
    /// or kept).
    pub(super) fn copy_invite_link(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.invite_form.link() else {
            return;
        };
        // The channel may have gone since it was picked: never make a link to nowhere.
        if link != Link::Server && !self.refresh_landing_choices(cx) {
            cx.notify();
            return;
        }
        let (client, ws) = (self.client.clone(), self.target.workspace);
        let note = link.copied_note();
        let job = self.rt.spawn(async move {
            match link {
                Link::Workspace(invite) => client.create_workspace_invite(ws, &invite).await,
                Link::Server => {
                    (client.create_invite(Some(ws), SERVER_INVITE_USES, LINK_HOURS)).await
                }
            }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let created = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_note = Some(match created {
                    Ok(Ok(created)) => {
                        let local = crate::settings::local_link_note(&created.link);
                        cx.write_to_clipboard(ClipboardItem::new_string(created.link));
                        Ok(format!("{note}{local}"))
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load(cx);
                cx.notify();
            });
        }));
    }
}
