//! Drawn people in drawn rooms, with their exact outline known: what the edge check
//! composites. Everything is a signed distance to a simple shape, so the true matte is
//! exact to a fraction of a pixel, at any place and moment. Nobody real is in here.

use super::super::frame::I420;

pub(super) const W: usize = 1280;
pub(super) const H: usize = 720;

type Rgb = [f32; 3];

/// Who sits where, and how they move.
pub(super) struct Scene {
    pub(super) name: &'static str,
    hair: Rgb,
    shirt: Rgb,
    room: Room,
    headphones: bool,
    hand: bool,
    /// Where the person is after `t` seconds, from the middle, in pixels.
    path: fn(f32) -> (f32, f32),
    /// How far the camera has turned then: how far the whole room is off, in pixels.
    turned: fn(f32) -> (f32, f32),
}

#[derive(Clone, Copy)]
enum Room {
    /// A dim brown wall, about as dark as dark hair and a black shirt.
    Dim,
    /// A light wall with a window, shelves and books.
    Light,
    /// A wall as bright as the shirt and the skin, of another colour.
    Alike,
    /// Wallpaper: small shapes all over, no two alike.
    Papered,
    /// The same small shape over and over.
    Tiled,
    /// One colour all over.
    Plain,
}

const fn still(_: f32) -> (f32, f32) {
    (0.0, 0.0)
}

/// Side to side as someone talks: at most about 170 pixels a second.
fn sway(t: f32) -> (f32, f32) {
    let a = t * std::f32::consts::TAU * 0.6;
    (45.0 * a.sin(), 8.0 * (2.0 * a).sin())
}

/// Leaning over quickly and back: at most about 900 pixels a second.
fn lean(t: f32) -> (f32, f32) {
    let a = t * std::f32::consts::TAU * 0.8;
    (180.0 * a.sin(), 20.0 * a.sin().abs())
}

/// The camera turning from side to side, at most `fastest` pixels a second.
fn turning(t: f32, fastest: f32) -> (f32, f32) {
    let a = t * std::f32::consts::TAU * 0.5;
    let far = fastest / (std::f32::consts::TAU * 0.5);
    (far * a.sin(), 0.2 * far * (a * 1.3).sin())
}

/// A laptop on someone's knees, one carried about, and a phone in a hand on the move.
fn nudged(t: f32) -> (f32, f32) {
    turning(t, 150.0)
}
fn carried(t: f32) -> (f32, f32) {
    turning(t, 360.0)
}
fn swung(t: f32) -> (f32, f32) {
    turning(t, 720.0)
}

pub(super) fn scenes() -> Vec<Scene> {
    let dark = [38.0, 26.0, 22.0];
    let black = [20.0, 20.0, 24.0];
    let base = Scene {
        name: "",
        hair: dark,
        shirt: black,
        room: Room::Dim,
        headphones: true,
        hand: false,
        path: still,
        turned: still,
    };
    let blue = [60.0, 84.0, 130.0];
    let turned = |name, room, path, turned| Scene {
        name,
        shirt: blue,
        room,
        path,
        turned,
        ..base
    };
    vec![
        Scene {
            name: "dim, still",
            ..base
        },
        Scene {
            name: "light, still",
            shirt: [60.0, 84.0, 130.0],
            room: Room::Light,
            hand: true,
            ..base
        },
        Scene {
            name: "alike, still",
            hair: [150.0, 116.0, 70.0],
            shirt: [176.0, 130.0, 120.0],
            room: Room::Alike,
            headphones: false,
            ..base
        },
        Scene {
            name: "dim, swaying",
            path: sway,
            ..base
        },
        Scene {
            name: "light, swaying",
            shirt: [60.0, 84.0, 130.0],
            room: Room::Light,
            hand: true,
            path: sway,
            ..base
        },
        Scene {
            name: "light, leaning",
            shirt: [60.0, 84.0, 130.0],
            room: Room::Light,
            path: lean,
            ..base
        },
        // The camera, or all behind the person, on the move.
        turned("light, nudged", Room::Light, still, nudged),
        turned("light, carried", Room::Light, still, carried),
        turned("light, swung", Room::Light, still, swung),
        turned("plain, carried", Room::Plain, still, carried),
        turned("plain, leaning", Room::Plain, lean, still),
        turned("tiled, carried", Room::Tiled, still, carried),
        turned("tiled, swung", Room::Tiled, still, swung),
        turned("tiled, leaning", Room::Tiled, lean, still),
        turned("papered, nudged", Room::Papered, still, nudged),
        turned("papered, carried", Room::Papered, still, carried),
        turned("papered, swung", Room::Papered, still, swung),
        turned("papered, swaying", Room::Papered, sway, still),
        turned("papered, leaning", Room::Papered, lean, still),
        turned("papered, both", Room::Papered, sway, carried),
    ]
}

/// One frame of a scene, and the truth about it.
pub(super) struct Shot {
    /// As a camera would give it, noise included.
    pub(super) frame: I420,
    /// The person and the room apart, without noise.
    pub(super) person: I420,
    pub(super) room: I420,
    /// How much of each pixel is the person, 0..=1.
    pub(super) matte: Vec<f32>,
    /// Pixels to the outline, negative inside the person.
    pub(super) distance: Vec<f32>,
}

impl Scene {
    pub(super) fn shot(&self, n: u32) -> Shot {
        let (dx, dy) = (self.path)(n as f32 / 30.0);
        let (rx, ry) = (self.turned)(n as f32 / 30.0);
        let mut person = vec![[0.0; 3]; W * H];
        let mut room = vec![[0.0; 3]; W * H];
        let mut mixed = vec![[0.0; 3]; W * H];
        let mut matte = vec![0.0; W * H];
        let mut distance = vec![0.0; W * H];
        for i in 0..W * H {
            let (x, y) = ((i % W) as f32 + 0.5, (i / W) as f32 + 0.5);
            let seen = self.person_at(x - dx - 640.0, y - dy);
            room[i] = self.room.at(x - rx, y - ry);
            person[i] = seen.colour;
            matte[i] = seen.matte;
            distance[i] = seen.distance;
            mixed[i] = mix(room[i], seen.colour, seen.matte);
        }
        let mut frame = i420(&mixed);
        add_noise(&mut frame, n);
        Shot {
            frame,
            person: i420(&person),
            room: i420(&room),
            matte,
            distance,
        }
    }

    /// The person at `x` (from their middle) and `y`, painted back to front.
    fn person_at(&self, x: f32, y: f32) -> Seen {
        let mut seen = Seen {
            colour: self.shirt,
            matte: 0.0,
            distance: f32::MAX,
        };
        let skin = [205.0, 158.0, 132.0];
        let light = 1.0 - (x + 60.0).abs() / 900.0 + 0.05 * (y / 37.0).sin();
        // Hair behind the head, bumpy, with loose strands.
        let angle = (y - 262.0).atan2(x);
        let bumps = 4.0 * (angle * 9.0).sin() + 2.5 * (angle * 23.0).sin();
        let hair = ellipse(x, y - 262.0, 112.0, 128.0) - bumps;
        let hair = hair.max(y - 350.0);
        let strand_light = 0.85 + 0.3 * ((x * 0.35 + y * 0.12).sin() * 0.5 + 0.5);
        for k in 0..9 {
            let a = -2.8 + 0.31 * k as f32;
            let (c, s) = (a.cos(), a.sin());
            let from = (106.0 * c, 262.0 + 122.0 * s);
            let to = (132.0 * c + 7.0, 262.0 + (143.0 + (k % 3) as f32 * 5.0) * s);
            seen.paint(line(x, y, from, to) - 1.6, scale(self.hair, 1.1));
        }
        seen.paint(hair, scale(self.hair, strand_light));
        // Neck, then shoulders and chest with folds in the shirt.
        let neck = block(x, y - 440.0, 46.0, 80.0, 20.0);
        seen.paint(neck, scale(skin, 0.72 * light));
        let folds = 0.9 + 0.12 * (x * 0.03 + (y * 0.02).sin() * 2.0).sin();
        let shoulders = block(x, y - 720.0, 285.0, 222.0, 120.0);
        let shirt = smooth_union(shoulders, block(x, y - 530.0, 85.0, 40.0, 30.0), 40.0);
        seen.paint(shirt, scale(self.shirt, folds * light));
        seen.paint(ellipse(x, y - 492.0, 52.0, 26.0), scale(skin, 0.78 * light));
        // The face.
        let round = 1.06 - 0.28 * (x / 92.0).powi(2) - 0.06 * ((y - 300.0) / 120.0);
        seen.paint(
            ellipse(x, y - 300.0, 88.0, 116.0),
            scale(skin, round * light),
        );
        let side = x.abs();
        seen.paint(block(side - 36.0, y - 262.0, 19.0, 4.0, 3.0), self.hair);
        seen.paint(
            ellipse(side - 36.0, y - 284.0, 15.0, 8.0),
            [236.0, 232.0, 228.0],
        );
        seen.paint(
            ellipse(side - 36.0, y - 284.0, 7.0, 7.0),
            [52.0, 38.0, 32.0],
        );
        seen.paint(ellipse(x + 3.0, y - 326.0, 13.0, 9.0), scale(skin, 0.86));
        seen.paint(ellipse(x, y - 362.0, 27.0, 7.0), [168.0, 88.0, 86.0]);
        // The fringe.
        let fringe = ellipse(x + 16.0, y - 196.0, 96.0, 44.0) - bumps * 0.6;
        seen.paint(fringe, scale(self.hair, strand_light));
        if self.headphones {
            let band = (ellipse(x, y - 268.0, 116.0, 140.0).abs() - 7.0).max(y - 262.0);
            seen.paint(band, [34.0, 34.0, 38.0]);
            seen.paint(
                block(side - 108.0, y - 290.0, 19.0, 44.0, 16.0),
                [26.0, 26.0, 30.0],
            );
        }
        if self.hand {
            let tone = scale(skin, 0.95);
            seen.paint(
                line(x, y, (330.0, 740.0), (268.0, 470.0)) - 34.0,
                scale(self.shirt, 1.1),
            );
            seen.paint(block(x - 262.0, y - 420.0, 36.0, 42.0, 18.0), tone);
            for (k, reach) in [62.0, 78.0, 82.0, 72.0].into_iter().enumerate() {
                let foot = 234.0 + 19.0 * k as f32;
                let tip = (foot + 7.0 * (k as f32 - 1.5), 392.0 - reach);
                seen.paint(line(x, y, (foot, 392.0), tip) - 8.0, tone);
            }
            seen.paint(line(x, y, (232.0, 430.0), (196.0, 392.0)) - 9.0, tone);
        }
        seen
    }
}

struct Seen {
    colour: Rgb,
    matte: f32,
    distance: f32,
}

impl Seen {
    /// A shape in front of what's there. A camera's edges are about two pixels wide.
    fn paint(&mut self, distance: f32, colour: Rgb) {
        let cover = (0.5 - distance / 2.0).clamp(0.0, 1.0);
        self.colour = if self.matte == 0.0 && cover > 0.0 {
            colour
        } else {
            mix(self.colour, colour, cover)
        };
        self.matte = 1.0 - (1.0 - self.matte) * (1.0 - cover);
        self.distance = self.distance.min(distance);
    }
}

impl Room {
    fn at(self, x: f32, y: f32) -> Rgb {
        let lamp = (-((x - 190.0).powi(2) + (y - 260.0).powi(2)) / 60_000.0).exp();
        let shelf = |colour: Rgb| {
            // Three shelves of books: hard edges, many colours.
            let row = ((y - 60.0) / 130.0).floor();
            let up = y - 60.0 - row * 130.0;
            let book = (x / 23.0).floor();
            let tone = (book * 12.9898 + row * 78.233).sin() * 43_758.547;
            let tone = tone - tone.floor();
            match (0.0..3.0).contains(&row) && x > 700.0 {
                true if up > 118.0 => [92.0, 66.0, 44.0],
                true if up > 22.0 + 40.0 * tone => [
                    60.0 + 150.0 * tone,
                    170.0 - 120.0 * tone,
                    70.0 + 90.0 * (tone * 7.0).sin().abs(),
                ],
                _ => colour,
            }
        };
        match self {
            Room::Dim => {
                let wall = [74.0 - x * 0.02, 50.0 - x * 0.014, 38.0 - x * 0.01];
                let grain = 1.0 + 0.08 * (x * 0.21).sin() * (y * 0.017).sin();
                let picture = block(x - 960.0, y - 230.0, 110.0, 80.0, 1.0);
                let wall = mix(scale(wall, grain), [226.0, 178.0, 110.0], 0.7 * lamp);
                match picture {
                    d if d < -9.0 => [96.0, 98.0 + (x * 0.2).sin() * 30.0, 92.0],
                    d if d < 0.0 => [32.0, 24.0, 20.0],
                    _ => wall,
                }
            }
            Room::Light => {
                let window = block(x - 260.0, y - 230.0, 170.0, 190.0, 1.0);
                let bars = (x - 260.0).abs() < 5.0 || (y - 230.0).abs() < 5.0;
                match window {
                    d if d < 0.0 && !bars => [214.0, 230.0, 246.0],
                    d if d < 14.0 => [244.0, 242.0, 238.0],
                    _ => shelf([196.0, 190.0, 178.0]),
                }
            }
            Room::Papered | Room::Tiled => {
                // In each square of 34 pixels a disc, papered ones of their own size, place
                // and tone.
                let (i, j) = ((x / 34.0).floor(), (y / 34.0).floor());
                let odd = |k: f32| {
                    if matches!(self, Room::Tiled) {
                        return 0.5;
                    }
                    let v = (i * 12.9898 + j * 78.233 + k).sin() * 43_758.547;
                    v - v.floor()
                };
                let (cx, cy) = (12.0 + 10.0 * odd(1.0), 12.0 + 10.0 * odd(2.0));
                let disc = (x - i * 34.0 - cx).hypot(y - j * 34.0 - cy) - 6.0 - 5.0 * odd(3.0);
                let (wall, tone) = ([196.0, 190.0, 178.0], odd(4.0));
                let shape = [90.0 + 90.0 * tone, 150.0 - 80.0 * tone, 120.0];
                mix(wall, shape, (0.5 - disc / 2.0).clamp(0.0, 1.0))
            }
            Room::Plain => [196.0, 190.0, 178.0],
            Room::Alike => {
                let wall = [118.0, 150.0, 138.0];
                let lines = if (x / 90.0).fract() < 0.05 { 0.88 } else { 1.0 };
                shelf(scale(wall, lines * (1.0 + 0.1 * lamp)))
            }
        }
    }
}

fn scale(c: Rgb, by: f32) -> Rgb {
    c.map(|v| (v * by).clamp(0.0, 255.0))
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Close to the true distance near the edge, which is where it counts.
fn ellipse(x: f32, y: f32, rx: f32, ry: f32) -> f32 {
    let k = (x / rx).hypot(y / ry);
    let slope = (x / (rx * rx)).hypot(y / (ry * ry));
    if slope < 1e-6 {
        -rx.min(ry)
    } else {
        k * (k - 1.0) / slope
    }
}

/// A box with half sides `hw`, `hh` and corners rounded by `r`.
fn block(x: f32, y: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let (qx, qy) = (x.abs() - hw + r, y.abs() - hh + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn line(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py, bx, by) = (x - a.0, y - a.1, b.0 - a.0, b.1 - a.1);
    let along = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    (px - bx * along).hypot(py - by * along)
}

fn smooth_union(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

/// BT.601, limited range, as cameras send.
fn i420(rgb: &[Rgb]) -> I420 {
    let mut out = I420::new(W, H);
    for (y, [r, g, b]) in out.y.iter_mut().zip(rgb) {
        *y = (16.0 + 0.257 * r + 0.504 * g + 0.098 * b).round() as u8;
    }
    for i in 0..W * H / 4 {
        let at = (i / (W / 2)) * 2 * W + (i % (W / 2)) * 2;
        let four = [rgb[at], rgb[at + 1], rgb[at + W], rgb[at + W + 1]];
        let [r, g, b]: Rgb = std::array::from_fn(|c| four.iter().map(|p| p[c]).sum::<f32>() / 4.0);
        out.u[i] = (128.0 - 0.148 * r - 0.291 * g + 0.439 * b).round() as u8;
        out.v[i] = (128.0 + 0.439 * r - 0.368 * g - 0.071 * b).round() as u8;
    }
    out
}

/// A sensor's noise: a few levels in every pixel, new in every frame.
fn add_noise(frame: &mut I420, seed: u32) {
    let mut state = (seed + 1).wrapping_mul(2_654_435_761) | 1;
    let mut noise = |range: i32| {
        // Two throws: small values are likelier than large ones.
        let mut throw = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as i32 % (range + 1)
        };
        throw() - throw()
    };
    for y in &mut frame.y {
        *y = (i32::from(*y) + noise(5)).clamp(16, 235) as u8;
    }
    for c in frame.u.iter_mut().chain(&mut frame.v) {
        *c = (i32::from(*c) + noise(2)).clamp(16, 240) as u8;
    }
}
