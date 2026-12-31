//! What a role gives, shown: the menu someone with it would get for another person, which
//! follows the switches as they're turned, and in words what isn't in a menu.

use gpui::{
    AnyElement, Div, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{Switch, Switches};

use super::catalog::about;
use crate::icons::{Icon, icon};
use crate::settings::preview_frame;
use crate::theme::Theme;

/// The person in the preview. Nobody real.
const SOMEONE: &str = "Tom";

/// What each switch adds to a person's menu, in the menu's order; whether it's drawn as
/// something serious.
const IN_MENU: [(Switch, Icon, &str, bool); 6] = [
    (Switch::MovePeople, Icon::Forward, "Move to…", false),
    (Switch::MutePeople, Icon::Muted, "Mute for everyone", false),
    (
        Switch::DisconnectPeople,
        Icon::LeaveVoice,
        "Disconnect",
        false,
    ),
    (Switch::TimeOut, Icon::Limited, "Time out…", true),
    (Switch::KeepOut, Icon::Ban, "Keep out of #general…", true),
    (Switch::RemovePeople, Icon::Block, "Remove or ban…", true),
];

/// The names of what's on in `switches` that no person's menu shows.
pub(super) fn also(switches: Switches) -> Vec<&'static str> {
    switches
        .iter()
        .filter(|s| IN_MENU.iter().all(|(shown, ..)| shown != s))
        .map(|s| about(s).name)
        .collect()
}

/// `name` with "a" or "an" before it.
pub(super) fn with_article(name: &str) -> String {
    let vowel = name.chars().next().is_some_and(|c| "aeioAEIO".contains(c));
    format!("{} {name}", if vowel { "an" } else { "a" })
}

/// What a role that turns nothing on is for.
const A_NAME: &str = "It's a name for people who belong together.";

/// All of it in words, for a screen reader: the drawn menu is only a picture.
pub(super) fn said(name: &str, switches: Switches) -> String {
    let can: Vec<&str> = switches.iter().map(|s| about(s).name).collect();
    match can.is_empty() {
        true => format!(
            "Preview: {} has no extra powers. {A_NAME}",
            with_article(name)
        ),
        false => format!("Preview: {} can: {}", with_article(name), can.join(", ")),
    }
}

/// The preview of a role called `name` that turns on `switches`; what `was` not on before
/// stands out.
pub(super) fn preview(name: &str, switches: Switches, was: Switches, t: &Theme) -> AnyElement {
    let c = t.colors;
    let row = |glyph: Icon, label: SharedString, color, new: bool| {
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .py(px(4.0))
            .rounded(px(t.radius.sm))
            .when(new, |d| d.bg(c.hover).font_weight(FontWeight::MEDIUM))
            .text_color(color)
            .child(icon(glyph, 14.0, color))
            .child(label)
    };
    let given = IN_MENU
        .into_iter()
        .filter(|(switch, ..)| switches.has(*switch))
        .map(|(switch, glyph, label, serious)| {
            let color = if serious { c.danger } else { c.text };
            row(glyph, label.into(), color, !was.has(switch))
        });
    let menu = div()
        .flex_none()
        .w(px(190.0))
        .p(px(4.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .shadow_md()
        .child(row(Icon::Profile, SOMEONE.into(), c.muted, false))
        .child(div().my(px(3.0)).h(px(1.0)).bg(c.line))
        .child(row(Icon::Message, "Message".into(), c.text, false))
        .children(given);
    let title = format!("What {} can do with someone", with_article(name));
    preview_frame("role-preview", said(name, switches), t)
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(
            div()
                .flex()
                .gap(Theme::space(4))
                .child(menu)
                .child(rest(switches, t)),
        )
        .into_any_element()
}

/// What the menu doesn't show, beside it.
fn rest(switches: Switches, t: &Theme) -> Div {
    let c = t.colors;
    let side = div().flex_1().min_w_0().flex().flex_col().gap(px(3.0));
    let quiet = |text: String| div().text_color(c.muted).child(text);
    if switches.is_empty() {
        return side.child(quiet(format!("No extra powers. {A_NAME}")));
    }
    let also = also(switches);
    match also.is_empty() {
        true => side.child(quiet("Nothing else.".into())),
        false => side
            .child(quiet("And also".into()))
            .children(also.into_iter().map(|name| div().child(name))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_and_the_rest_together_say_everything() {
        for switch in Switch::ALL {
            let only = Switches::of(&[switch]);
            let in_menu = IN_MENU.iter().any(|(s, ..)| *s == switch);
            assert_eq!(also(only).is_empty(), in_menu, "{switch:?}");
            assert!(said("Helper", only).ends_with(about(switch).name));
        }
    }

    #[test]
    fn a_role_is_named_with_the_right_article() {
        assert!(said("Event host", Switches::NONE).contains("an Event host has no"));
        assert!(said("Helper", Switches::NONE).contains("a Helper has no"));
    }
}
