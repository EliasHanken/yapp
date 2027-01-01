//! How presence looks (M1 slice 7b): a small badge on the corner of an avatar. Each
//! status has its own shape as well as its colour, so it reads without colour too:
//! online is a filled dot, idle a crescent, do not disturb a dot with a bar, offline a
//! ring. A status a newer server knows has no badge at all: it is neither online nor
//! offline, and drawing either would claim what we don't know.

use gpui::{
    AnyElement, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    px,
};
use yapp_domain::{Presence, Status};

use crate::theme::Theme;
use crate::ui::avatar::Badge;
use crate::ui::cut;

/// The colour of `status`: online is the success green.
pub fn color(status: Status, t: &Theme) -> Hsla {
    let c = t.colors;
    match status {
        Status::Online => c.success,
        Status::Idle => c.warning,
        Status::DoNotDisturb => c.danger,
        Status::Offline | Status::Unknown => c.muted,
    }
}

/// What others see, in words.
pub fn label(status: Status) -> &'static str {
    match status {
        Status::Online => "Online",
        Status::Idle => "Idle",
        Status::DoNotDisturb => "Do not disturb",
        Status::Offline => "Offline",
        Status::Unknown => "Status unknown",
    }
}

/// A status you can choose, in words.
pub fn choice_label(presence: Presence) -> &'static str {
    match presence {
        Presence::Invisible => "Invisible",
        shown => label(shown.shown(true)),
    }
}

/// How someone who chose `presence` looks to others.
pub fn shape(presence: Presence) -> Status {
    match presence {
        Presence::Invisible => Status::Offline,
        presence => presence.shown(true),
    }
}

/// What choosing `presence` does, in a few words.
pub fn choice_hint(presence: Presence) -> &'static str {
    match presence {
        Presence::Online => "Around and happy to chat",
        Presence::Idle => "Away for a bit",
        Presence::DoNotDisturb => "Tells others you're busy",
        Presence::Invisible => "Look offline, use everything",
        Presence::Unknown => "Chosen in a newer version of YAPP",
    }
}

/// The badge alone, `size` across, on a background of `ring` (it cuts its shapes out
/// of that colour).
pub fn badge(status: Status, size: f32, ring: Hsla, t: &Theme) -> AnyElement {
    let fill = color(status, t);
    let hollow = (size * 0.25).max(2.0);
    let dot = div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .relative()
        .flex()
        .items_center()
        .justify_center();
    let dot = match status {
        Status::Online => dot.bg(fill),
        Status::Idle => dot.bg(fill).overflow_hidden().child(
            // A crescent: a ring-coloured disc over the top left.
            div()
                .absolute()
                .top(px(-size * 0.2))
                .left(px(-size * 0.2))
                .size(px(size * 0.75))
                .rounded_full()
                .bg(ring),
        ),
        Status::DoNotDisturb => dot.bg(fill).child(
            div()
                .w(px(size * 0.6))
                .h(px((size * 0.2).max(1.5)))
                .rounded_full()
                .bg(ring),
        ),
        Status::Offline => dot.border(px(hollow)).border_color(fill).bg(ring),
        // No badge: neither online nor offline.
        Status::Unknown => div(),
    };
    match status {
        Status::Online | Status::Unknown => dot,
        Status::Offline => cut::from(dot, ring, hollow),
        _ => cut::from(dot, ring, 0.0),
    }
    .into_any_element()
}

/// `avatar` (`size` across) with `status` on its bottom-right corner, ringed in the
/// colour behind it (`ring`) so it stands apart from the picture.
pub fn with_status(
    avatar: AnyElement,
    size: f32,
    status: Status,
    ring: Hsla,
    t: &Theme,
) -> AnyElement {
    let badge = crate::ui::avatar::badge_for(size);
    with_badge(avatar, size, status, badge, ring, t)
}

/// The same with a badge of another size, where more than that is on the picture.
pub(crate) fn with_badge(
    avatar: AnyElement,
    size: f32,
    status: Status,
    Badge { dot, ring: border }: Badge,
    ring: Hsla,
    t: &Theme,
) -> AnyElement {
    if status == Status::Unknown {
        return avatar;
    }
    div()
        .flex_none()
        .relative()
        .size(px(size))
        .child(avatar)
        .child(cut::from(
            div()
                .debug_selector(|| "status".into())
                .absolute()
                .right(px(-border - 1.0))
                .bottom(px(-border - 1.0))
                .p(px(border))
                .rounded_full()
                .bg(ring)
                .child(badge(status, dot, ring, t)),
            ring,
            0.0,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_and_choice_has_words() {
        assert_eq!(label(Status::DoNotDisturb), "Do not disturb");
        assert_eq!(label(Status::Offline), "Offline");
        assert_eq!(
            label(Status::Unknown),
            "Status unknown",
            "neither online nor offline"
        );
        assert_eq!(choice_label(Presence::Unknown), "Status unknown");
        assert!(!Presence::ALL.contains(&Presence::Unknown), "never offered");
        assert_eq!(choice_label(Presence::Invisible), "Invisible");
        for p in Presence::ALL {
            assert!(
                !choice_label(p).is_empty() && !choice_hint(p).is_empty(),
                "{p:?}"
            );
            if p != Presence::Invisible {
                assert_eq!(
                    choice_label(p),
                    label(p.shown(true)),
                    "same words as others see"
                );
            }
        }
    }
}
