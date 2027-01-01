//! Shapes that are cut out of what they lie on: a status mark and its rim, faces that overlap,
//! the round corners of a video. GPUI can't cut, so a cut is painted in the colour of the
//! ground, and whoever draws one is told that colour. [`from`] lets a test hold the two
//! together (`testing::fits`): a ground that changes takes its cuts along.

use gpui::{Div, Hsla};

/// `shape` is, or has in it, a cut in the colour of the `ground` it lies on. What's in it
/// reaches from its edge inwards; a border is `line` wide. It has to be `relative` or `absolute`.
pub(crate) fn from(shape: Div, ground: Hsla, line: f32) -> Div {
    #[cfg(test)]
    let shape = testing::noted(shape, ground, line);
    #[cfg(not(test))]
    let _ = (ground, line);
    shape
}

#[cfg(test)]
pub(crate) mod testing {
    use std::cell::RefCell;

    use gpui::{
        Bounds, Div, Hsla, ParentElement as _, Pixels, Rgba, Styled as _, VisualTestContext,
        canvas, px,
    };

    use yapp_client_core::Appearance;

    use crate::appearance;
    use crate::motion::frames::a_second;
    use crate::shell_fixture::Opened;
    use crate::theme::contrast::over;

    thread_local! {
        static CUTS: RefCell<Vec<(Bounds<Pixels>, Hsla)>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn noted(shape: Div, ground: Hsla, line: f32) -> Div {
        let note = move |at: Bounds<Pixels>, _: &mut _, _: &mut _| {
            CUTS.with_borrow_mut(|cuts| cuts.push((at.dilate(px(line)), ground)));
        };
        shape.child(canvas(note, |_, _, _, _| {}).absolute().inset_0())
    }

    /// `area` of `o` has at least `least` cuts, in dark and in light, each in the colour of what
    /// it lies on.
    pub(crate) fn fits(o: &mut Opened<'_>, area: &'static str, least: usize) {
        for look in [Appearance::Dark, Appearance::Light] {
            o.shell(|_, _, cx| appearance::choose(look, cx));
            // A menu that still grows isn't under its rows yet.
            a_second(o.cx);
            let (cuts, wrong) = wrong_grounds(area, o.cx);
            assert!(wrong.is_empty(), "{look:?}: {wrong:#?}");
            assert!(cuts >= least, "{look:?}: {cuts} cuts in {area}");
        }
    }

    /// How many cuts `area` has, and those that aren't in the colour of what they lie on. What
    /// lies on `area` as a whole, such as a menu, has to be away.
    fn wrong_grounds(area: &'static str, cx: &mut VisualTestContext) -> (usize, Vec<String>) {
        CUTS.take();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let inside = cx
            .debug_bounds(area)
            .unwrap_or_else(|| panic!("{area} drawn"));
        let cuts: Vec<_> = (CUTS.take().into_iter())
            .filter(|(at, _)| at.intersects(&inside))
            .collect();
        let wrong = cuts.iter().filter_map(|(at, told)| {
            let lies_on = ground_under(*at, cx);
            let told = Rgba::from(*told);
            let same = |a: f32, b: f32| (a - b).abs() < 0.006;
            let right =
                same(told.r, lies_on.r) && same(told.g, lies_on.g) && same(told.b, lies_on.b);
            (!right).then(|| format!("{area}: cut in {told:?} on {lies_on:?} at {at:?}"))
        });
        (cuts.len(), wrong.collect())
    }

    /// Everything painted that reaches past `at` on all sides, one over the other.
    fn ground_under(at: Bounds<Pixels>, cx: &mut VisualTestContext) -> Rgba {
        cx.update(|window, _| {
            let around = at.dilate(px(1.0)).scale(window.scale_factor());
            let mut ground = gpui::white();
            for quad in window.painted_quads() {
                // A large box is painted in strips: as many quads, each seen in its own part.
                let under = around.intersect(&quad.bounds) == around
                    && quad.content_mask.bounds.contains(&around.center());
                if let Some(color) = quad.background.as_solid().filter(|_| under) {
                    ground = over(color, ground).into();
                }
            }
            ground.into()
        })
    }
}
