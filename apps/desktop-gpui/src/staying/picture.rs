//! The icon by the clock, drawn here: a tile of its own under a letter, so it can be read on
//! a light taskbar, a dark one and in high contrast. While your microphone is open it's a
//! green tile with a microphone; a dot in the corner says that something is for you.

/// What it looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Drawn {
    /// Your microphone is open.
    pub open: bool,
    /// Something is for you.
    pub news: bool,
}

type Point = (f32, f32);
type Rgb = [u8; 3];

const TILE: Rgb = [0x52, 0x66, 0xdc];
const OPEN: Rgb = [0x1a, 0x7a, 0x50];
const MARK: Rgb = [0xff, 0xff, 0xff];
const DOT: Rgb = [0xf0, 0x55, 0x4c];

/// Looked at so many times a pixel, each way.
const LOOKS: usize = 4;

impl Drawn {
    /// Its `size` × `size` pixels from the top left, each red, green, blue and how solid.
    pub fn pixels(self, size: usize) -> Vec<[u8; 4]> {
        let mut pixels = Vec::with_capacity(size * size);
        for y in 0..size {
            for x in 0..size {
                pixels.push(self.pixel(x, y, size));
            }
        }
        pixels
    }

    /// The same as Windows has an icon in a program's file: a bitmap from the bottom up, blue
    /// first, then a mask with a bit for each clear pixel.
    pub fn resource(self, size: usize) -> Vec<u8> {
        let pixels = self.pixels(size);
        let side = size as u32;
        let mut bytes = Vec::with_capacity(40 + size * size * 5);
        // The header, which counts the mask's rows too: its own size, width, height, one
        // plane of 32 bits, and nothing else.
        for word in [40, side, side * 2, 1 | (32 << 16)] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.resize(40, 0);
        for row in pixels.rchunks(size) {
            bytes.extend(row.iter().flat_map(|&[r, g, b, solid]| [b, g, r, solid]));
        }
        for row in pixels.rchunks(size) {
            // Each row fills whole 32 bits.
            let mut mask = vec![0u8; size.div_ceil(32) * 4];
            for (x, _) in row.iter().enumerate().filter(|(_, p)| p[3] == 0) {
                mask[x / 8] |= 0x80 >> (x % 8);
            }
            bytes.extend(mask);
        }
        bytes
    }

    fn pixel(self, x: usize, y: usize, size: usize) -> [u8; 4] {
        let at = |pixel: usize, look: usize| {
            (pixel as f32 + (look as f32 + 0.5) / LOOKS as f32) / size as f32
        };
        let mut sum = [0u32; 3];
        let mut solid = 0;
        for look in 0..LOOKS * LOOKS {
            let there = (at(x, look % LOOKS), at(y, look / LOOKS));
            if let Some(color) = self.color(there) {
                solid += 1;
                for (sum, c) in sum.iter_mut().zip(color) {
                    *sum += u32::from(c);
                }
            }
        }
        let Some([r, g, b]) = (solid > 0).then(|| sum.map(|c| (c / solid) as u8)) else {
            return [0; 4];
        };
        [r, g, b, (solid * 255 / (LOOKS * LOOKS) as u32) as u8]
    }

    /// The colour at `p`, where the whole icon goes from 0 to 1; none where it's clear.
    fn color(self, p: Point) -> Option<Rgb> {
        if self.news {
            let from_dot = distance(p, (0.81, 0.19));
            if from_dot < 0.19 {
                return Some(DOT);
            }
            // Apart from the tile, whatever its colour.
            if from_dot < 0.26 {
                return None;
            }
        }
        if !in_tile(p) {
            return None;
        }
        let marked = match self.open {
            true => in_microphone(p),
            false => in_letter(p),
        };
        Some(match (marked, self.open) {
            (true, _) => MARK,
            (false, true) => OPEN,
            (false, false) => TILE,
        })
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Within `half` of the line from `a` to `b`.
fn on_line(p: Point, a: Point, b: Point, half: f32) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    distance(p, (a.0 + along * dx, a.1 + along * dy)) < half
}

/// The whole square, its corners round.
fn in_tile((x, y): Point) -> bool {
    const ROUND: f32 = 0.24;
    let nearest = (x.clamp(ROUND, 1.0 - ROUND), y.clamp(ROUND, 1.0 - ROUND));
    distance((x, y), nearest) <= ROUND
}

/// A Y.
fn in_letter(p: Point) -> bool {
    const HALF: f32 = 0.075;
    const MIDDLE: Point = (0.5, 0.54);
    [(0.27, 0.24), (0.73, 0.24), (0.5, 0.78)]
        .into_iter()
        .any(|end| on_line(p, end, MIDDLE, HALF))
}

fn in_microphone(p: Point) -> bool {
    const CUP: Point = (0.5, 0.46);
    let cup = p.1 > CUP.1 && (distance(p, CUP) - 0.25).abs() < 0.045;
    on_line(p, (0.5, 0.29), CUP, 0.135) || cup || on_line(p, (0.5, 0.71), (0.5, 0.82), 0.045)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Drawn = Drawn {
        open: false,
        news: false,
    };

    /// The sizes Windows asks for, from 100 % to 300 %.
    const SIZES: [usize; 5] = [16, 20, 24, 32, 48];

    fn has(drawn: Drawn, size: usize, color: Rgb) -> usize {
        let whole = |p: &&[u8; 4]| p[..3] == color && p[3] == 255;
        drawn.pixels(size).iter().filter(whole).count()
    }

    #[test]
    fn an_open_microphone_and_news_are_seen_at_every_size() {
        for size in SIZES {
            let some = size * size / 40;
            assert_eq!(QUIET.pixels(size).len(), size * size);
            assert!(has(QUIET, size, TILE) > some && has(QUIET, size, MARK) > some);
            assert_eq!(has(QUIET, size, OPEN) + has(QUIET, size, DOT), 0);
            let open = Drawn {
                open: true,
                ..QUIET
            };
            assert!(has(open, size, OPEN) > some && has(open, size, MARK) > some);
            assert_eq!(has(open, size, TILE), 0, "another colour");
            for drawn in [QUIET, open] {
                let news = Drawn {
                    news: true,
                    ..drawn
                };
                assert!(has(news, size, DOT) > some, "{size}");
            }
        }
    }

    #[test]
    fn the_tile_fills_its_square_but_for_the_corners() {
        for size in SIZES {
            let pixels = QUIET.pixels(size);
            let solid = |x: usize, y: usize| pixels[y * size + x][3];
            assert!(solid(0, 0) < 128 && solid(size - 1, size - 1) < 128);
            assert_eq!(solid(size / 2, 0), 255);
            assert_eq!(solid(0, size / 2), 255);
        }
    }

    #[test]
    fn windows_gets_the_same_pixels_from_the_bottom_up_and_what_is_clear() {
        for size in SIZES {
            let news = Drawn {
                news: true,
                ..QUIET
            };
            let (pixels, bytes) = (news.pixels(size), news.resource(size));
            let row = size.div_ceil(32) * 4;
            assert_eq!(bytes.len(), 40 + size * size * 4 + size * row);
            for (n, &[r, g, b, solid]) in pixels.iter().enumerate() {
                let (x, up) = (n % size, size - 1 - n / size);
                let at = 40 + (up * size + x) * 4;
                assert_eq!(bytes[at..at + 4], [b, g, r, solid]);
                let mask = bytes[40 + size * size * 4 + up * row + x / 8];
                assert_eq!(mask & (0x80 >> (x % 8)) != 0, solid == 0);
            }
        }
    }
}
