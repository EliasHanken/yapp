//! (b) Dots that melt together and part, two ways from the same field: a path traced round it
//! each frame, and a small picture of it computed by us.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::*;

/// The orb's side in px; its dots stay within.
pub const SIDE: f32 = 120.0;
const DOTS: usize = 5;

/// Each dot's middle and radius at `t` seconds.
fn dots(t: f32) -> [[f32; 3]; DOTS] {
    // Every five seconds they gather into one and part again.
    let apart = 0.5 - 0.5 * (t * std::f32::consts::TAU / 5.0).cos();
    std::array::from_fn(|i| {
        let a = i as f32 / DOTS as f32 * std::f32::consts::TAU + t * 0.9;
        let far = (8.0 + 26.0 * apart) * (1.0 + 0.16 * (t * 2.1 + i as f32 * 1.7).sin());
        let r = 17.0 - 6.5 * apart + 1.5 * (t * 2.7 + i as f32).sin();
        [SIDE / 2.0 + far * a.cos(), SIDE / 2.0 + far * a.sin(), r]
    })
}

/// How far a point is from the melted shape: below 0 inside.
fn far(dots: &[[f32; 3]], x: f32, y: f32) -> f32 {
    const MELT: f32 = 11.0;
    let mut d = f32::MAX;
    for &[cx, cy, r] in dots {
        let one = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r;
        let h = (MELT - (d - one).abs()).max(0.0) / MELT;
        d = d.min(one) - h * h * MELT * 0.25;
    }
    d
}

/// The outline as a path at `origin`, traced on a grid (marching squares), with a curve
/// through the middle of each step.
pub fn outline(t: f32, origin: Point<Pixels>, scale: f32) -> Option<Path> {
    const CELL: f32 = 2.0;
    const N: usize = (SIDE / CELL) as usize + 1;
    let dots = dots(t);
    let mut f = [0.0f32; N * N];
    for y in 0..N {
        for x in 0..N {
            f[y * N + x] = far(&dots, x as f32 * CELL, y as f32 * CELL);
        }
    }
    // A crossing is known by the grid's edge it is on: twice the corner, +1 for the one down.
    let cross = |e: usize| {
        let (c, down) = (e / 2, e % 2 == 1);
        let (a, b) = (f[c], f[if down { c + N } else { c + 1 }]);
        let s = a / (a - b);
        let (x, y) = ((c % N) as f32, (c / N) as f32);
        match down {
            true => (x * CELL, (y + s) * CELL),
            false => ((x + s) * CELL, y * CELL),
        }
    };
    let mut next: HashMap<usize, usize> = HashMap::new();
    for y in 0..N - 1 {
        for x in 0..N - 1 {
            let c = y * N + x;
            let inside = |i: usize| (f[i] < 0.0) as usize;
            let kind = inside(c) | inside(c + 1) << 1 | inside(c + N + 1) << 2 | inside(c + N) << 3;
            let (top, right, bottom, left) = (2 * c, 2 * (c + 1) + 1, 2 * (c + N), 2 * c + 1);
            // Inside stays on the right hand, so the steps join into rings.
            let steps: &[(usize, usize)] = match kind {
                1 => &[(top, left)],
                2 => &[(right, top)],
                3 => &[(right, left)],
                4 => &[(bottom, right)],
                5 => &[(top, left), (bottom, right)],
                6 => &[(bottom, top)],
                7 => &[(bottom, left)],
                8 => &[(left, bottom)],
                9 => &[(top, bottom)],
                10 => &[(right, top), (left, bottom)],
                11 => &[(right, bottom)],
                12 => &[(left, right)],
                13 => &[(top, right)],
                14 => &[(left, top)],
                _ => &[],
            };
            next.extend(steps.iter().copied());
        }
    }
    let mut path = PathBuilder::fill();
    while let Some(&first) = next.keys().min() {
        let mut ring = vec![];
        let mut at = first;
        while let Some(to) = next.remove(&at) {
            let (x, y) = cross(at);
            ring.push(origin + point(px(x * scale), px(y * scale)));
            at = to;
        }
        if ring.len() < 3 {
            continue;
        }
        let half = |a: Point<Pixels>, b: Point<Pixels>| point((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        path.move_to(half(ring[ring.len() - 1], ring[0]));
        for i in 0..ring.len() {
            path.curve_to(half(ring[i], ring[(i + 1) % ring.len()]), ring[i]);
        }
        path.close();
    }
    path.build().ok()
}

/// The picture way, `side` pixels square: a ball lit from above with its own soft glow.
pub fn picture(t: f32, side: usize) -> Arc<RenderImage> {
    let dots = dots(t);
    let step = SIDE / side as f32;
    let mut bgra = vec![0u8; side * side * 4];
    for (y, row) in bgra.chunks_exact_mut(side * 4).enumerate() {
        let py = (y as f32 + 0.5) * step;
        for (x, out) in row.chunks_exact_mut(4).enumerate() {
            let at = (x as f32 + 0.5) * step;
            let d = far(&dots, at, py);
            // Outside: a glow that falls off. Inside: lighter towards the top, darker at the rim.
            let rim = (SIDE / 2.0 - (at - SIDE / 2.0).hypot(py - SIDE / 2.0)) / 14.0;
            let glow = 0.42 * (-d.max(0.0) / 6.0).exp() * rim.clamp(0.0, 1.0);
            let deep = (-d / 13.0).clamp(0.0, 1.0);
            let ball = (1.0 - (1.0 - deep).powi(2)).sqrt();
            let cover = (0.5 - d / step).clamp(0.0, 1.0);
            let body = 1.0 - 0.34 * ball * (py / SIDE);
            let alpha = cover + (1.0 - cover) * glow;
            let light = (body * cover + (1.0 - cover) * glow) / alpha.max(0.001);
            let l = (light.min(1.0) * 255.0) as u8;
            // A breath of blue low down, as in the ink look.
            let warm = (l as f32 * (0.90 + 0.10 * (1.0 - py / SIDE))) as u8;
            out.copy_from_slice(&[l, warm, warm, (alpha * 255.0) as u8]);
        }
    }
    let buffer = image::RgbaImage::from_raw(side as u32, side as u32, bgra).expect("the size fits");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}
