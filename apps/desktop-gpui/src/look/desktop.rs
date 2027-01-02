//! A made-up display for popped-out tiles: their windows open as the app's own does here,
//! without being anywhere, and are drawn together where they'd stand.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, Bounds, Pixels, Window, point, px, size};
use image::{Rgba, RgbaImage, imageops};

use crate::pop_out::ports::{self, Display, Floating, Ports};

/// Pixels to a point, as the pictures have them.
const SCALE: f32 = 2.0;

thread_local! {
    /// Where each tile was put, by its window.
    static PLACED: RefCell<Vec<(AnyWindowHandle, Bounds<Pixels>)>> =
        const { RefCell::new(Vec::new()) };
}

/// A laptop's display with a menu bar.
fn display() -> Display {
    Display {
        name: "Test display 1".to_owned(),
        all: Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0))),
        room: Bounds::new(point(px(0.0), px(25.0)), size(px(1440.0), px(875.0))),
    }
}

/// Tiles can pop out here, as on a Mac and on Windows.
pub(super) fn install(cx: &mut App) {
    ports::install(
        Ports {
            float,
            displays: || vec![display()],
            pointer: || None,
            drag: None,
            held: || false,
            pointed_at: None,
            give_keyboard: |_| {},
        },
        cx,
    );
}

fn float(window: &Window) -> Option<Floating> {
    let handle = window.window_handle();
    Some(Floating {
        place: Rc::new(move |at| {
            PLACED.with_borrow_mut(|placed| {
                placed.retain(|(window, _)| *window != handle);
                placed.push((handle, at));
            })
        }),
        carry: Rc::new(|_| {}),
        at: Rc::new(|| None),
    })
}

/// The tiles that are out, and where.
pub(super) fn tiles(cx: &App) -> Vec<(AnyWindowHandle, Bounds<Pixels>)> {
    let there = cx.windows();
    let placed = PLACED.with_borrow(Vec::clone);
    let placed = placed.into_iter();
    placed.filter(|(at, _)| there.contains(at)).collect()
}

pub(super) fn empty() -> RgbaImage {
    let all = display().all.size;
    let pixels = |side: Pixels| (f32::from(side) * SCALE) as u32;
    RgbaImage::from_pixel(
        pixels(all.width),
        pixels(all.height),
        Rgba([84, 98, 120, 255]),
    )
}

pub(super) fn put(screen: &mut RgbaImage, tile: &RgbaImage, at: Bounds<Pixels>) {
    let pixels = |side: Pixels| (f32::from(side) * SCALE) as i64;
    imageops::overlay(screen, tile, pixels(at.left()), pixels(at.top()));
}
