//! How the page looks: a card for who sees the channel, and one for each thing only some may
//! do there. Built from the kit (`crate::ui`), as the Roles page is.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Toggled, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{ChannelMedium, ChannelUse, MAX_ROLES_PER_USE, RoleId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use super::draft::{self, Draft};
use super::{AccessEvent, AccessPage, Here};
use crate::blocking::shown_name;
use crate::form;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::role_look::{glyph, ink};
use crate::segmented::{segment, segmented};
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::card_parts::{framed, group, person_pill, small_button};
use crate::ui::focus::{reachable, says_disabled};
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::{follow_within, in_view};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::save_bar::{SaveBarIds, save_bar};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::waiting::loading;
use crate::ui::way_back::{self, GoBack, back_button, out_of};

/// How high the cards are before they scroll.
const CARDS_HIGH: Pixels = px(460.0);

/// How many people to add are offered before a name is typed further.
const SHOWN_CHOICES: usize = 8;

/// The title, icon and words of a use's card.
struct About {
    title: &'static str,
    icon: Icon,
    /// Under the title.
    says: &'static str,
}

fn about(what: ChannelUse) -> About {
    let (title, icon, says) = match what {
        ChannelUse::Post => (
            "Who can post",
            Icon::Message,
            "Messages, threads, files, polls and events. Whoever sees it can read and react",
        ),
        ChannelUse::Commands => (
            "Who can use app commands",
            Icon::Apps,
            "Only for those who can post, too",
        ),
        ChannelUse::Join => ("Who can join", Icon::Voice, "Come in and listen"),
        ChannelUse::Speak => ("Who can speak", Icon::Mic, "The others only listen"),
        ChannelUse::Share => (
            "Who can share",
            Icon::Share,
            "A screen, a window or a terminal",
        ),
        ChannelUse::Camera => ("Who can turn their camera on", Icon::Camera, "Be seen"),
        ChannelUse::Unknown => ("Something newer", Icon::Info, "Update YAPP to change it"),
    };
    About { title, icon, says }
}

impl Render for AccessPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = format!("Who can see and use #{}", self.target.name).into();
        let cards = match &self.here {
            Remote::Loading => vec![loading("Loading…", &t).small().into_any_element()],
            Remote::Failed(why) => {
                let retry =
                    retry_button("access-retry", &t).on_click(cx.listener(|this, _, _, cx| {
                        this.here = Remote::Loading;
                        this.reload(cx);
                        cx.notify();
                    }));
                vec![load_failed(why.clone(), retry, &t).into_any_element()]
            }
            Remote::Loaded(here) => {
                let here = here.clone();
                self.render_cards(&here, cx)
            }
        };
        form::trap_focus(div().id("channel-access"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(560.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .on_action(cx.listener(|_, _: &GoBack, _, cx| cx.emit(AccessEvent::Back)))
            .child(in_view("access-top", self.render_header(title, cx)))
            .children(notice_line("access-notice", self.notice.clone(), &t))
            .child(in_view(
                "access-cards-part",
                div()
                    .on_children_prepainted(follow_within(&self.scroll))
                    .id("access-cards")
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    // Never higher than what's seen of the dialog in a low window.
                    .max_h(CARDS_HIGH.min(window.viewport_size().height - px(48.0)))
                    // The scrollbar is beside the cards.
                    .mr(-Theme::space(4))
                    .pr(Theme::space(4))
                    .children(
                        (cards.into_iter().enumerate())
                            .map(|(at, card)| in_view(("access-card", at), card)),
                    )
                    .scrolls_with(&self.scroll, &t),
            ))
            .children((self.render_save_bar(cx)).map(|bar| in_view("access-save-part", bar)))
    }
}

impl AccessPage {
    /// "[‹] Edit channel / Who can see and use #general".
    fn render_header(&self, title: SharedString, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let to = "Edit channel";
        let back = back_button("access-back", to, Some(keys::BACK.here(cx)), &t);
        let go = cx.listener(|_, _, _, cx| cx.emit(AccessEvent::Back));
        div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.title))
            .child(out_of(back, to, go, &t))
            .child(way_back::inside(&t))
            .child(
                div()
                    .id("access-here")
                    .role(Role::Heading)
                    .aria_label(title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                icon_button("access-close", Icon::Close, "Close (Esc)", &t)
                    .focusable()
                    .flex_none()
                    .mr(px(-form::ICON_INSET))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AccessEvent::Close))),
            )
    }

    fn render_cards(&self, here: &Here, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let chosen = self.chosen(here);
        let mut cards = vec![self.render_seeing(here, &chosen, cx)];
        for what in draft::cards(self.target.medium) {
            cards.push(self.render_use(what, here, &chosen, cx));
        }
        if self.target.medium == ChannelMedium::Voice {
            cards.push(self.render_voice_fold(&chosen, cx));
            if self.voice_unfolded {
                let voice = draft::VOICE.into_iter();
                cards.extend(voice.map(|what| self.render_use(what, here, &chosen, cx)));
            }
        }
        cards
    }

    // ---- who sees it ---------------------------------------------------------------------

    fn render_seeing(&self, here: &Here, chosen: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // What happened in a private channel, a reaction or an answer too, isn't shown to
        // everyone afterwards.
        let stays_closed = !here.access.everyone && !here.access.may_open;
        let choice = |id: &'static str, label: &'static str, everyone: bool| {
            let may = !(everyone && stays_closed);
            let chosen = chosen.everyone == everyone;
            segment(id, label, chosen, &t)
                .when(!may, |d| says_disabled(d).opacity(0.5).cursor_default())
                .when(may, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|d| d.set_everyone(everyone), cx);
                    }))
                })
        };
        let strip = segmented("access-seen-by", "Who can see it", &t)
            .child(choice("access-everyone", "Everyone in the workspace", true))
            .child(choice("access-some", "Only some", false));
        let losing = self.losing(here, chosen);
        let warns = (losing > 0).then(|| {
            let people = match losing {
                1 => "1 person".to_owned(),
                n => format!("{n} people"),
            };
            format!("Closes it to {people} who can see it now.")
        });
        let closed = (!chosen.everyone).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(stays_closed.then(|| {
                    helper_text(
                        "It stays private: something has happened here since it was closed, or \
                         it was private from the start.",
                        &t,
                    )
                }))
                .child(helper_text("Everyone with one of these roles:", &t))
                .child(self.render_roles(None, here, &chosen.roles, cx))
                .child(self.render_people(here, chosen, cx))
                .children(warns.map(|says| {
                    div()
                        .id("access-closes")
                        .role(Role::Status)
                        .aria_label(SharedString::from(says.clone()))
                        .text_color(t.colors.warning)
                        .child(says)
                }))
        });
        group("Who can see it", &t)
            .gap(Theme::space(3))
            .child(strip)
            .children(closed)
            .into_any_element()
    }

    /// The people in by name, and more to add.
    fn render_people(&self, here: &Here, chosen: &Draft, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let by_name = Self::by_name(here, chosen);
        let me = self.client.user_id();
        let pills: Vec<_> = (by_name.iter())
            .map(|person| {
                let (id, who) = (person.id, shown_name(person).to_owned());
                // Leaving is in the channel's own menu; an app's bot goes with its app.
                let may = id != me && !person.bot && !self.moving.contains(&id);
                let take = may.then(|| {
                    small_button(format!("access-out-{id}"), format!("Take {who} out"), &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.take_out(id, cx)))
                        .child(icon(Icon::Close, 12.0, t.colors.muted))
                });
                person_pill(who, take, &t)
            })
            .collect();
        let typed = self.add.read(cx).text().trim().to_lowercase();
        let named = |m: &&MemberDto| {
            let names = [shown_name(&m.user).to_lowercase(), m.user.username.clone()];
            names.iter().any(|n| n.contains(&typed))
        };
        let others = (here.people.iter())
            .filter(|m| m.user.id != me && by_name.iter().all(|p| p.id != m.user.id))
            .filter(named);
        // The whole workspace isn't laid out before anything is typed.
        let shown = if typed.is_empty() { 0 } else { SHOWN_CHOICES };
        let choices: Vec<_> = others
            .take(shown)
            .map(|m| {
                let (id, who) = (m.user.id, shown_name(&m.user).to_owned());
                small_button(format!("access-in-{id}"), format!("Add {who}"), &t)
                    .px(px(8.0))
                    .py(px(3.0))
                    .border_1()
                    .border_dashed()
                    .border_color(t.colors.line)
                    .on_click(cx.listener(move |this, _, _, cx| this.add(id, cx)))
                    .child(icon(Icon::Add, 12.0, t.colors.muted))
                    .child(who)
            })
            .collect();
        let nobody = (choices.is_empty() && !typed.is_empty())
            .then(|| helper_text("Nobody by that name who isn't in it.", &t));
        let when = match Self::is_closed(here) {
            true => "And these people, added by name. Adding someone counts at once.",
            false => "And you, with these people, added by name:",
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(helper_text(when, &t))
            .child(wrapped().children(pills))
            .child(framed(self.add.clone(), &t))
            .child(wrapped().children(choices).children(nobody))
    }

    // ---- what only some may do -------------------------------------------------------------

    fn render_use(
        &self,
        what: ChannelUse,
        here: &Here,
        chosen: &Draft,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let about = about(what);
        let limit = chosen.limit(what);
        let key = what.as_str();
        let choice =
            |label: &'static str, limited: bool| {
                let id = SharedString::from(format!("access-{key}-{limited}"));
                segment(id, label, limit.is_some() == limited, &t).on_click(cx.listener(
                    move |this, _, _, cx| this.change(|d| d.set_limited(what, limited), cx),
                ))
            };
        let strip = segmented(SharedString::from(format!("access-{key}")), about.title, &t)
            .child(choice("Everyone who sees it", false))
            .child(choice("Only some roles", true));
        let roles = limit.map(|roles| {
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(self.render_roles(Some(what), here, roles, cx))
                .child(helper_text(
                    match roles.is_empty() {
                        true => "No role yet: only admins and the owner.",
                        false => "Admins and the owner always can.",
                    },
                    &t,
                ))
        });
        group(about.title, &t)
            .gap(Theme::space(2))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(about.icon, 16.0, t.colors.muted))
                    .child(helper_text(about.says, &t)),
            )
            .child(strip)
            .children(roles)
            .into_any_element()
    }

    /// Shows a voice room's own cards, or folds them away.
    fn render_voice_fold(&self, chosen: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let open = self.voice_unfolded;
        let limited = draft::VOICE.iter().filter(|u| chosen.limit(**u).is_some());
        let count: SharedString = match limited.count() {
            0 => "Everyone who sees it".into(),
            n => format!("{n} limited").into(),
        };
        div()
            .id("access-voice")
            .role(Role::Button)
            .aria_label(SharedString::from(format!("In the voice room. {count}")))
            .aria_expanded(open)
            .map(reachable)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .p(Theme::space(2))
            .rounded(px(t.radius.md))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.bg(c.hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.voice_unfolded = !this.voice_unfolded;
                cx.notify();
            }))
            .child(icon(Icon::Voice, 16.0, c.muted))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child("In the voice room"),
            )
            .child(div().text_color(c.muted).child(count))
            .child(icon(
                if open { Icon::Fold } else { Icon::Unfold },
                14.0,
                c.muted,
            ))
            .into_any_element()
    }

    /// The roles to pick from, for `what` or for seeing it.
    fn render_roles(
        &self,
        what: Option<ChannelUse>,
        here: &Here,
        listed: &[RoleId],
        cx: &mut Context<Self>,
    ) -> Div {
        let full = listed.len() >= MAX_ROLES_PER_USE;
        let chips = Self::offered(here, listed, what).into_iter().map(|role| {
            let on = listed.contains(&role.id);
            let id = role.id;
            let flip = (on || !full)
                .then(|| cx.listener(move |this, _, _, cx| this.change(|d| d.flip(what, id), cx)));
            let key = what.map_or("see", ChannelUse::as_str);
            let chip = role_chip(key, role, on, &self.theme);
            match flip {
                Some(flip) => chip.on_click(flip),
                None => says_disabled(chip).opacity(0.5).cursor_default(),
            }
        });
        let chips: Vec<_> = chips.collect();
        wrapped().children(chips)
    }

    /// Once something is chosen that isn't saved.
    fn render_save_bar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.here.loaded()?;
        self.draft.as_ref()?;
        let ids = SaveBarIds {
            undo: "access-undo",
            save: "access-save",
        };
        let undo = cx.listener(|this, _, window, cx| {
            this.undo(cx);
            this.keep_keys(window, cx);
        });
        let save = cx.listener(|this, _, window, cx| {
            this.save(cx);
            this.keep_keys(window, cx);
        });
        let says = "Not saved yet".to_owned();
        Some(save_bar(ids, says, self.saving, undo, save, &self.theme))
    }
}

/// A role to list for `what`: ticked when it is.
pub(crate) fn role_chip(what: &str, role: &RoleDto, on: bool, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(SharedString::from(format!("access-{what}-{}", role.id)))
        .role(Role::CheckBox)
        .aria_label(SharedString::from(role.name.clone()))
        .aria_toggled(match on {
            true => Toggled::True,
            false => Toggled::False,
        })
        .map(reachable)
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(if on { c.text } else { c.line })
        .when(on, |d| d.bg(c.hover))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(icon(glyph(role.icon).0, 14.0, ink(role.colour, t)))
        .child(role.name.clone())
        .children(on.then(|| icon(Icon::Check, 12.0, c.text)))
}

fn wrapped() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}
