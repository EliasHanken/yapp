//! A QR code, drawn as squares (no image): dark modules on white, with the 4-module
//! quiet zone the standard asks for, so a phone reads it in dark mode too. Used for
//! setting up two-step sign-in, whose QR code holds a secret: its `Debug` says only its
//! size.

use gpui::{
    Bounds, IntoElement, ParentElement as _, Pixels, Styled as _, canvas, div, fill, point, px,
    rgb, size,
};
use qrcode::{Color, QrCode};

/// Light modules around the code, on each side.
pub const QUIET_ZONE: usize = 4;

/// About how wide it's drawn, quiet zone included.
pub const TARGET_PX: f32 = 180.0;

/// The modules of a QR code with its quiet zone: `width × width`, row by row.
#[derive(Clone, PartialEq, Eq)]
pub struct QrGrid {
    width: usize,
    dark: Vec<bool>,
}

impl std::fmt::Debug for QrGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QrGrid")
            .field("width", &self.width)
            .finish_non_exhaustive()
    }
}

impl QrGrid {
    /// The code for `text`; `None` if it's too long for a QR code.
    pub fn new(text: &str) -> Option<QrGrid> {
        let code = QrCode::new(text.as_bytes()).ok()?;
        let inner = code.width();
        let width = inner + 2 * QUIET_ZONE;
        let mut dark = vec![false; width * width];
        for (i, color) in code.into_colors().into_iter().enumerate() {
            let (x, y) = (i % inner + QUIET_ZONE, i / inner + QUIET_ZONE);
            dark[y * width + x] = color == Color::Dark;
        }
        Some(QrGrid { width, dark })
    }

    /// Modules on each side, quiet zone included.
    pub fn width(&self) -> usize {
        self.width
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.width && y < self.width && self.dark[y * self.width + x]
    }

    /// Each row's runs of dark modules, as `(row, first column, length)`: one square
    /// each to draw, not one per module.
    pub fn dark_runs(&self) -> Vec<(usize, usize, usize)> {
        let mut runs = Vec::new();
        for y in 0..self.width {
            let mut x = 0;
            while x < self.width {
                if !self.is_dark(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.width && self.is_dark(x, y) {
                    x += 1;
                }
                runs.push((y, start, x - start));
            }
        }
        runs
    }

    /// How wide one module is drawn: whole pixels, so modules meet without seams, and
    /// the whole about [`TARGET_PX`].
    pub fn module_px(&self) -> f32 {
        (TARGET_PX / self.width.max(1) as f32).round().max(2.0)
    }
}

/// `grid` drawn: a white square with its dark modules in black, whatever the theme.
pub fn qr_code(grid: &QrGrid) -> impl IntoElement + use<> {
    let module = grid.module_px();
    let side = module * grid.width() as f32;
    let runs = grid.dark_runs();
    div().size(px(side)).bg(rgb(0xffffff)).child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                for &(y, x, len) in &runs {
                    let origin =
                        bounds.origin + point(px(x as f32 * module), px(y as f32 * module));
                    let square = Bounds::new(origin, size(px(len as f32 * module), px(module)));
                    window.paint_quad(fill(square, rgb(0x000000)));
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const URI: &str = "otpauth://totp/YAPP:alice?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP\
                       &issuer=YAPP&algorithm=SHA1&digits=6&period=30";

    #[test]
    fn the_code_has_a_quiet_zone_of_four_light_modules_all_round() {
        let grid = QrGrid::new(URI).unwrap();
        let inner = QrCode::new(URI.as_bytes()).unwrap();
        assert_eq!(grid.width(), inner.width() + 2 * QUIET_ZONE);
        let w = grid.width();
        for i in 0..w {
            for q in 0..QUIET_ZONE {
                assert!(!grid.is_dark(i, q), "top");
                assert!(!grid.is_dark(i, w - 1 - q), "bottom");
                assert!(!grid.is_dark(q, i), "left");
                assert!(!grid.is_dark(w - 1 - q, i), "right");
            }
        }
        // The finder pattern's corner starts just inside the quiet zone.
        assert!(grid.is_dark(QUIET_ZONE, QUIET_ZONE));
        assert!(grid.is_dark(w - 1 - QUIET_ZONE, QUIET_ZONE));
        assert!(grid.is_dark(QUIET_ZONE, w - 1 - QUIET_ZONE));
    }

    #[test]
    fn the_modules_are_the_codes_and_its_runs_cover_them_exactly() {
        let grid = QrGrid::new(URI).unwrap();
        let inner = QrCode::new(URI.as_bytes()).unwrap();
        let colors = inner.to_colors();
        let n = inner.width();
        for (i, c) in colors.iter().enumerate() {
            let (x, y) = (i % n + QUIET_ZONE, i / n + QUIET_ZONE);
            assert_eq!(grid.is_dark(x, y), *c == Color::Dark);
        }
        let from_runs: usize = grid.dark_runs().iter().map(|r| r.2).sum();
        let dark = colors.iter().filter(|c| **c == Color::Dark).count();
        assert_eq!(from_runs, dark);
    }

    #[test]
    fn it_is_drawn_about_180_px_wide_in_whole_pixel_modules() {
        let grid = QrGrid::new(URI).unwrap();
        let m = grid.module_px();
        assert_eq!(m.fract(), 0.0);
        let side = m * grid.width() as f32;
        assert!((150.0..=220.0).contains(&side), "{side}");
    }

    #[test]
    fn it_never_prints_what_it_holds() {
        let grid = QrGrid::new(URI).unwrap();
        let printed = format!("{grid:?}");
        assert!(!printed.contains("true") && !printed.contains("JBSWY"));
    }

    #[test]
    fn too_much_for_a_qr_code_is_none() {
        assert!(QrGrid::new(&"x".repeat(5000)).is_none());
    }
}
