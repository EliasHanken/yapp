//! How a role is drawn wherever it shows: its icon in its colour, beside its name. The
//! colour is only ever on the icon, and the name is always there, so nothing depends on
//! telling colours apart.

use gpui::{
    Div, Hsla, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_domain::{ProfileColour, RoleIcon, Switch, Switches};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto};

use crate::avatar::Paint;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, over};
use crate::ui_font::{ui_font, width_of};

/// The colours a role may have.
pub(crate) const COLOURS: [ProfileColour; 8] = [
    ProfileColour::Amber,
    ProfileColour::Teal,
    ProfileColour::Blue,
    ProfileColour::Violet,
    ProfileColour::Rose,
    ProfileColour::Green,
    ProfileColour::Slate,
    ProfileColour::Coral,
];

/// The glyph of a role's icon, and what it's called where you pick one.
pub(crate) fn glyph(icon: RoleIcon) -> (Icon, &'static str) {
    match icon {
        RoleIcon::People | RoleIcon::Unknown => (Icon::Members, "People"),
        RoleIcon::PersonCheck => (Icon::Unblock, "Person with a tick"),
        RoleIcon::Shield => (Icon::MakeAdmin, "Shield"),
        RoleIcon::Key => (Icon::Account, "Key"),
        RoleIcon::Voice => (Icon::NoiseSuppression, "Sound"),
        RoleIcon::Message => (Icon::Message, "Message"),
        RoleIcon::Bell => (Icon::Bell, "Bell"),
        RoleIcon::Smile => (Icon::Emoji, "Smile"),
        RoleIcon::Sparkles => (Icon::Actions, "Sparkles"),
        RoleIcon::Ticket => (Icon::Invites, "Ticket"),
        RoleIcon::Timer => (Icon::Limited, "Timer"),
        RoleIcon::Eye => (Icon::Show, "Eye"),
        RoleIcon::Video => (Icon::Camera, "Camera"),
        RoleIcon::Code => (Icon::Code, "Code"),
        RoleIcon::Blocks => (Icon::Apps, "Blocks"),
        RoleIcon::Chart => (Icon::Poll, "Chart"),
    }
}

/// What a role looks like, and what to say when it's pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RoleLook {
    pub name: SharedString,
    pub icon: RoleIcon,
    pub colour: Option<ProfileColour>,
    /// What it lets someone do, in a sentence.
    pub says: SharedString,
}

impl RoleLook {
    pub(crate) fn of(role: &RoleDto) -> RoleLook {
        RoleLook {
            name: role.name.clone().into(),
            icon: role.icon,
            colour: role.colour,
            says: says(role).into(),
        }
    }

    /// The owner's, which isn't in the list of roles: it's nobody's to give or change.
    pub(crate) fn owner() -> RoleLook {
        RoleLook {
            name: "Owner".into(),
            icon: RoleIcon::Key,
            colour: None,
            says: "Can do everything.".into(),
        }
    }
}

/// What someone can do by `role`, in a sentence. The server tells only staff what a role
/// turns on.
fn says(role: &RoleDto) -> String {
    match (role.built_in, &role.switches) {
        (Some(BuiltInRole::Admin), _) => "Can do everything but make admins.".into(),
        (_, None) => "Only staff see what this role lets someone do.".into(),
        (_, Some(on)) => can(on.iter().copied().collect()),
    }
}

/// "Can move people and time people out."
fn can(switches: Switches) -> String {
    let words: Vec<&str> = switches.iter().map(Switch::words).collect();
    match words.is_empty() {
        true => "No extra powers: a name for people who belong together.".into(),
        false => format!("Can {}.", listed(&words)),
    }
}

/// "Helper", "Helper and Host", "Helper, Host and Lead".
pub(crate) fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The built-in role someone with `role` has besides Everyone, if any.
fn built_in(role: yapp_domain::Role) -> Option<BuiltInRole> {
    match role {
        yapp_domain::Role::Admin => Some(BuiltInRole::Admin),
        yapp_domain::Role::Moderator => Some(BuiltInRole::Moderator),
        _ => None,
    }
}

/// [`held`] by a member as they were last seen: what a role lets someone do isn't
/// remembered, so it isn't said.
pub(crate) fn held_when_seen(member: &MemberDto, roles: &[RoleDto]) -> Vec<RoleLook> {
    let mut looks = held(member, roles);
    for look in &mut looks {
        look.says = "You'll see what this role lets someone do once you're connected.".into();
    }
    looks
}

/// The roles `member` has beyond every member's, as `roles` describes them: the built-in
/// one first. On a server without custom roles `roles` is empty, and the built-in ones look
/// as they do everywhere.
pub(crate) fn held(member: &MemberDto, roles: &[RoleDto]) -> Vec<RoleLook> {
    let first = match (member.role, built_in(member.role)) {
        (yapp_domain::Role::Owner, _) => Some(RoleLook::owner()),
        (_, Some(which)) => Some(
            roles
                .iter()
                .find(|r| r.built_in == Some(which))
                .map_or_else(|| plain(which), RoleLook::of),
        ),
        _ => None,
    };
    let own = roles
        .iter()
        .filter(|r| r.built_in.is_none() && member.roles.contains(&r.id));
    first.into_iter().chain(own.map(RoleLook::of)).collect()
}

fn plain(which: BuiltInRole) -> RoleLook {
    let (name, icon) = match which {
        BuiltInRole::Admin => ("Admin", RoleIcon::Shield),
        BuiltInRole::Moderator => ("Moderator", RoleIcon::PersonCheck),
        BuiltInRole::Everyone | BuiltInRole::Unknown => ("Everyone", RoleIcon::People),
    };
    let says = match which {
        BuiltInRole::Admin => "Can do everything but make admins.".to_owned(),
        BuiltInRole::Moderator => can(yapp_domain::Role::Moderator.switches()),
        BuiltInRole::Everyone | BuiltInRole::Unknown => can(Switches::NONE),
    };
    RoleLook {
        name: name.into(),
        icon,
        colour: None,
        says: says.into(),
    }
}

/// The colour a role's icon is drawn in, standing out wherever roles are shown.
pub(crate) fn ink(colour: Option<ProfileColour>, t: &Theme) -> Hsla {
    let c = t.colors;
    match Paint::chosen(colour) {
        Some(paint) => legible_on(
            t,
            paint.fill(),
            &[c.bg, c.panel, c.sidebar, over(c.hover, c.bg).into()],
            Need::Mark,
        ),
        None => c.muted,
    }
}

/// A role's icon on a small square, `size` across.
pub(crate) fn tile(icon_: Icon, colour: Option<ProfileColour>, size: f32, t: &Theme) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(crate::avatar::corner(size)))
        .bg(t.colors.hover)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(icon_, (size * 0.55).round(), ink(colour, t)))
}

/// A role's icon and name as a tag beside someone.
pub(crate) fn tag(look: &RoleLook, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(TAG_GAP))
        .max_w(px(TAG_WIDEST))
        .px(px(TAG_SIDE))
        .py(px(1.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(c.line)
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .child(icon(glyph(look.icon).0, TAG_ICON, ink(look.colour, t)))
        .child(div().min_w_0().truncate().child(look.name.clone()))
}

/// How `looks` are named together for a screen reader.
pub(crate) fn said(looks: &[RoleLook]) -> SharedString {
    let names: Vec<&str> = looks.iter().map(|l| l.name.as_ref()).collect();
    match names.len() {
        1 => format!("Role: {}", names[0]),
        _ => format!("Roles: {}", names.join(", ")),
    }
    .into()
}

const TAG_ICON: f32 = 12.0;
const TAG_GAP: f32 = 4.0;
const TAG_SIDE: f32 = 6.0;
const TAG_WIDEST: f32 = 180.0;

/// How many of `looks` as [`tags`] have room in `width`, with how many more there are after
/// them: at most `most`, and one even where it gets cut.
pub(crate) fn fitting(
    looks: &[RoleLook],
    most: usize,
    width: f32,
    window: &Window,
    t: &Theme,
) -> usize {
    let words = |words: &str| {
        f32::from(width_of(
            window.text_system(),
            words,
            t.size.caption,
            ui_font(),
        ))
    };
    // Its border is a pixel on each side.
    let tag = |look: &RoleLook| {
        let all = TAG_ICON + TAG_GAP + words(&look.name) + 2.0 * (TAG_SIDE + 1.0);
        all.min(TAG_WIDEST)
    };
    let fits = |shown: usize| {
        let tags: f32 = looks
            .iter()
            .take(shown)
            .map(|look| tag(look) + TAG_GAP)
            .sum();
        let more = match looks.len() - shown {
            0 => -TAG_GAP,
            more => words(&format!("+{more}")),
        };
        tags + more <= width
    };
    let most = most.min(looks.len());
    (2..=most).rev().find(|shown| fits(*shown)).unwrap_or(1)
}

/// How many more roles there are than are `shown`.
pub(crate) fn more(looks: &[RoleLook], shown: usize, t: &Theme) -> Option<Div> {
    let more = looks.len().saturating_sub(shown);
    (more > 0).then(|| {
        div()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child(format!("+{more}"))
    })
}

/// `looks` as tags in a row, at most `shown` of them and then how many more. Named as one
/// thing for a screen reader; nothing when there are none.
pub(crate) fn tags(
    id: impl Into<gpui::ElementId>,
    looks: &[RoleLook],
    shown: usize,
    t: &Theme,
) -> Option<Stateful<Div>> {
    if looks.is_empty() {
        return None;
    }
    Some(
        div()
            .id(id)
            .role(Role::Label)
            .aria_value(said(looks))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(TAG_GAP))
            .children(looks.iter().take(shown).map(|l| tag(l, t)))
            .children(more(looks, shown, t)),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use yapp_domain::{RoleId, UserId};
    use yapp_protocol::http::UserDto;

    use super::*;
    use crate::theme::contrast::ratio;

    pub(crate) fn a_role(name: &str, switches: &[Switch]) -> RoleDto {
        RoleDto {
            id: RoleId::new(),
            built_in: None,
            name: name.into(),
            icon: RoleIcon::Smile,
            colour: Some(ProfileColour::Rose),
            mentionable: true,
            version: 1,
            switches: Some(switches.to_vec()),
            opens_unseen: false,
        }
    }

    pub(crate) fn built_ins() -> Vec<RoleDto> {
        [
            (BuiltInRole::Admin, "Admin", Switch::ALL.to_vec()),
            (
                BuiltInRole::Moderator,
                "Moderator",
                yapp_domain::Role::Moderator.switches().iter().collect(),
            ),
            (BuiltInRole::Everyone, "Everyone", Vec::new()),
        ]
        .into_iter()
        .map(|(which, name, switches)| RoleDto {
            built_in: Some(which),
            icon: plain(which).icon,
            colour: None,
            ..a_role(name, &switches)
        })
        .collect()
    }

    pub(crate) fn a_member(name: &str, role: yapp_domain::Role, roles: &[RoleId]) -> MemberDto {
        let roles = roles.to_vec();
        let level = match (role, roles.is_empty()) {
            (yapp_domain::Role::Member, false) => yapp_domain::Level::Staff,
            _ => role.level(),
        };
        MemberDto {
            user: UserDto {
                id: UserId::new(),
                username: name.to_lowercase(),
                display_name: name.into(),
                avatar: None,
                bot: false,
            },
            role,
            roles,
            level: Some(level),
            given_by_you: Vec::new(),
        }
    }

    #[test]
    fn someone_shows_the_built_in_role_first_and_none_for_a_plain_member() {
        let mut roles = built_ins();
        let helper = a_role("Helper", &[Switch::TimeOut]);
        roles.push(helper.clone());
        let names = |m: &MemberDto, roles: &[RoleDto]| -> Vec<String> {
            held(m, roles).iter().map(|l| l.name.to_string()).collect()
        };
        use yapp_domain::Role;
        let kim = a_member("Kim", Role::Moderator, &[helper.id]);
        assert_eq!(names(&kim, &roles), ["Moderator", "Helper"]);
        assert_eq!(names(&kim, &[]), ["Moderator"], "before the roles are here");
        assert_eq!(names(&a_member("Ada", Role::Owner, &[]), &roles), ["Owner"]);
        assert!(held(&a_member("Tom", Role::Member, &[]), &roles).is_empty());
    }

    #[test]
    fn a_role_says_what_it_lets_someone_do() {
        let says = |role: &RoleDto| RoleLook::of(role).says.to_string();
        let host = a_role("Host", &[Switch::MovePeople, Switch::TimeOut]);
        assert_eq!(says(&host), "Can move people and time people out.");
        assert!(says(&a_role("Raid team", &[])).starts_with("No extra powers"));
        let hidden = RoleDto {
            switches: None,
            ..host
        };
        assert!(says(&hidden).starts_with("Only staff see"));
        let admin = &built_ins()[0];
        assert_eq!(says(admin), "Can do everything but make admins.");
    }

    #[test]
    fn every_colour_reads_as_a_mark_in_light_and_dark() {
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            for colour in COLOURS {
                for behind in [c.bg, c.panel, over(c.hover, c.bg).into()] {
                    let r = ratio(ink(Some(colour), &t).into(), behind.into());
                    assert!(r >= 3.0, "{colour:?}, dark {dark}: {r}");
                }
            }
        }
    }

    #[test]
    fn icons_are_told_apart() {
        let mut glyphs = Vec::new();
        for icon in RoleIcon::ALL {
            let (glyph, _) = glyph(icon);
            assert!(!glyphs.contains(&glyph.path()), "{icon:?}");
            glyphs.push(glyph.path());
        }
    }

    /// Two of a usual length fit the column; long ones leave room for how many more.
    #[gpui::test]
    fn as_many_roles_show_as_fit(cx: &mut gpui::TestAppContext) {
        let t = Theme::load(true);
        let look = |name: &str| RoleLook::of(&a_role(name, &[]));
        let short = [look("Moderator"), look("Event crew"), look("Admin")];
        let long = [look("Keeper of the kettle"), look("Bridge night planners")];
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            let fits = |looks: &[RoleLook], width| fitting(looks, 2, width, window, &t);
            assert_eq!(fits(&short, 1000.0), 2, "never more than it's asked for");
            assert_eq!(fits(&long, 1000.0), 2);
            assert_eq!(fits(&long, 130.0), 1);
            assert_eq!(fits(&short, 10.0), 1, "one, even cut");
            assert_eq!(fits(&short[..1], 1000.0), 1);
        });
    }
}
