//! A segmented control: a few choices side by side in one rounded strip, the chosen one
//! filled as the main action is, which glides from one to the next. For assistive technology, a
//! radio group of radio buttons. The owner adds each [`segment`] with its own click handler.

use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use crate::paged::find::Findable as _;
use crate::theme::Theme;
use crate::theme::contrast::over;
use crate::ui::focus::ring_around;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::press::ROUND;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// Half of how high a strip of one line is: of more lines, its corners go round the choices in
/// them as closely.
const CORNER: f32 = 19.0;

/// The strip, named `name` for assistive technology. Add the segments as children.
pub fn segmented(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let fill = pill(Look::new(t.colors.act, ROUND));
    strip(id, name, t).flex_wrap().child(fill)
}

/// How high a control in a message field is, and how round: less than the field's own corners by
/// what's between the two.
pub const LOW: f32 = 26.0;
pub const LOW_CORNER: f32 = 8.0;
/// Between the strip's edge and the chosen one, in a [`segmented_low`].
const INSET: f32 = 3.0;
/// The keyboard's ring in it, which lies between its edge and the pill.
const LOW_RING: f32 = 2.0;

/// What a button in a message field lies on, and the strip of a [`segmented_low`].
pub fn low_ground(t: &Theme) -> Hsla {
    // As strong as it has to be to be seen on white, and half as much on black.
    let by = if t.colors.bg.l < 0.5 { 0.52 } else { 1.0 };
    t.colors.fill.opacity(by)
}

/// A low strip with small corners, as it is in the message field. Its choices are
/// [`low_segment`]s.
pub fn segmented_low(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let chosen = pill(Look::new(t.colors.act, LOW_CORNER - INSET));
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        .h(px(LOW))
        .px(px(INSET))
        .rounded(px(LOW_CORNER))
        .bg(low_ground(t))
        .child(chosen)
}

/// One choice of a [`segmented_low`], `wide`. A press counts as high as the strip is, and the
/// pill is lower.
pub fn low_segment(
    id: impl Into<ElementId>,
    label: &'static str,
    wide: f32,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .relative()
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(chosen.into())
        .focusable()
        .tab_stop(true)
        .flex_none()
        .w(px(wide))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(LOW_CORNER))
        .border(px(LOW_RING))
        .border_color(gpui::transparent_black())
        .text_size(px(t.size.small))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .text_color(ink(t)[usize::from(chosen)])
        .when(chosen, |d| {
            let sides = px(-LOW_RING);
            let ends = px(INSET - LOW_RING);
            d.child(here().left(sides).right(sides).top(ends).bottom(ends))
        })
        .when(!chosen, |d| d.hover(|s| s.text_color(c.text)))
        // No shadow: that fills what it's around, and would lie over the pill.
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(words(label, chosen, ink(t)))
        .when(chosen, |d| d.takes_found_keys())
}

/// The same for [`shape_segment`]s, whose colours mean something and have to stay true: the
/// chosen one is quietly filled.
pub fn segmented_shapes(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let fill = pill(Look::new(t.colors.selected, ROUND));
    strip(id, name, t).child(fill)
}

/// What a [`shape_segment`] lies on, in a strip on `under`: its shape is cut out of that.
pub fn shape_ground(chosen: bool, under: Hsla, t: &Theme) -> Hsla {
    let strip = over(t.colors.fill, under).into();
    match chosen {
        true => over(t.colors.selected, strip).into(),
        false => strip,
    }
}

fn strip(id: impl Into<ElementId>, name: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(CORNER))
        .bg(t.colors.fill)
}

/// One choice in the strip, as wide as its share of it. A longer word gets more where the strip
/// is narrow, and what still has no room goes on the next line.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    choice(id, label.clone(), chosen, [ink(t)[1], t.colors.act], t)
        .flex_1()
        .flex()
        .justify_center()
        .py(px(5.0))
        .px(Theme::space(3))
        .child(words(label, chosen, ink(t)))
}

/// One choice of [`segmented_shapes`], shown by its `shape`, only as wide as that is, and what
/// choosing it does (`hint`) on hover; the chosen one says its word too.
pub fn shape_segment(
    id: impl Into<ElementId>,
    shape: AnyElement,
    label: &'static str,
    hint: &'static str,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let ink = [t.colors.soft, t.colors.text];
    choice(id, label, chosen, [ink[1], t.colors.selected], t)
        .aria_description(hint)
        .tip(Tooltip::builder(format!("{label}: {hint}"), *t))
        .flex()
        .items_center()
        .gap(px(6.0))
        .py(px(5.0))
        .px(px(8.0))
        .child(shape)
        .map(|d| match chosen {
            true => d.min_w_0().child(words(label, chosen, ink)),
            false => d.flex_none(),
        })
}

/// A [`segment`]'s words: at rest, and chosen.
fn ink(t: &Theme) -> [Hsla; 2] {
    [t.colors.soft, t.colors.on_act]
}

/// A choice in the strip, for the caller to fill, that the keyboard reaches. Chosen, its words
/// are in `lit`, on the strip's pill of `fill`.
fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    [lit, fill]: [Hsla; 2],
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(chosen.into())
        .focusable()
        .tab_stop(true)
        .rounded_full()
        .text_size(px(t.size.small))
        .cursor_pointer()
        // For the keyboard's ring; what marks the chosen one is the strip's.
        .border_1()
        .border_color(gpui::transparent_black())
        .map(|d| match chosen {
            true => d
                .text_color(lit)
                .font_weight(FontWeight::SEMIBOLD)
                .child(here().inset(px(-1.0))),
            false => d
                .text_color(c.soft)
                .hover(|s| s.bg(c.hover).text_color(c.text)),
        })
        .focus_visible(|s| match chosen {
            // The ring fills what it's around, so the pill is drawn over it again.
            true => s.shadow(ring_around(&c)).bg(fill),
            false => s.border_color(c.focus_ring),
        })
        .when(chosen, |d| d.takes_found_keys())
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, Render, TestAppContext, Window};

    use yapp_domain::Status;

    use super::*;
    use crate::a11y_tree;
    use crate::status;
    use crate::theme::contrast::ratio;

    struct Levels;

    impl Render for Levels {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            segmented("levels", "Noise suppression", &t)
                .child(segment("off", "Off", false, &t))
                .child(segment("standard", "Standard", false, &t))
                .child(segment("strong", "Strong", true, &t))
        }
    }

    #[gpui::test]
    fn it_is_a_named_radio_group_of_its_choices(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Levels);
        let tree = a11y_tree::tree(cx);
        let group = tree.one("RadioGroup");
        assert_eq!(group.label.as_deref(), Some("Noise suppression"));
        let labels: Vec<_> = tree
            .children_of(group)
            .iter()
            .map(|n| (n.role.as_str(), n.label.as_deref()))
            .collect();
        assert_eq!(
            labels,
            [
                ("RadioButton", Some("Off")),
                ("RadioButton", Some("Standard")),
                ("RadioButton", Some("Strong")),
            ]
        );
    }

    /// Three choices in a strip `wide` across, and each by itself under it, as wide as its words
    /// are.
    struct Across(f32);

    const ACROSS: [(&str, &str); 3] = [
        ("Off", "alone-Off"),
        ("5 seconds", "alone-5 seconds"),
        ("10 seconds", "alone-10 seconds"),
    ];

    impl Render for Across {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let one = |id: &'static str, label: &'static str| {
                segment(id, label, label == "5 seconds", &t).debug_selector(move || id.to_owned())
            };
            let choices = ACROSS.map(|(label, _)| one(label, label));
            let alone = ACROSS.map(|(label, id)| div().flex().child(one(id, label).flex_none()));
            div()
                .child(
                    div()
                        .w(px(self.0))
                        .child(segmented("undo", "Undo Send", &t).children(choices)),
                )
                .children(alone)
        }
    }

    /// Where the choices are in a strip `wide` across, each with room for its words.
    fn across(wide: f32, cx: &mut TestAppContext) -> [gpui::Bounds<gpui::Pixels>; 3] {
        let (_, cx) = cx.add_window_view(|_, _| Across(wide));
        ACROSS.map(|(label, alone)| {
            let at = cx.debug_bounds(label).expect(label);
            let needs = cx.debug_bounds(alone).expect(alone).size.width;
            assert!(
                at.size.width >= needs - px(0.5),
                "{label}: {at:?}, {needs:?}"
            );
            assert!(at.right() <= px(wide), "{label}: {at:?}");
            at
        })
    }

    #[gpui::test]
    fn with_room_enough_the_choices_are_as_wide_as_each_other(cx: &mut TestAppContext) {
        let [off, five, ten] = across(360.0, cx);
        for other in [five, ten] {
            assert!((off.size.width - other.size.width).abs() < px(1.0));
            assert_eq!(off.top(), other.top());
        }
    }

    #[gpui::test]
    fn a_longer_word_gets_more_of_a_narrow_strip(cx: &mut TestAppContext) {
        let [off, five, ten] = across(264.0, cx);
        assert_eq!([off.top(); 2], [five.top(), ten.top()]);
    }

    #[gpui::test]
    fn what_has_no_room_goes_on_the_next_line(cx: &mut TestAppContext) {
        let [off, _, ten] = across(160.0, cx);
        assert!(ten.top() >= off.bottom(), "{off:?}, {ten:?}");
    }

    #[test]
    fn a_status_keeps_its_colour_chosen_or_not() {
        for t in [false, true].map(Theme::load) {
            for chosen in [false, true] {
                let ground = shape_ground(chosen, t.colors.panel, &t).into();
                for shown in [
                    Status::Online,
                    Status::Idle,
                    Status::DoNotDisturb,
                    Status::Offline,
                ] {
                    let seen = ratio(status::color(shown, &t).into(), ground);
                    assert!(seen >= 3.0, "{shown:?}, chosen {chosen}: {seen}");
                }
            }
        }
    }
}
