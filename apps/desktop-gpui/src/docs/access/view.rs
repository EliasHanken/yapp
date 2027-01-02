//! How the dialog looks: a card for who sees the doc and one for who changes it.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{DocChangers, MAX_ROLES_PER_USE, UserId};
use yapp_protocol::http::{MemberDto, UserDto};
use yapp_protocol::roles::{BuiltInRole, RoleDto};

use super::draft::{Draft, What};
use super::{AccessEvent, DocAccess, Here};
use crate::blocking::shown_name;
use crate::channel_access::role_chip;
use crate::form;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::card_parts::{framed, group, person_pill, small_button};
use crate::ui::focus::says_disabled;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::{follow_within, in_view};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::save_bar::{SaveBarIds, save_bar};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::waiting::loading;

/// How high the cards are before they scroll.
const CARDS_HIGH: Pixels = px(460.0);

/// How many people to add are offered before a name is typed further.
const SHOWN_CHOICES: usize = 8;

impl Render for DocAccess {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let (t, c) = (self.theme, self.theme.colors);
        let title = format!("Who can see and change {}", self.target.doc.title);
        let title = SharedString::from(title);
        let cards = match &self.here {
            Remote::Loading => vec![loading("Loading…", &t).small().into_any_element()],
            Remote::Failed(why) => {
                let retry =
                    retry_button("doc-access-retry", &t).on_click(cx.listener(|this, _, _, cx| {
                        this.here = Remote::Loading;
                        this.load(cx);
                        cx.notify();
                    }));
                vec![load_failed(why.clone(), retry, &t).into_any_element()]
            }
            Remote::Loaded(here) => {
                let here = here.clone();
                let draft = self.draft(&here);
                vec![
                    self.render_seeing(&here, &draft, cx),
                    self.render_changing(&here, &draft, cx),
                    helper_text("The owner and admins always see and change every doc.", &t)
                        .into_any_element(),
                ]
            }
        };
        let header = div()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.title))
            .child(
                div()
                    .id("doc-access-title")
                    .role(Role::Heading)
                    .aria_label(title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            )
            .child(
                icon_button("doc-access-close", Icon::Close, "Close (Esc)", &t)
                    .focusable()
                    .flex_none()
                    .mr(px(-form::ICON_INSET))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AccessEvent::Close))),
            );
        form::trap_focus(div().id("doc-access"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title)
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
            .child(in_view("doc-access-top", header))
            .children(notice_line("doc-access-notice", self.notice.clone(), &t))
            .child(in_view(
                "doc-access-cards-part",
                div()
                    .on_children_prepainted(follow_within(&self.scroll))
                    .id("doc-access-cards")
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
                            .map(|(at, card)| in_view(("doc-access-card", at), card)),
                    )
                    .scrolls_with(&self.scroll, &t),
            ))
            .children(
                self.render_save_bar(cx)
                    .map(|bar| in_view("doc-access-save-part", bar)),
            )
    }
}

impl DocAccess {
    /// What it's in, as it's called in a sentence: "Raids" or "the workspace".
    fn over(&self) -> &str {
        self.target.over.as_deref().unwrap_or("the workspace")
    }

    fn render_seeing(&self, here: &Here, draft: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let choice = |id: &'static str, label: String, everyone: bool| {
            segment(id, label, draft.everyone == everyone, &t)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change(|d| d.set_everyone(everyone), cx);
                }))
        };
        let everyone = match self.target.over {
            Some(_) => format!("Everyone who sees {}", self.over()),
            None => "Everyone in the workspace".to_owned(),
        };
        let strip = segmented("doc-access-see", "Who can see it", &t)
            .child(choice("doc-access-see-everyone", everyone, true))
            .child(choice("doc-access-see-some", "Only some".into(), false));
        let some = (!draft.everyone).then(|| {
            let inside = format!(
                "Of those who see {}. What’s inside is for the same people, or fewer.",
                self.over()
            );
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(helper_text(inside, &t))
                .child(self.render_named(What::See, here, draft, cx))
        });
        let opens = (draft.everyone && !here.access.everyone).then(|| {
            let says = "They’ll see its history too, from before it was opened.";
            div()
                .id("doc-access-opens")
                .role(Role::Status)
                .aria_label(says)
                .text_color(t.colors.warning)
                .child(says)
        });
        group("Who can see it", &t)
            .gap(Theme::space(3))
            .child(strip)
            .children(some)
            .children(opens)
            .into_any_element()
    }

    fn render_changing(&self, here: &Here, draft: &Draft, cx: &mut Context<Self>) -> AnyElement {
        use DocChangers::{AsAbove, Everyone, Managers, Unknown};
        const SOME: DocChangers = DocChangers::Some;
        let t = self.theme;
        // At the top, what goes without saying is that everyone does.
        let at_top = self.target.over.is_none();
        let now = match draft.changers {
            Everyone if at_top => AsAbove,
            now => now,
        };
        let choices: &[(DocChangers, &'static str)] = match at_top {
            true => &[
                (AsAbove, "All who see it"),
                (Managers, "Managers"),
                (SOME, "Only some"),
            ],
            false => &[
                (AsAbove, "As what it’s in"),
                (Managers, "Managers"),
                (Everyone, "All who see it"),
                (SOME, "Only some"),
            ],
        };
        let strip = segmented("doc-access-change", "Who can change it", &t);
        let strip = strip.children(choices.iter().map(|&(who, label)| {
            let id = format!("doc-access-change-{}", who.as_str());
            segment(SharedString::from(id.clone()), label, now == who, &t)
                .debug_selector(move || id)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.change(|d| d.set_changers(who), cx)),
                )
        }));
        let everyone = "Whoever can read it can write in it. History keeps who did.";
        let says = match now {
            AsAbove if at_top => everyone.to_owned(),
            AsAbove => format!(
                "Whoever sees it and can change {} can change it too.",
                self.over()
            ),
            Managers => "Those who may change the workspace’s settings.".to_owned(),
            Everyone => everyone.to_owned(),
            SOME => "Of those who see it, only these:".to_owned(),
            Unknown => "Something newer. Update YAPP to change it.".to_owned(),
        };
        group("Who can change it, and what’s inside", &t)
            .gap(Theme::space(3))
            .child(strip)
            .child(helper_text(says, &t))
            .when(now == SOME, |d| {
                d.child(self.render_named(What::Change, here, draft, cx))
            })
            .into_any_element()
    }

    /// The roles and people listed for `what`, and more to add.
    fn render_named(&self, what: What, here: &Here, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let listed = draft.roles(what);
        let full = listed.len() >= MAX_ROLES_PER_USE;
        // Everyone's own role would be no limit, and admins are never held by one.
        let may = |role: &&RoleDto| match role.built_in {
            Some(BuiltInRole::Everyone | BuiltInRole::Unknown) => false,
            Some(BuiltInRole::Admin) => listed.contains(&role.id),
            _ => true,
        };
        let chips = here.roles.iter().filter(may).map(|role| {
            let (id, on) = (role.id, listed.contains(&role.id));
            let called = format!("doc-access-{}-{}", what.key(), role.name);
            let chip = role_chip(&format!("doc-{}", what.key()), role, on, &t)
                .debug_selector(move || called);
            match on || !full {
                true => chip.on_click(
                    cx.listener(move |this, _, _, cx| this.change(|d| d.flip(what, id), cx)),
                ),
                false => says_disabled(chip).opacity(0.5).cursor_default(),
            }
        });
        let chips: Vec<_> = chips.collect();
        let me = self.client.user_id();
        let people: Vec<(UserId, String)> = (draft.people(what).iter())
            .map(|id| (*id, name_of(here, *id)))
            .collect();
        let pills: Vec<_> = (people.iter().cloned())
            .map(|(id, who)| {
                let says = format!("Take {who} out");
                let take = small_button(format!("doc-{}-out-{id}", what.key()), says, &t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|d| d.people_mut(what).retain(|p| *p != id), cx)
                    }))
                    .child(icon(Icon::Close, 12.0, t.colors.muted));
                person_pill(who, Some(take), &t)
            })
            .collect();
        let field = &self.add[what as usize];
        let typed = field.read(cx).text().trim().to_lowercase();
        let named = |m: &&MemberDto| {
            let names = [shown_name(&m.user).to_lowercase(), m.user.username.clone()];
            names.iter().any(|n| n.contains(&typed))
        };
        // The whole workspace isn't laid out before anything is typed.
        let shown = if typed.is_empty() { 0 } else { SHOWN_CHOICES };
        let others = (here.people.iter())
            .filter(|m| people.iter().all(|(id, _)| *id != m.user.id))
            .filter(named);
        let choices: Vec<_> = others
            .take(shown)
            .map(|m| {
                let (id, who) = (m.user.id, shown_name(&m.user).to_owned());
                let says = format!("Add {who}");
                small_button(format!("doc-{}-in-{id}", what.key()), says, &t)
                    .px(px(8.0))
                    .py(px(3.0))
                    .border_1()
                    .border_dashed()
                    .border_color(t.colors.line)
                    .on_click(cx.listener(move |this, _, _, cx| this.add(what, id, cx)))
                    .child(icon(Icon::Add, 12.0, t.colors.muted))
                    .child(who)
            })
            .collect();
        let nobody = (choices.is_empty() && !typed.is_empty())
            .then(|| helper_text("Nobody by that name who isn’t listed.", &t));
        // Whoever sets it stays in it: the server adds them, but the owner and admins, who see
        // it anyway.
        let me_too = !draft.people(what).contains(&me);
        let people = match me_too {
            true => "These people, and you:",
            false => "These people:",
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(helper_text("Everyone with one of these roles:", &t))
            .child(wrapped().children(chips))
            .child(helper_text(people, &t))
            .child(wrapped().children(pills))
            .child(framed(field.clone(), &t))
            .child(wrapped().children(choices).children(nobody))
    }

    /// Once something is chosen that isn't saved.
    fn render_save_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.here.loaded()?;
        self.chosen.as_ref()?;
        let ids = SaveBarIds {
            undo: "doc-access-undo",
            save: "doc-access-save",
        };
        // The bar goes with the button that was pressed: the keys stay in the dialog.
        let undo = cx.listener(|this, _, window, cx| {
            this.undo(cx);
            window.focus(&this.focus, cx);
        });
        let save = cx.listener(|this, _, window, cx| {
            this.save(cx);
            window.focus(&this.focus, cx);
        });
        let says = "Not saved yet".to_owned();
        let bar = save_bar(ids, says, self.saving, undo, save, &self.theme);
        Some(bar.into_any_element())
    }
}

/// What someone listed is called: they're in the workspace, or were when it was saved.
fn name_of(here: &Here, id: UserId) -> String {
    let members = here.people.iter().map(|m| &m.user);
    let listed = here.access.people.iter().chain(&here.access.change_people);
    let found = members.chain(listed).find(|user: &&UserDto| user.id == id);
    found.map_or("Someone".to_owned(), |user| shown_name(user).to_owned())
}

fn wrapped() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}
