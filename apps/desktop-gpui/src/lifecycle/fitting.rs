//! How large the window opens and where: all of it, with the system's title bar and frame, in
//! the free space of its display, which is what the taskbar, the menu bar or the Dock leave.
//!
//! All numbers are in the display's own points, so 1.5 pixels each at 150 %.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};

/// What the system puts around the inside of a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Frame {
    /// How much larger the whole window is than its inside.
    adds: Size<Pixels>,
    /// How far in from the window's corner the place is that GPUI wants to be told. Windows'
    /// title bar is all at the top, but GPUI counts half of the frame's height on each side;
    /// on macOS it takes the corner itself.
    told_at: Point<Pixels>,
}

impl Frame {
    /// Windows' at 100 %. At other scales it's up to 2 points less.
    const WINDOWS: Frame = Frame {
        adds: size(px(16.0), px(39.0)),
        told_at: point(px(8.0), px(19.0)),
    };
    /// A title bar with some to spare: 28 for years, and newer ones are higher. Not measured.
    const MACOS: Frame = Frame {
        adds: size(px(0.0), px(32.0)),
        told_at: point(px(0.0), px(0.0)),
    };
    /// Unknown on Linux: the window manager adds it, and has the last word on the place.
    const NONE: Frame = Frame {
        adds: size(px(0.0), px(0.0)),
        told_at: point(px(0.0), px(0.0)),
    };

    pub(super) const HERE: Frame = if cfg!(windows) {
        Frame::WINDOWS
    } else if cfg!(target_os = "macos") {
        Frame::MACOS
    } else {
        Frame::NONE
    };
}

/// What to ask GPUI for, so that a window with `inside` in it opens whole in `room`.
pub(super) fn asked(room: Bounds<Pixels>, inside: Size<Pixels>, frame: Frame) -> Bounds<Pixels> {
    let whole = whole(room, inside, frame.adds);
    Bounds::new(whole.origin + frame.told_at, whole.size - frame.adds)
}

/// The whole window, in the middle of `room`: with all of `inside` in it, or as much as fits.
fn whole(room: Bounds<Pixels>, inside: Size<Pixels>, adds: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::centered_at(room.center(), (inside + adds).min(&room.size))
}

/// So much too large or small is left alone: the frame wasn't quite what was reckoned with.
#[cfg(any(windows, test))]
const NEAR: Pixels = px(4.0);

/// Where the window should be that opened as `opened`, if that isn't where it is: not whole
/// in `room`, or of another size than it was to have. `adds` is what its frame really adds.
#[cfg(any(windows, test))]
pub(super) fn corrected(
    opened: Bounds<Pixels>,
    room: Bounds<Pixels>,
    inside: Size<Pixels>,
    adds: Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    let whole = whole(room, inside, adds);
    let near = |a: Pixels, b: Pixels| (a - b).abs() <= NEAR;
    let sized =
        near(opened.size.width, whole.size.width) && near(opened.size.height, whole.size.height);
    let in_room = opened.union(&room) == room;
    (!(sized && in_room)).then_some(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the app wants to be.
    const INSIDE: Size<Pixels> = size(px(1200.0), px(800.0));

    /// A display as Windows counts it, in true pixels: its left edge, size and scale, with a
    /// taskbar 48 points high at the bottom.
    #[derive(Clone, Copy)]
    struct Display {
        left: i32,
        size: (i32, i32),
        scale: f32,
    }

    fn display(left: i32, width: i32, height: i32, percent: i32) -> Display {
        Display {
            left,
            size: (width, height),
            scale: percent as f32 / 100.0,
        }
    }

    /// A place in true pixels: left, top, right, bottom.
    type Place = (i32, i32, i32, i32);

    impl Display {
        fn room(self) -> Place {
            let taskbar = (48.0 * self.scale) as i32;
            let (width, height) = self.size;
            (self.left, 0, self.left + width, height - taskbar)
        }

        fn points(self, (left, top, right, bottom): Place) -> Bounds<Pixels> {
            let at = |x: i32, y: i32| point(px(x as f32 / self.scale), px(y as f32 / self.scale));
            Bounds::from_corners(at(left, top), at(right, bottom))
        }

        fn pixels(self, place: Bounds<Pixels>) -> Place {
            let pixels = |p: Pixels| (f32::from(p) * self.scale).round() as i32;
            let (from, to) = (place.origin, place.bottom_right());
            (pixels(from.x), pixels(from.y), pixels(to.x), pixels(to.y))
        }

        /// What Windows 11's frame adds, in true pixels (`AdjustWindowRectExForDpi`).
        fn frame(self) -> (i32, i32) {
            match (self.scale * 100.0).round() as i32 {
                100 => (16, 39),
                125 => (18, 47),
                150 => (22, 56),
                175 => (24, 64),
                200 => (26, 71),
                other => panic!("the frame at {other} % isn't known here"),
            }
        }
    }

    /// Where the window comes up on `on`, as GPUI and Windows do it, for a window made on
    /// `main`: with the frame it has there, half of it on each side, and then larger or smaller
    /// by the difference in scale, from its corner.
    fn opened(on: Display, main: Display) -> Place {
        let asked = asked(on.points(on.room()), INSIDE, Frame::WINDOWS);
        let (left, top, right, bottom) = on.pixels(asked);
        let (wide, high) = main.frame();
        let (left, top) = (left - wide / 2, top - high / 2);
        let (width, height) = (
            right - left + wide - wide / 2,
            bottom - top + high - high / 2,
        );
        let again = on.scale / main.scale;
        let grown = |length: i32| (length as f32 * again).round() as i32;
        (left, top, left + grown(width), top + grown(height))
    }

    /// Where it is once it's put right.
    fn settled(on: Display, main: Display) -> Place {
        let (wide, high) = on.frame();
        let adds = size(px(wide as f32 / on.scale), px(high as f32 / on.scale));
        let opened = opened(on, main);
        corrected(on.points(opened), on.points(on.room()), INSIDE, adds)
            .map_or(opened, |place| on.pixels(place))
    }

    fn is_whole(place: Place, room: Place) -> bool {
        place.0 >= room.0 && place.1 >= room.1 && place.2 <= room.2 && place.3 <= room.3
    }

    fn extent(place: Place) -> (i32, i32) {
        (place.2 - place.0, place.3 - place.1)
    }

    #[test]
    fn where_there_is_room_the_window_has_its_normal_size_in_the_middle() {
        let main = display(0, 1920, 1080, 100);
        let place = opened(main, main);
        assert_eq!(extent(place), (1216, 839));
        assert_eq!((place.0, place.1), (352, 97));
        assert_eq!(settled(main, main), place, "and is left where it opened");
    }

    #[test]
    fn a_window_higher_than_an_enlarged_display_keeps_its_title_bar_on_it() {
        for percent in [150, 175] {
            let only = display(0, 1920, 1080, percent);
            let place = opened(only, only);
            assert!(is_whole(place, only.room()), "{place:?} at {percent} %");
            assert_eq!(
                settled(only, only),
                place,
                "right at once, so nothing jumps"
            );
        }
    }

    #[test]
    fn a_small_laptop_shows_the_whole_window() {
        let laptop = display(0, 1366, 768, 100);
        assert_eq!(settled(laptop, laptop), (75, 0, 1291, 720));
        let enlarged = display(0, 1366, 768, 125);
        let place = settled(enlarged, enlarged);
        assert!(is_whole(place, enlarged.room()), "{place:?}");
    }

    #[test]
    fn an_enlarged_display_beside_the_main_one_does_not_enlarge_the_window_twice() {
        let main = display(0, 1920, 1080, 100);
        let left = display(-1920, 1920, 1080, 150);
        assert!(extent(opened(left, main)).0 > 1920, "as Windows opens it");
        assert_eq!(settled(left, main), (-1871, 0, -49, 1008));
        let large = display(1920, 3840, 2160, 150);
        assert_eq!(extent(settled(large, main)), (1822, 1256));
    }

    #[test]
    fn a_window_is_not_too_small_beside_an_enlarged_main_display() {
        let main = display(0, 1920, 1080, 150);
        let second = display(1920, 1920, 1080, 100);
        assert!(extent(opened(second, main)).0 < 900, "as Windows opens it");
        assert_eq!(extent(settled(second, main)), (1216, 839));
    }

    #[test]
    fn the_window_is_whole_on_every_display_beside_every_other() {
        let scales = [100, 125, 150, 175, 200];
        let sizes = [(1366, 768), (1920, 1080), (1920, 1200), (2560, 1440)];
        for (width, height) in sizes {
            for (here, there) in scales.iter().flat_map(|a| scales.map(|b| (*a, b))) {
                let on = display(-width, width, height, here);
                let place = settled(on, display(0, 1920, 1080, there));
                let what = format!("{place:?} on {width}x{height} at {here} % beside {there} %");
                assert!(is_whole(place, on.room()), "{what}");
            }
        }
    }

    #[test]
    fn a_higher_title_bar_than_reckoned_with_is_brought_back_into_sight() {
        // As with larger text in Windows' settings.
        let only = display(0, 1920, 1080, 100);
        let room = only.points(only.room());
        let (inside, adds) = (size(px(1200.0), px(1100.0)), size(px(16.0), px(60.0)));
        let too_high = only.points((352, -10, 1568, 1043));
        let place = corrected(too_high, room, inside, adds).expect("it's put right");
        assert_eq!(only.pixels(place), (352, 0, 1568, 1032));
    }

    #[test]
    fn on_macos_the_window_ends_above_the_dock() {
        // An Air's 1440 x 900, less the menu bar and the Dock.
        let room = Bounds::new(point(px(0.0), px(38.0)), size(px(1440.0), px(790.0)));
        let asked = asked(room, INSIDE, Frame::MACOS);
        assert_eq!(
            asked.top(),
            room.top(),
            "the title bar is right under the menu bar"
        );
        assert_eq!(asked.bottom() + Frame::MACOS.adds.height, room.bottom());
    }

    #[test]
    fn on_linux_the_inside_is_in_the_middle_as_before() {
        let room = Bounds::new(Point::default(), size(px(1920.0), px(1080.0)));
        let middle = Bounds::centered_at(room.center(), INSIDE);
        assert_eq!(asked(room, INSIDE, Frame::NONE), middle);
    }
}
