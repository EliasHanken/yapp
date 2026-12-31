//! Where a video is in the place it's drawn in, whatever the shapes of both. Drawn by the
//! graphics card, which GitHub's machines that run our tests don't have.

use gpui::{HeadlessAppContext, ParentElement as _, div, px, rgb, size};

use super::*;

/// Shapes a shared window or screen has: 4:3, 16:10, upright and very wide.
const SHAPES: [(u32, u32); 4] = [(800, 600), (1280, 800), (720, 1280), (1720, 720)];
/// The window, and a tile's box in it.
const WINDOW: (f32, f32) = (400.0, 300.0);
const TILE: (f32, f32) = (320.0, 180.0);
/// Over a picture made large.
const LINE: f32 = 20.0;

const UPPER: u32 = 0xff0000;
const LOWER: u32 = 0x0000ff;
/// What's beside a picture in its place.
const BAR: u32 = 0x808080;
const PAGE: u32 = 0xffffff;

#[derive(Debug, Clone, Copy)]
enum Place {
    /// A box of its own size, at the window's top left.
    Tile,
    /// All that a line over it leaves of the window.
    Large,
}

impl Place {
    /// Left, top, right and bottom.
    fn edges(self) -> [f32; 4] {
        match self {
            Place::Tile => [0.0, 0.0, TILE.0, TILE.1],
            Place::Large => [0.0, LINE, WINDOW.0, WINDOW.1],
        }
    }
}

struct Page(Place, Entity<Video>);

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picture = div().relative().overflow_hidden().bg(rgb(BAR));
        let picture = picture.child(self.1.clone());
        let page = div().size_full().bg(rgb(PAGE)).flex().flex_col();
        match self.0 {
            Place::Tile => page.child(picture.flex_none().w(px(TILE.0)).h(px(TILE.1))),
            Place::Large => {
                let rest = div().flex_1().min_h_0().child(picture.size_full());
                page.child(div().flex_none().h(px(LINE))).child(rest)
            }
        }
    }
}

/// Its upper half is red, its lower half blue.
fn halves(width: u32, height: u32) -> ShareFrame {
    let half = (width * height / 2) as usize;
    let pixels = [[0, 0, 255, 255].repeat(half), [255, 0, 0, 255].repeat(half)];
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::new(pixels.concat())),
    }
}

/// The colours of the window with such a video in it, by the point asked for.
fn drawn(frame: ShareFrame, fit: Fit, place: Place) -> impl Fn(f32, f32) -> u32 {
    let text = Arc::new(gpui::NoopTextSystem);
    let renderer = gpui_platform::current_headless_renderer;
    let mut cx = HeadlessAppContext::with_platform(text, Arc::new(()), renderer);
    let window = cx.open_window(size(px(WINDOW.0), px(WINDOW.1)), |_, cx| {
        let video = Video::showing(frame, cx).expect("drawable");
        video.update(cx, |video, _| video.fit = fit);
        cx.new(|_| Page(place, video))
    });
    let picture = cx.capture_screenshot(window.expect("a window").into());
    let picture = picture.expect("drawn");
    let scale = picture.width() as f32 / WINDOW.0;
    move |x, y| {
        let at = picture.get_pixel((x * scale) as u32, (y * scale) as u32);
        let [r, g, b, _] = at.0;
        u32::from_be_bytes([0, r, g, b])
    }
}

/// Each shape in each place.
fn all() -> impl Iterator<Item = (Place, (u32, u32))> {
    let places = [Place::Tile, Place::Large].into_iter();
    places.flat_map(|place| SHAPES.map(|shape| (place, shape)))
}

#[test]
fn all_of_a_share_is_seen_in_the_middle_with_bars_beside_it() {
    for (place, (width, height)) in all() {
        let colour = drawn(halves(width, height), Fit::Whole, place);
        let [left, top, right, bottom] = place.edges();
        let (across, down) = ((left + right) / 2.0, (top + bottom) / 2.0);
        let (wide, high) = (width as f32, height as f32);
        let scale = ((right - left) / wide).min((bottom - top) / high);
        let (half_wide, half_high) = (wide * scale / 2.0, high * scale / 2.0);
        let said = format!("{width}x{height}, {place:?}");
        // Just inside its corners, and to both sides of its middle.
        for x in [across - half_wide + 3.0, across + half_wide - 3.0] {
            let seen = [3.0 - half_high, -3.0, 3.0, half_high - 3.0];
            let seen = seen.map(|y| colour(x, down + y));
            assert_eq!(seen, [UPPER, UPPER, LOWER, LOWER], "{said}");
        }
        // And just outside.
        if across - half_wide > left + 3.0 {
            let beside = [-half_wide - 3.0, half_wide + 3.0].map(|x| colour(across + x, down));
            assert_eq!(beside, [BAR, BAR], "{said}");
        }
        if down - half_high > top + 3.0 {
            let beside = [-half_high - 3.0, half_high + 3.0].map(|y| colour(across, down + y));
            assert_eq!(beside, [BAR, BAR], "{said}");
        }
    }
}

#[test]
fn a_face_fills_its_place_from_the_middle_and_nothing_around_it() {
    for (place, (width, height)) in all() {
        let colour = drawn(halves(width, height), Fit::Filled, place);
        let [left, top, right, bottom] = place.edges();
        let down = (top + bottom) / 2.0;
        let said = format!("{width}x{height}, {place:?}");
        for x in [left + 1.0, right - 2.0] {
            let seen = [top + 1.0, down - 3.0, down + 3.0, bottom - 2.0].map(|y| colour(x, y));
            assert_eq!(seen, [UPPER, UPPER, LOWER, LOWER], "{said}");
        }
        let around = match place {
            Place::Tile => [(right + 2.0, down), (left + 9.0, bottom + 2.0)],
            Place::Large => [(left + 9.0, top - 2.0), (right - 9.0, top - 2.0)],
        };
        assert_eq!(around.map(|(x, y)| colour(x, y)), [PAGE, PAGE], "{said}");
    }
}
