//! (a) The light round a field's edge: soft blobs along the edge, drawn as GPUI's own
//! shadows, then the field on top, 1 px smaller, so a fine bright rim stays and the rest
//! glows outside. Only shadows and rectangles: the same on all three systems.

use gpui::*;

use crate::ink;

/// The point `along` (in px) the edge of a rounded rectangle, clockwise from the top left.
pub fn on_edge(b: Bounds<Pixels>, r: f32, along: f32) -> Point<Pixels> {
    let (x, y) = (f32::from(b.origin.x), f32::from(b.origin.y));
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (sw, sh, q) = (w - 2.0 * r, h - 2.0 * r, r * std::f32::consts::FRAC_PI_2);
    let mut s = along.rem_euclid(edge(b, r));
    let arc = |cx: f32, cy: f32, from: f32, s: f32| {
        let a = from + s / r;
        point(px(cx + r * a.cos()), px(cy + r * a.sin()))
    };
    use std::f32::consts::{FRAC_PI_2, PI};
    if s < sw {
        return point(px(x + r + s), px(y));
    }
    s -= sw;
    if s < q {
        return arc(x + w - r, y + r, -FRAC_PI_2, s);
    }
    s -= q;
    if s < sh {
        return point(px(x + w), px(y + r + s));
    }
    s -= sh;
    if s < q {
        return arc(x + w - r, y + h - r, 0.0, s);
    }
    s -= q;
    if s < sw {
        return point(px(x + w - r - s), px(y + h));
    }
    s -= sw;
    if s < q {
        return arc(x + r, y + h - r, FRAC_PI_2, s);
    }
    s -= q;
    if s < sh {
        return point(px(x), px(y + h - r - s));
    }
    arc(x + r, y + r, PI, s - sh)
}

/// The length of that edge.
pub fn edge(b: Bounds<Pixels>, r: f32) -> f32 {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    2.0 * (w + h - 4.0 * r) + std::f32::consts::TAU * r
}

fn blob(at: Point<Pixels>, wide: f32, blur: f32, color: Hsla, window: &mut Window) {
    let b = Bounds::centered_at(at, size(px(wide), px(wide)));
    let shadow = BoxShadow::new(px(0.0), px(0.0), color).blur_radius(px(blur));
    window.paint_drop_shadows(b, Corners::all(px(wide / 2.0)), &[shadow]);
}

/// The colour `at` (0 the head, 1 the tail) the light: warm, white, blue.
fn tint(at: f32) -> Hsla {
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let (warm, white, blue) = ([1.0, 0.62, 0.42], [1.0, 1.0, 1.0], [0.45, 0.55, 1.0]);
    let [r, g, b] = match at < 0.35 {
        true => mix(warm, white, at / 0.35),
        false => mix(white, blue, (at - 0.35) / 0.65),
    };
    Rgba { r, g, b, a: 1.0 }.into()
}

/// The field at `b` with corners `r`: `lit` 0 to 1, the light `at` 0 to 1 of its way round.
pub fn field(b: Bounds<Pixels>, r: f32, lit: f32, at: f32, window: &mut Window) {
    let outer = b.dilate(px(1.0));
    let (ro, round) = (r + 1.0, edge(outer, r + 1.0));
    if lit > 0.003 {
        // An even breath all round, so the field stays lit where the light isn't.
        let even = BoxShadow::new(px(0.0), px(0.0), white().opacity(0.10 * lit));
        window.paint_drop_shadows(b, Corners::all(px(r)), &[even.blur_radius(px(14.0))]);
    }
    window.paint_quad(quad(
        outer,
        px(ro),
        rgb(ink::LINE),
        px(0.0),
        white(),
        BorderStyle::Solid,
    ));
    if lit > 0.003 {
        let head = at * round;
        const WIDE: usize = 16;
        for i in 0..WIDE {
            let t = i as f32 / (WIDE - 1) as f32;
            let strong = (t * std::f32::consts::PI).sin().powf(1.3);
            let p = on_edge(outer, ro, head - t * 340.0);
            blob(p, 30.0, 13.0, tint(t).opacity(0.34 * strong * lit), window);
        }
        const FINE: usize = 44;
        for i in 0..FINE {
            let t = i as f32 / (FINE - 1) as f32;
            let strong = (t * std::f32::consts::PI).sin();
            let p = on_edge(outer, ro, head - t * 340.0);
            blob(p, 9.0, 2.5, tint(t).opacity(0.5 * strong * lit), window);
        }
    }
    window.paint_quad(quad(
        b,
        px(r),
        rgb(ink::FIELD),
        px(0.0),
        white(),
        BorderStyle::Solid,
    ));
}
