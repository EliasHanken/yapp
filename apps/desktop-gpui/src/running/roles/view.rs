//! How the Roles page looks: the list of roles and the starting points for a new one, and
//! one role with its name and look, its preview, its cards and who has it. Built from the
//! kit (`crate::ui`) and the parts Settings' pages use.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::role_rules::{self, CantTurn, Obstacle};
use yapp_domain::{Level, ProfileColour, RoleIcon, Switch};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto};

use super::catalog::{self, Category};
use super::draft::{self, Draft};
use super::keys::{self, NextRole, OpenRole, PreviousRole};
use super::worked::{First, Worked, WorkedRole};
use super::{Doing, Open, RolesPage, categories, preview, starting};
use crate::avatar::{Paint, colour_name};
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::person_roles::still_row;
use crate::remote::Remote;
use crate::role_look::{self, COLOURS, RoleLook, glyph, tile};
use crate::settings::ai_tools::notice_line;
use crate::settings::{choice_card, drawn_helper_text, helper_text};
use crate::theme::Theme;
use crate::ui::button::{answering_button, danger_button, secondary_button};
use crate::ui::card_parts::{framed, group, person_pill, small_button};
use crate::ui::focus::reachable;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::problem;
use crate::ui::save_bar::{SaveBarIds, save_bar};
use crate::ui::switch::switch_row;
use crate::ui::waiting::waiting;
use crate::voice::{channel_icon, needs_lock};

const TILE: f32 = 28.0;
const BIG_TILE: f32 = 44.0;
/// The place of the roles when none were ever seen here.
const ROLES_PLACE: (f32, f32) = (420.0, 220.0);

impl Render for RolesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hand_keys(window, cx);
        let worked = self.worked(cx);
        let t = self.theme;
        let coming = SharedString::from(format!("roles-coming-{}", self.workspace));
        let old = (self.not_refreshed.as_ref())
            .map(|why| problem(format!("These roles may be old. {why}"), &t));
        let content = match (&self.here, self.open) {
            (Remote::Loading, None) if self.seen.is_some() => {
                self.render_list(&worked, cx).into_any_element()
            }
            (Remote::Loading, _) => {
                waiting(coming, "Loading roles…", ROLES_PLACE, &t).into_any_element()
            }
            (Remote::Failed(why), _) => {
                let retry = retry_button("roles-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
                let failed = load_failed(why.clone(), retry, &t);
                let seen = self.seen.is_some() && self.open.is_none();
                let seen = seen.then(|| self.render_list(&worked, cx));
                let all = div().flex().flex_col().gap(Theme::space(4));
                all.child(failed).children(seen).into_any_element()
            }
            (Remote::Loaded(_), None) if self.starting => {
                self.render_starting(cx).into_any_element()
            }
            (Remote::Loaded(_), None) => self.render_list(&worked, cx).into_any_element(),
            (Remote::Loaded(_), Some(Open::Owner)) => self.render_owner().into_any_element(),
            (Remote::Loaded(_), Some(Open::Role(_))) => match (self.open_role(), &worked.role) {
                (Some(role), Some(known)) => self.render_role(role, known, cx).into_any_element(),
                _ => self.render_list(&worked, cx).into_any_element(),
            },
        };
        div()
            .key_context(keys::KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &PreviousRole, window, cx| {
                this.step(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextRole, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &OpenRole, window, cx| {
                this.open_row_with_keys(window, cx);
            }))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.small))
            .children(old)
            .child(content)
    }
}

// ---- the list ------------------------------------------------------------------------

impl RolesPage {
    fn render_list(&self, worked: &Worked, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let here = self.here.loaded();
        // Making one starts from what the others are: only once they're here.
        let ready = here.is_some();
        let shown = here.or(self.seen.as_ref());
        let (roles, people) = shown.map_or((&[][..], &[][..]), |h| (&h.roles[..], &h.people[..]));
        let (built_in, own): (Vec<&RoleDto>, Vec<&RoleDto>) =
            roles.iter().partition(|r| r.built_in.is_some());
        let owners = (people.iter())
            .filter(|m| m.role == yapp_domain::Role::Owner)
            .count();
        let owner = self.list_row(Open::Owner, &RoleLook::owner(), owners, false, cx);
        let rows = |roles: Vec<&RoleDto>, cx: &mut Context<Self>| -> Vec<AnyElement> {
            roles
                .into_iter()
                .map(|r| {
                    let unsaved = self.drafts.contains_key(&r.id);
                    let count = match ready {
                        true => worked.count(r.id),
                        false => people.iter().filter(|m| role_rules::holds(m, r)).count(),
                    };
                    self.list_row(Open::Role(r.id), &RoleLook::of(r), count, unsaved, cx)
                })
                .collect()
        };
        let own_rows = rows(own, cx);
        let making = self.is_doing(Doing::Making);
        let none_yet = own_rows.is_empty().then(|| {
            helper_text(
                "None yet. Make one for people who host, help, or belong together.",
                &t,
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(helper_text(
                "A role lets people do more, or just says who belongs together. Someone can \
                 have several, and may do what they all turn on.",
                &t,
            ))
            .children(notice_line("roles-notice", self.notice_here(), &t))
            .child(
                div().flex().child(
                    answering_button("role-new", "New role", !making, !ready, &t)
                        .track_focus(&self.new_role)
                        .when(ready, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.show_starting(cx)))
                        }),
                ),
            )
            .child(group("Your own", &t).children(own_rows).children(none_yet))
            .child(
                group("Built in", &t)
                    .child(owner)
                    .children(rows(built_in, cx)),
            )
    }

    fn list_row(
        &self,
        open: Open,
        look: &RoleLook,
        count: usize,
        unsaved: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let count = draft::people(count);
        let said = match unsaved {
            true => format!("{}, {count}, not saved", look.name),
            false => format!("{}, {count}", look.name),
        };
        let id = match open {
            Open::Owner => SharedString::from("role-owner"),
            Open::Role(id) => format!("role-{id}").into(),
        };
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(SharedString::from(said))
            .map(reachable)
            .when_some(self.row(open), |d, row| d.track_focus(row))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(2))
            .py(px(6.0))
            .rounded(px(t.radius.md))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.bg(c.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.open_a_role(open, cx)))
            .child(tile(glyph(look.icon).0, look.colour, TILE, &t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(look.name.clone()),
            )
            .children(unsaved.then(|| crate::ui::pill::tag("Not saved", &t)))
            .child(div().text_color(c.muted).child(count))
            .child(icon(Icon::Disclose, 14.0, c.muted))
            .into_any_element()
    }

    /// "What is the role for?": the starting points as tiles.
    fn render_starting(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let roles = self.roles().to_vec();
        let tiles = starting::offered(self.standing).enumerate().map(|(i, s)| {
            let request = s.request(&roles);
            div()
                .id(("role-start", i))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{}. {}", s.name, s.says)))
                .map(reachable)
                .w(px(200.0))
                .flex_grow(1.0)
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .p(Theme::space(3))
                .rounded(px(t.radius.lg))
                .border_1()
                .border_color(c.line)
                .bg(c.bg)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, _, cx| this.make(request.clone(), cx)))
                .child(tile(glyph(s.icon).0, None, TILE, &t))
                .child(div().font_weight(FontWeight::MEDIUM).child(s.name))
                .child(drawn_helper_text(s.says, &t))
        });
        let tiles: Vec<_> = tiles.collect();
        choice_card(&t)
            .id("role-starting")
            .role(Role::Group)
            .aria_label("What is the role for?")
            .gap(Theme::space(3))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("What is the role for?"),
            )
            .child(helper_text(
                "A starting point. You can change everything after.",
                &t,
            ))
            .children(notice_line("roles-notice", self.notice_here(), &t))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(Theme::space(2))
                    .children(tiles),
            )
    }
}

// ---- one role ------------------------------------------------------------------------

impl RolesPage {
    /// The owner's role: it can do everything, and is on the page to say so.
    fn render_owner(&self) -> Div {
        let t = self.theme;
        let look = RoleLook::owner();
        let owner = (self.people().iter()).find(|m| m.role == yapp_domain::Role::Owner);
        page()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(tile(glyph(look.icon).0, None, BIG_TILE, &t))
                    .child(heading(look.name, &t)),
            )
            .child(helper_text(
                "Can do everything. There is one owner, and nobody can change this role.",
                &t,
            ))
            .children(owner.map(|m| {
                group("Who has it", &t).child(person_pill(shown_name(&m.user).to_owned(), None, &t))
            }))
    }

    fn render_role(&self, role: &RoleDto, known: &WorkedRole, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let draft = self.draft_of(role);
        let may = known.may;
        let everyone = role.built_in == Some(BuiltInRole::Everyone);
        let fixed = role.built_in == Some(BuiltInRole::Admin);
        page()
            .child(self.render_head(role, &draft, known, cx))
            .children(notice_line("roles-notice", self.notice_here(), &t))
            .children(self.render_still(cx))
            .children((self.picking_look && may.look).then(|| self.render_look(&draft, cx)))
            .children((!everyone && !fixed).then(|| {
                let name = match draft.name.trim() {
                    "" => role.name.as_str(),
                    name => name,
                };
                preview::preview(name, draft.switches, role_rules::turns_on(role), &t)
            }))
            .children(why_not(known).map(|why| helper_text(why, &t)))
            .child(self.render_find(cx))
            .children(self.render_permissions(role, &draft, known, cx))
            .children(self.render_channels(role))
            .children((!everyone).then(|| self.render_holders(role, known, cx)))
            .child(self.render_doing(role, known, cx))
    }

    /// What still lets someone do what the role just taken from them did.
    fn render_still(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let rows = self.still.iter().filter_map(|(user, still)| {
            let person = self.people().iter().find(|m| m.user.id == *user)?;
            let (id, whose) = (still.id, person.clone());
            let role = self.roles().iter().find(|r| r.id == id);
            let may = role.is_some_and(|r| role_rules::may_take(self.me, self.standing, r, person))
                && !self.is_doing(Doing::Giving(id, *user));
            let take =
                may.then(|| cx.listener(move |this, _, _, cx| this.give(id, &whose, false, cx)));
            let who = shown_name(&person.user);
            Some(still_row(who, still, take, &self.theme))
        });
        rows.collect()
    }

    /// The role's icon, its name (a field, if you may change it), how many have it, and
    /// whether it makes people staff.
    fn render_head(
        &self,
        role: &RoleDto,
        draft: &Draft,
        known: &WorkedRole,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let (c, may) = (t.colors, known.may);
        let picture = tile(glyph(draft.icon).0, draft.colour, BIG_TILE, &t);
        let picture = match may.look {
            false => picture.into_any_element(),
            true => div()
                .id("role-look")
                .role(Role::Button)
                .aria_label("Icon and colour")
                .aria_expanded(self.picking_look)
                .map(reachable)
                .rounded(px(crate::avatar::corner(BIG_TILE)))
                .border_1()
                .border_color(c.line)
                .cursor_pointer()
                .hover(|s| s.border_color(c.muted))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.picking_look = !this.picking_look;
                    cx.notify();
                }))
                .child(picture)
                .into_any_element(),
        };
        let name = match may.name {
            true => framed(self.name.clone(), &t).into_any_element(),
            false => heading(role.name.clone().into(), &t).into_any_element(),
        };
        let staff = self.standing_with(role).level() == Level::Staff;
        let says = match role.built_in {
            Some(BuiltInRole::Everyone) => {
                "What every member may do. Only everyday permissions.".to_owned()
            }
            Some(BuiltInRole::Admin) => "Can do everything but make admins.".to_owned(),
            _ => draft::people(known.holders.count),
        };
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(name)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(helper_text(says, &t))
                            .children(staff.then(|| {
                                let says = "Makes people staff";
                                crate::ui::pill::tag(says, &t)
                                    .id("role-staff")
                                    .role(Role::Label)
                                    .aria_label(says)
                            })),
                    ),
            )
            .child(
                secondary_button("role-try-out", "Try it out", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.try_out(cx))),
            )
    }

    /// The icons and colours a role may have.
    fn render_look(&self, draft: &Draft, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let choice = |id: SharedString, label: &'static str, chosen: bool| {
            div()
                .id(id)
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(chosen.into())
                .map(reachable)
                .flex_none()
                .size(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(if chosen { c.accent } else { c.line })
                .when(chosen, |d| d.bg(c.hover))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
        };
        let ink = role_look::ink(draft.colour, &t);
        let icons = RoleIcon::ALL.into_iter().map(|which| {
            let (drawn, name) = glyph(which);
            choice(
                format!("role-icon-{name}").into(),
                name,
                which == draft.icon,
            )
            .child(icon(drawn, 16.0, ink))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_icon(which, cx)))
        });
        let icons: Vec<_> = icons.collect();
        let colours =
            std::iter::once(None)
                .chain(COLOURS.map(Some))
                .map(|colour: Option<ProfileColour>| {
                    let name = colour.map_or("No colour", colour_name);
                    let mark = match Paint::chosen(colour) {
                        Some(paint) => div().size(px(16.0)).rounded_full().bg(paint.fill()),
                        None => div()
                            .size(px(16.0))
                            .rounded_full()
                            .border_1()
                            .border_color(c.muted),
                    };
                    choice(
                        format!("role-colour-{name}").into(),
                        name,
                        colour == draft.colour,
                    )
                    .child(mark)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_colour(colour, cx)))
                });
        let colours: Vec<_> = colours.collect();
        let row = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::RadioGroup)
                .aria_label(label)
                .flex()
                .flex_wrap()
                .gap(px(6.0))
        };
        group("Icon and colour", &t)
            .gap(Theme::space(3))
            .child(row("role-icons", "Icon").children(icons))
            .child(row("role-colours", "Colour").children(colours))
            .child(helper_text(
                "Shown beside people's names on their card and in People, never on messages.",
                &t,
            ))
    }

    fn render_find(&self, _: &mut Context<Self>) -> Div {
        let t = self.theme;
        framed(self.find.clone(), &t)
            .flex()
            .items_center()
            .gap(Theme::space(2))
    }

    /// The cards, or while something is typed what it finds.
    fn render_permissions(
        &self,
        role: &RoleDto,
        draft: &Draft,
        known: &WorkedRole,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let categories = categories(Some(role));
        let typed = self.find.read(cx).text().trim().to_owned();
        if typed.is_empty() {
            return (categories.into_iter())
                .map(|category| self.render_card(category, draft, known, cx))
                .collect();
        }
        let found = catalog::matching(&typed, &categories);
        let nothing = found
            .is_empty()
            .then(|| helper_text("No permission by that name.", &t));
        let rows = self.render_switches(&found, draft, known, cx);
        vec![
            group("Found", &t)
                .children(rows)
                .children(nothing)
                .into_any_element(),
        ]
    }

    /// One category: folded, it names what's on inside.
    fn render_card(
        &self,
        category: Category,
        draft: &Draft,
        known: &WorkedRole,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let title = category.title();
        let open = self.unfolded.contains(title);
        let on: Vec<Switch> = (category.switches().iter().copied())
            .filter(|s| draft.switches.has(*s))
            .collect();
        let count = match on.len() {
            0 => "Off".to_owned(),
            n => format!("{n} of {}", category.switches().len()),
        };
        let names: Vec<_> = on.iter().map(|s| catalog::about(*s).name).collect();
        let says: SharedString = match open || names.is_empty() {
            true => category.says().into(),
            false => names.join(", ").into(),
        };
        let fold = div()
            .id(SharedString::from(format!("role-card-{title}")))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{title}, {count}. {says}")))
            .aria_expanded(open)
            .map(reachable)
            .debug_selector(move || format!("role-card-{title}"))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .p(Theme::space(1))
            .rounded(px(t.radius.md))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.bg(c.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.fold(category, cx)))
            .child(tile(category.icon(), None, TILE, &t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(drawn_helper_text(says, &t)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(if on.is_empty() { c.muted } else { c.text })
                    .child(count),
            )
            .child(icon(
                if open { Icon::Fold } else { Icon::Unfold },
                14.0,
                c.muted,
            ));
        let rows = match open {
            true => self.render_switches(category.switches(), draft, known, cx),
            false => Vec::new(),
        };
        choice_card(&t)
            .gap(px(2.0))
            .child(fold)
            .children(rows)
            .into_any_element()
    }

    fn render_switches(
        &self,
        switches: &[Switch],
        draft: &Draft,
        known: &WorkedRole,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = self.theme;
        let rows = switches.iter().map(|&switch| {
            let about = catalog::about(switch);
            let can = known.may_turn(switch);
            let turns = known.may.switches && can.is_ok();
            // Why this one can't be, where the page doesn't say it for the whole role.
            let detail = match can {
                Err(why) if known.may.switches => Some(cant_turn(why)),
                _ => about.detail,
            };
            let id = SharedString::from(format!("role-switch-{}", switch.as_str()));
            let selector = id.to_string();
            let row = switch_row(
                id.clone(),
                icon(about.icon, 16.0, t.colors.muted),
                about.name,
                detail.map(SharedString::from),
                draft.switches.has(switch),
                turns,
                &t,
            )
            .debug_selector(move || selector)
            .when(turns, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.flip(switch, cx)))
            });
            in_view(id, row).into_any_element()
        });
        rows.collect()
    }

    /// The channels the role is listed for. That's changed in each channel, by whoever may
    /// manage it.
    fn render_channels(&self, role: &RoleDto) -> Option<Stateful<Div>> {
        let t = self.theme;
        let channels = self.channels_of(role.id);
        if channels.is_empty() && !role.opens_unseen {
            return None;
        }
        let rows: Vec<_> = (channels.into_iter())
            .map(|(channel, gets)| {
                let name = &channel.name;
                let lock =
                    needs_lock(channel).then(|| icon(Icon::PrivateChannel, 12.0, t.colors.muted));
                div()
                    .id(SharedString::from(format!("role-channel-{name}")))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(format!("{name}. {gets}")))
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(channel_icon(channel), 14.0, t.colors.muted))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .children(lock)
                    .child(drawn_helper_text(gets, &t))
            })
            .collect();
        let unseen = role.opens_unseen.then(|| {
            helper_text(
                "It also opens a private channel you aren't in, so someone in there has to \
                 give this role.",
                &t,
            )
        });
        let list = div()
            .id("role-channels")
            .role(Role::List)
            .aria_label("Channels it opens")
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(rows);
        Some(
            group("Channels", &t)
                .child(list)
                .children(unseen)
                .child(helper_text(
                    "Changed in the channel itself: Edit channel, Who can see and use it.",
                    &t,
                )),
        )
    }

    // ---- who has it ----------------------------------------------------------------------

    fn render_holders(
        &self,
        role: &RoleDto,
        known: &WorkedRole,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let takes = |m: &MemberDto| {
            role_rules::may_take(self.me, self.standing, role, m)
                && !self.is_doing(Doing::Giving(role.id, m.user.id))
        };
        let pills: Vec<_> = (known.holders.shown.iter())
            .map(|m| {
                let who = shown_name(&m.user).to_owned();
                let take = takes(m).then(|| {
                    let (person, label) = (m.clone(), format!("Take {} from {who}", role.name));
                    let id = role.id;
                    small_button(format!("role-take-{}", m.user.id), label, &t)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.give(id, &person, false, cx)),
                        )
                        .child(icon(Icon::Close, 12.0, t.colors.muted))
                });
                person_pill(who, take, &t)
            })
            .collect();
        let nobody = pills.is_empty().then(|| helper_text("Nobody yet.", &t));
        let more = more(&known.holders, |more| {
            format!("and {} more", draft::people(more))
        });
        group("Who has it", &t)
            .gap(Theme::space(3))
            .child(
                wrapped()
                    .children(pills)
                    .children(nobody)
                    .children(more.map(|says| helper_text(says, &t))),
            )
            .children(
                role.built_in
                    .is_none()
                    .then(|| self.render_giving(role, &known.choices, cx)),
            )
            .child(helper_text(how_given(role.built_in), &t))
    }

    /// People to give the role to: those whose name goes on from what's typed.
    fn render_giving(&self, role: &RoleDto, choices: &First, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let typed = !self.give_to.read(cx).text().trim().is_empty();
        let nobody = (choices.count == 0 && typed)
            .then(|| helper_text("Nobody by that name you can give it to.", &t));
        let chips: Vec<_> = (choices.shown.iter())
            .map(|m| {
                let (person, who) = (m.clone(), shown_name(&m.user).to_owned());
                let id = role.id;
                let label = format!("Give {} to {who}", role.name);
                // It's on its way to them: pressing again would do nothing.
                let going = self.is_doing(Doing::Giving(id, m.user.id));
                small_button(format!("role-give-{}", m.user.id), label, &t)
                    .px(px(8.0))
                    .py(px(3.0))
                    .border_1()
                    .border_dashed()
                    .border_color(t.colors.line)
                    .when(going, |d| d.text_color(t.colors.muted))
                    .when(!going, |d| {
                        d.on_click(
                            cx.listener(move |this, _, _, cx| this.give(id, &person, true, cx)),
                        )
                    })
                    .child(icon(Icon::Add, 12.0, t.colors.muted))
                    .child(who)
            })
            .collect();
        let more = more(choices, |more| format!("and {more} more: type a name"));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(framed(self.give_to.clone(), &t))
            .child(
                wrapped()
                    .children(chips)
                    .children(nobody)
                    .children(more.map(|says| helper_text(says, &t))),
            )
    }

    /// Make a copy, and for your own ones Delete.
    fn render_doing(&self, role: &RoleDto, known: &WorkedRole, cx: &mut Context<Self>) -> Div {
        let (t, may) = (self.theme, known.may);
        let deleting = self.is_doing(Doing::Deleting(role.id));
        // Everyone's permissions are everyone's already, and a copy can't have more than you.
        let copies = role.built_in != Some(BuiltInRole::Everyone)
            && role_rules::may_make(self.standing, role_rules::turns_on(role));
        let request = starting::copy_of(role, self.roles());
        wrapped()
            .children(copies.then(|| {
                secondary_button("role-copy", "Make a copy", &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.make(request.clone(), cx)))
            }))
            .children((may.name && may.switches && !deleting).then(|| {
                danger_button("role-delete", "Delete", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.ask_to_delete(cx)))
            }))
    }

    /// The save bar while the open role is changed, for the page around it to pin at the bottom.
    pub(crate) fn save_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.on_page()?;
        let changes = self.drafts.get(&id)?.count();
        let summary = draft::summary(changes, self.worked(cx).count(id))?;
        let saving = self.is_doing(Doing::Saving(id));
        let ids = SaveBarIds {
            undo: "role-undo",
            save: "role-save",
        };
        let undo = cx.listener(|this, _, window, cx| {
            this.undo(cx);
            this.keep_keys(window, cx);
        });
        let save = cx.listener(|this, _, window, cx| {
            this.save(cx);
            this.keep_keys(window, cx);
        });
        Some(save_bar(ids, summary, saving, undo, save, &self.theme).into_any_element())
    }
}

// ---- why not ---------------------------------------------------------------------------

const GIVEN_TO_YOU: &str = "Someone else gave you this role, so you can take from it but not add \
     to it: you would be giving yourself more than they did. An admin can.";

/// Why you can't change all of the open role, if there's something to say for the whole of
/// it.
pub(super) fn why_not(known: &WorkedRole) -> Option<&'static str> {
    let given = || known.is_given_to_you().then_some(GIVEN_TO_YOU);
    known.may.why.map(obstacle).or_else(given)
}

/// How people get a role, under who has it.
pub(super) fn how_given(built_in: Option<BuiltInRole>) -> &'static str {
    match built_in {
        Some(BuiltInRole::Admin) => "Only the owner makes admins: from People, in someone's menu.",
        Some(_) => "Admins and the owner give this one from People, in someone's menu.",
        None => "Giving it or taking it counts at once.",
    }
}

fn obstacle(why: Obstacle) -> &'static str {
    match why {
        Obstacle::Fixed => "These can't be changed, so nobody can lock themselves out.",
        Obstacle::BuiltIn => {
            "Only admins and the owner change what everyone and moderators may do."
        }
        Obstacle::MoreThanYou => {
            "It turns on something you don't have yourself, so you can't change it."
        }
        Obstacle::SomeoneNotBelow => {
            "Someone who isn't below you has it, so you can't change all of it."
        }
        Obstacle::Newer => {
            "It turns on something this version of YAPP doesn't know. Update YAPP to change what \
             it may do."
        }
    }
}

fn cant_turn(why: CantTurn) -> &'static str {
    match why {
        CantTurn::NotYours => "You don't have this yourself",
        CantTurn::NotForEveryone => "Not for everyone: it makes people staff",
        CantTurn::OnlyAdmins => "Only an admin can turn this on",
        CantTurn::GivenToYou => "Someone else gave you this role",
    }
}

// ---- small parts -----------------------------------------------------------------------

fn page() -> Div {
    div().flex().flex_col().gap(Theme::space(4))
}

fn wrapped() -> Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}

/// What says that there are more than are shown.
fn more(people: &First, says: impl Fn(usize) -> String) -> Option<String> {
    let more = people.count - people.shown.len();
    (more > 0).then(|| says(more))
}

fn heading(name: SharedString, t: &Theme) -> Div {
    div()
        .text_size(px(t.size.body))
        .font_weight(FontWeight::SEMIBOLD)
        .child(name)
}
