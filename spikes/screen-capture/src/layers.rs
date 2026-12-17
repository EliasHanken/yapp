//! A second kind of test window: plain AppKit with Core Animation layers, updated from a
//! timer instead of the display's refresh.
//!
//! GPUI draws on the display link, which stops while the window is covered, the screen
//! is locked or the display sleeps; a GPUI test window then shows one stale frame. These
//! layers change on a timer whatever the screen is doing, which lets the spike measure
//! with nobody at the Mac. Same content: moving bars, the time code, a frame counter.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSBackingStoreType, NSScreen, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::NSString;
use objc2_quartz_core::{CALayer, CATextLayer, CATransaction};

use crate::{BAND_BOTTOM, BAND_LEFT, BAND_RIGHT, BAND_TOP, CELLS, encode, now_ms};

pub struct LayerWindow {
    window: Retained<NSWindow>,
    cells: Vec<Retained<CALayer>>,
    bars: Vec<Retained<CALayer>>,
    text: Retained<CATextLayer>,
    size: CGSize,
    white: objc2_core_foundation::CFRetained<CGColor>,
    black: objc2_core_foundation::CFRetained<CGColor>,
    pub frames: u64,
}

impl LayerWindow {
    /// A borderless 960×540-point window centred on screen `screen` (1-based, in
    /// NSScreen's order), that doesn't take focus. `floating` keeps it above other
    /// windows; libwebrtc's window list leaves floating windows out, so the SDK path
    /// needs a normal one.
    pub fn open(mtm: MainThreadMarker, screen: Option<usize>, floating: bool) -> Self {
        let size = CGSize { width: 960.0, height: 540.0 };
        let screens = NSScreen::screens(mtm);
        let target = screen.and_then(|n| (n >= 1 && n <= screens.len()).then(|| screens.objectAtIndex(n - 1)));
        let area = target.map(|s| s.frame()).unwrap_or(CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0)));
        let origin = CGPoint {
            x: area.origin.x + (area.size.width - size.width) / 2.0,
            y: area.origin.y + (area.size.height - size.height) / 2.0,
        };
        // SAFETY: AppKit set-up on the main thread with valid arguments.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                CGRect::new(origin, size),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            if floating {
                window.setLevel(3); // NSFloatingWindowLevel
            }
            // libwebrtc's window list also skips untitled windows.
            window.setTitle(&NSString::from_str("YAPP screen capture spike"));
            let view = window.contentView().expect("content view");
            view.setWantsLayer(true);
            let root = view.layer().expect("layer-backed view");
            let scale = window.backingScaleFactor();

            let gray = |v: CGFloat| CGColor::new_generic_gray(v, 1.0);
            root.setBackgroundColor(Some(&gray(0.11)));
            let colors = [
                (0.88, 0.33, 0.24),
                (0.91, 0.64, 0.24),
                (0.36, 0.73, 0.45),
                (0.24, 0.56, 0.88),
                (0.61, 0.42, 0.88),
                (0.88, 0.36, 0.73),
                (0.24, 0.79, 0.88),
                (0.79, 0.88, 0.24),
            ];
            let bars = colors
                .iter()
                .map(|&(r, g, b)| {
                    let bar = CALayer::new();
                    bar.setBackgroundColor(Some(&CGColor::new_generic_rgb(r, g, b, 1.0)));
                    root.addSublayer(&bar);
                    bar
                })
                .collect();
            // Core Animation's origin is bottom-left; the time code sits near the top.
            let cell_w = size.width * f64::from(BAND_RIGHT - BAND_LEFT) / CELLS as f64;
            let band_h = size.height * f64::from(BAND_BOTTOM - BAND_TOP);
            let band_y = size.height * (1.0 - f64::from(BAND_BOTTOM));
            let cells = (0..CELLS)
                .map(|i| {
                    let cell = CALayer::new();
                    cell.setFrame(CGRect::new(
                        CGPoint::new(size.width * f64::from(BAND_LEFT) + cell_w * i as f64, band_y),
                        CGSize::new(cell_w, band_h),
                    ));
                    root.addSublayer(&cell);
                    cell
                })
                .collect();
            let text = CATextLayer::new();
            text.setFrame(CGRect::new(
                CGPoint::new(size.width * 0.04, size.height * 0.42),
                CGSize::new(size.width * 0.92, size.height * 0.12),
            ));
            text.setFontSize(size.height * 0.08);
            text.setContentsScale(scale);
            text.setBackgroundColor(Some(&gray(0.0)));
            text.setForegroundColor(Some(&gray(1.0)));
            root.addSublayer(&text);
            window.orderFrontRegardless();
            Self { window, cells, bars, text, size, white: gray(1.0), black: gray(0.0), frames: 0 }
        }
    }

    pub fn window_id(&self) -> u32 {
        self.window.windowNumber() as u32
    }

    pub fn backing_scale(&self) -> f64 {
        self.window.backingScaleFactor()
    }

    /// Draw the next frame: move the bars, write the time code and the counter.
    pub fn tick(&mut self, seconds: f64) {
        self.frames += 1;
        let ms = now_ms();
        let code = encode(ms);
        let (w, h) = (self.size.width, self.size.height);
        let secs = ms / 1000 % 86_400;
        let label = NSString::from_str(&format!(
            "frame {:>6}  {:02}:{:02}:{:02}.{:03}",
            self.frames,
            secs / 3600,
            secs / 60 % 60,
            secs % 60,
            ms % 1000
        ));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for (i, bar) in self.bars.iter().enumerate() {
            let x = (seconds * 240.0 + i as f64 * w / 8.0) % w;
            bar.setFrame(CGRect::new(CGPoint::new(x, 0.0), CGSize::new(w / 32.0, h * 0.8)));
        }
        for (cell, white) in self.cells.iter().zip(code) {
            cell.setBackgroundColor(Some(if white { &self.white } else { &self.black }));
        }
        // SAFETY: an NSString is a valid `string` for a text layer.
        unsafe { self.text.setString(Some(&label)) };
        CATransaction::commit();
    }
}
