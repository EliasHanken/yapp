//! Finding someone on the People page: by name, and by a role they have. Offered once there
//! are more people than fit without scrolling.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, px,
};
use yapp_protocol::http::MemberDto;

use super::RunPanel;
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::icons::{Icon, icon};
use crate::role_look::RoleLook;
use crate::text_input::{Cancel, Changed, InputColors, TextInput};
use crate::theme::Theme;

/// With more people than this there's a way to find one.
const MANY: usize = 8;
const ROLE_WIDTH: f32 = 150.0;

pub(super) struct Finding {
    typed: Entity<TextInput>,
    by_role: Entity<Dropdown>,
    /// The roles someone here has, highest first, as in the picker after "Any role".
    roles: Vec<SharedString>,
    role: Option<SharedString>,
}

/// Whether `name` or `username` has every word that's `typed`, in any order.
fn is_named(member: &MemberDto, typed: &str) -> bool {
    let name = format!("{} {}", member.user.display_name, member.user.username).to_lowercase();
    let mut words = typed.split_whitespace();
    words.all(|word| name.contains(&word.to_lowercase()))
}

impl Finding {
    pub(super) fn new(colors: InputColors, theme: Theme, cx: &mut Context<RunPanel>) -> Self {
        let typed = cx.new(|cx| {
            let mut field = TextInput::new("Search people…", colors, cx);
            field.set_label("Search people", cx);
            field
        });
        let by_role = cx.new(|cx| Dropdown::new("people-role", "Role", theme, cx));
        cx.subscribe(&typed, |_, _, _: &Changed, cx| cx.notify())
            .detach();
        // Escape drops what's typed first, then closes the page.
        cx.subscribe(&typed, |_, typed, _: &Cancel, cx| {
            match typed.read(cx).text().is_empty() {
                true => cx.emit(super::RunEvent::Dismiss),
                false => typed.update(cx, |field, cx| field.set_text("", cx)),
            }
        })
        .detach();
        cx.subscribe(
            &by_role,
            |this: &mut RunPanel, _, Picked(i): &Picked, cx| {
                let finding = &mut this.finding;
                finding.role = (i.checked_sub(1)).and_then(|i| finding.roles.get(i).cloned());
                this.finding.offer_roles(cx);
                cx.notify();
            },
        )
        .detach();
        let mut finding = Finding {
            typed,
            by_role,
            roles: Vec::new(),
            role: None,
        };
        finding.offer_roles(cx);
        finding
    }

    #[cfg(test)]
    pub(super) fn look_for(&mut self, typed: &str, role: Option<&str>, cx: &mut App) {
        self.typed.update(cx, |field, cx| field.set_text(typed, cx));
        self.role = role.map(|role| role.to_owned().into());
        self.offer_roles(cx);
    }

    /// These are the roles people here have now. One that's gone is no longer asked for.
    pub(super) fn set_roles(&mut self, roles: Vec<SharedString>, cx: &mut App) {
        self.role.take_if(|role| !roles.contains(role));
        self.roles = roles;
        self.offer_roles(cx);
    }

    fn offer_roles(&mut self, cx: &mut App) {
        let names = self
            .roles
            .iter()
            .map(|role| DropdownOption::new(role.clone()));
        let options = std::iter::once(DropdownOption::new("Any role")).chain(names);
        let picked = self.role.as_ref();
        let picked = picked.and_then(|role| self.roles.iter().position(|r| r == role));
        let picked = Some(picked.map_or(0, |i| i + 1));
        self.by_role
            .update(cx, |d, cx| d.set_options(options.collect(), picked, cx));
    }

    /// Whether `member`, who has the roles `looks`, is among those asked for.
    pub(super) fn takes(&self, member: &MemberDto, looks: &[RoleLook], cx: &App) -> bool {
        let has = |role: &SharedString| looks.iter().any(|look| look.name == *role);
        self.role.as_ref().is_none_or(has) && is_named(member, self.typed.read(cx).text())
    }

    pub(super) fn set_look(&self, colors: InputColors, theme: Theme, cx: &mut App) {
        self.typed
            .update(cx, |field, cx| field.set_colors(colors, cx));
        self.by_role.update(cx, |d, cx| d.set_theme(theme, cx));
    }

    /// The field and the picker over a list of `count` people, if that's many.
    pub(super) fn bar(&self, count: usize, t: &Theme) -> Option<AnyElement> {
        let c = t.colors;
        let field = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(Theme::space(2))
            .py(px(4.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .child(icon(Icon::Search, 14.0, c.muted).flex_none())
            .child(div().flex_1().min_w_0().child(self.typed.clone()));
        let bar = div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(field)
            .child(
                div()
                    .flex_none()
                    .w(px(ROLE_WIDTH))
                    .child(self.by_role.clone()),
            );
        (count > MANY).then(|| bar.into_any_element())
    }
}

/// The names of the roles in `looks`, each once: the owner's first, then as `ordered`, the
/// workspace's own order, and last what isn't in that.
pub(super) fn role_names<'a>(
    looks: impl Iterator<Item = &'a RoleLook>,
    ordered: &[String],
) -> Vec<SharedString> {
    let mut names: Vec<SharedString> = Vec::new();
    for look in looks {
        if !names.contains(&look.name) {
            names.push(look.name.clone());
        }
    }
    let owner = RoleLook::owner().name;
    let place = |name: &SharedString| match *name == owner {
        true => 0,
        false => (ordered.iter())
            .position(|o| o.as_str() == name.as_ref())
            .map_or(usize::MAX, |i| i + 1),
    };
    names.sort_by_key(place);
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::running::tests::member;

    #[test]
    fn people_are_found_by_any_words_of_their_names() {
        let mut kim = member(yapp_domain::Role::Member);
        kim.user.display_name = "Kim Berg".into();
        kim.user.username = "kberg".into();
        for typed in ["", "  ", "kim", "BERG ki", "kber"] {
            assert!(is_named(&kim, typed), "{typed}");
        }
        assert!(!is_named(&kim, "kim ada"));
    }

    #[test]
    fn each_role_is_offered_once_in_the_workspaces_order() {
        let look = |name: &str| RoleLook {
            name: name.to_owned().into(),
            ..RoleLook::owner()
        };
        let looks = ["Raid team", "Moderator", "Raid team", "Owner"].map(look);
        let ordered = ["Admin", "Moderator", "Raid team"].map(str::to_owned);
        let names = role_names(looks.iter(), &ordered);
        assert_eq!(names, ["Owner", "Moderator", "Raid team"]);
    }
}
