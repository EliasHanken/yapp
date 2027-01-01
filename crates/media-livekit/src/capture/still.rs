//! One picture of each display, for quick capture
//! (docs/plans/2026-12-22-quick-capture.md): the [`StillSource`] port, what this platform
//! has for it ([`platform_stills`]), and [`TestStills`], which draws its pictures instead
//! of reading the screen.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::CaptureError;

/// A display to take a picture of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StillOf {
    /// The system's number for it (macOS: its `CGDirectDisplayID`; Windows: its
    /// `HMONITOR`).
    pub display: u64,
    /// Its size in points.
    pub width: f32,
    pub height: f32,
}

/// What a display showed at one moment, in its own pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct Still {
    pub display: u64,
    pub width: u32,
    pub height: u32,
    /// Blue, green, red and alpha of each pixel, row by row without gaps.
    pub bgra: Vec<u8>,
}

impl fmt::Debug for Still {
    // Never the pixels: they are what was on somebody's screen.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Still({}, {}x{})", self.display, self.width, self.height)
    }
}

/// Takes stills of the displays.
pub trait StillSource: fmt::Debug + Send + Sync {
    /// Whether the system lets us see the screen now. Never prompts.
    fn permitted(&self) -> bool;

    /// Ask the system for permission: it may show its own prompt, once, and returns
    /// before that's answered. Only ever because the person turned quick capture on or
    /// used it.
    fn ask(&self);

    /// A still of each of `displays`, everything on it but the mouse pointer and the
    /// windows in `leave_out` (the system's numbers for them; others' and unknown ones
    /// are no error). A display it has no picture of (unplugged a moment ago, a mirror) is
    /// missing from the answer; with no picture at all that's an error. Blocks, for up to
    /// a few seconds if the system is slow. Never prompts:
    /// [`CaptureError::NotPermitted`] without permission.
    fn stills(&self, displays: &[StillOf], leave_out: &[u64]) -> Result<Vec<Still>, CaptureError>;
}

/// The pictures that came, one answer a display; why not, if none did.
pub(super) fn those_taken(
    answers: Vec<Result<Still, CaptureError>>,
) -> Result<Vec<Still>, CaptureError> {
    let mut taken = Vec::new();
    let mut why = CaptureError::NotFound;
    for answer in answers {
        match answer {
            Ok(still) => taken.push(still),
            Err(e) => {
                tracing::warn!("no picture of a display: {e}");
                // What the person can do something about goes first.
                if why != CaptureError::NotPermitted {
                    why = e;
                }
            }
        }
    }
    if taken.is_empty() {
        Err(why)
    } else {
        Ok(taken)
    }
}

/// This platform's stills; `None` where there are none yet (Linux), or this macOS or
/// Windows is too old.
pub fn platform_stills() -> Option<Arc<dyn StillSource>> {
    #[cfg(target_os = "macos")]
    return super::mac_still::ScreenshotManager::new().map(|s| Arc::new(s) as Arc<dyn StillSource>);
    #[cfg(target_os = "windows")]
    return super::win_still::DesktopStills::new().map(|s| Arc::new(s) as Arc<dyn StillSource>);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

/// Keep `window` of this app (its `HWND`) out of every capture until it closes: of stills,
/// of screens shared by anyone, and of other programs' pictures. Call it as the window
/// opens.
#[cfg(target_os = "windows")]
pub fn keep_out_of_captures(window: u64) -> Result<(), CaptureError> {
    super::leave_out::windows::keep_out(window)
}

/// `rows` of pixels as the system lays them out (`stride` bytes apart), without the gap
/// after each; `None` if they don't hold a picture of `width` × `height`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) fn without_gaps(
    rows: &[u8],
    stride: usize,
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    let line = width.checked_mul(4)?;
    if line == 0 || height == 0 || stride < line {
        return None;
    }
    // The last row may end without its gap.
    if rows.len() < stride.checked_mul(height - 1)?.checked_add(line)? {
        return None;
    }
    let mut out = Vec::with_capacity(line * height);
    for row in rows.chunks(stride).take(height) {
        out.extend_from_slice(&row[..line]);
    }
    Some(out)
}

/// Pictures it draws itself, for tests and for trying quick capture without the
/// permission: nothing on screen is read and the system is never asked. Each display has
/// its own tint, a line every 100 pixels, and colours that say where a pixel is
/// ([`TestStills::pixel`]), so a wrong crop shows. Displays take turns at 2, 1 and 1.5
/// pixels a point. Clones are the same source.
#[derive(Debug, Clone)]
pub struct TestStills {
    permitted: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
    taken: Arc<AtomicUsize>,
    fails: Arc<Mutex<Option<CaptureError>>>,
    lost: Arc<Mutex<Option<u64>>>,
    left_out: Arc<Mutex<Vec<u64>>>,
}

impl Default for TestStills {
    fn default() -> Self {
        TestStills {
            permitted: Arc::new(AtomicBool::new(true)),
            asked: Arc::default(),
            taken: Arc::default(),
            fails: Arc::default(),
            lost: Arc::default(),
            left_out: Arc::default(),
        }
    }
}

impl TestStills {
    /// Pixels a point on the display at `index`.
    pub fn scale(index: usize) -> f32 {
        [2.0, 1.0, 1.5][index % 3]
    }

    /// The pixel at `x`, `y` of the display at `index`: blue, green, red and alpha.
    pub fn pixel(index: usize, x: u32, y: u32) -> [u8; 4] {
        if x.is_multiple_of(100) || y.is_multiple_of(100) {
            return [40, 40, 40, 255];
        }
        let tint = 60 + (index % 3) as u8 * 80;
        [(x / 16 % 256) as u8, (y / 16 % 256) as u8, tint, 255]
    }

    /// Give or take away the permission.
    pub fn permit(&self, permitted: bool) {
        self.permitted.store(permitted, Ordering::SeqCst);
    }

    /// Fail every still with `error`; `None` to work again.
    pub fn fail_with(&self, error: Option<CaptureError>) {
        *self.fails.lock().unwrap_or_else(|p| p.into_inner()) = error;
    }

    /// Have no picture of `display` from now on, as if it was just unplugged.
    pub fn lose(&self, display: u64) {
        *self.lost.lock().unwrap_or_else(|p| p.into_inner()) = Some(display);
    }

    /// The windows left out of the stills taken last.
    pub fn left_out(&self) -> Vec<u64> {
        (self.left_out.lock().unwrap_or_else(|p| p.into_inner())).clone()
    }

    /// How often the permission was asked for.
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// How often stills were taken.
    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::SeqCst)
    }
}

/// The whole picture of [`TestStills::pixel`]s. Most rows repeat the one above, so they
/// are copied: a 4K picture made pixel by pixel takes seconds in a debug build.
fn drawn(index: usize, width: u32, height: u32) -> Vec<u8> {
    let kind = |y: u32| (y.is_multiple_of(100), y / 16);
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    let mut row: Vec<u8> = Vec::new();
    for y in 0..height {
        if y == 0 || kind(y) != kind(y - 1) {
            row = (0..width)
                .flat_map(|x| TestStills::pixel(index, x, y))
                .collect();
        }
        out.extend_from_slice(&row);
    }
    out
}

impl StillSource for TestStills {
    fn permitted(&self) -> bool {
        self.permitted.load(Ordering::SeqCst)
    }

    fn ask(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
    }

    fn stills(&self, displays: &[StillOf], leave_out: &[u64]) -> Result<Vec<Still>, CaptureError> {
        if !self.permitted() {
            return Err(CaptureError::NotPermitted);
        }
        if let Some(e) = self.fails.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return Err(e);
        }
        self.taken.fetch_add(1, Ordering::SeqCst);
        *self.left_out.lock().unwrap_or_else(|p| p.into_inner()) = leave_out.to_vec();
        let lost = *self.lost.lock().unwrap_or_else(|p| p.into_inner());
        let answers = (displays.iter().enumerate())
            .map(|(index, of)| {
                if lost == Some(of.display) {
                    return Err(CaptureError::NotFound);
                }
                let pixels = |points: f32| (points * Self::scale(index)).round().max(1.0) as u32;
                let (width, height) = (pixels(of.width), pixels(of.height));
                let bgra = drawn(index, width, height);
                Ok(Still {
                    display: of.display,
                    width,
                    height,
                    bgra,
                })
            })
            .collect();
        those_taken(answers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: [StillOf; 2] = [
        StillOf {
            display: 7,
            width: 40.0,
            height: 30.0,
        },
        StillOf {
            display: 9,
            width: 20.0,
            height: 10.0,
        },
    ];

    #[test]
    fn the_gap_after_each_row_is_left_out() {
        // Two rows of one pixel, 4 bytes of gap after the first.
        let rows = [1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8];
        assert_eq!(
            without_gaps(&rows, 8, 1, 2),
            Some(vec![1, 2, 3, 4, 5, 6, 7, 8])
        );
        assert_eq!(without_gaps(&rows, 8, 1, 3), None, "too few rows");
        assert_eq!(without_gaps(&rows, 3, 1, 1), None, "rows overlap");
        assert_eq!(without_gaps(&rows, 8, 0, 2), None);
    }

    #[test]
    fn test_stills_come_at_each_displays_own_scale() {
        let stills = TestStills::default().stills(&TWO, &[]).unwrap();
        let sizes: Vec<_> = (stills.iter())
            .map(|s| (s.display, s.width, s.height, s.bgra.len()))
            .collect();
        assert_eq!(sizes, [(7, 80, 60, 80 * 60 * 4), (9, 20, 10, 20 * 10 * 4)]);
        let at = (5 * 20 + 3) * 4;
        assert_eq!(stills[1].bgra[at..at + 4], TestStills::pixel(1, 3, 5));
    }

    #[test]
    fn every_pixel_drawn_is_the_one_it_says() {
        let (width, height) = (130, 230);
        let picture = drawn(2, width, height);
        for y in 0..height {
            for x in 0..width {
                let at = ((y * width + x) * 4) as usize;
                assert_eq!(picture[at..at + 4], TestStills::pixel(2, x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn without_permission_there_are_no_stills_and_nobody_is_asked() {
        let source = TestStills::default();
        source.permit(false);
        assert_eq!(source.stills(&TWO, &[]), Err(CaptureError::NotPermitted));
        assert_eq!((source.asked(), source.taken()), (0, 0));
    }

    #[test]
    fn a_display_without_a_picture_doesnt_cost_the_others_theirs() {
        let source = TestStills::default();
        source.lose(TWO[0].display);
        let taken = source.stills(&TWO, &[]).unwrap();
        let displays: Vec<_> = taken.iter().map(|s| s.display).collect();
        assert_eq!(displays, [TWO[1].display]);
        assert_eq!(
            source.stills(&TWO[..1], &[]),
            Err(CaptureError::NotFound),
            "none at all is said"
        );
        let refused = Err(CaptureError::NotPermitted);
        let answers = vec![Err(CaptureError::NotFound), refused.clone()];
        assert_eq!(those_taken(answers).map(|_| ()), refused.map(|_: Still| ()));
        assert_eq!(those_taken(Vec::new()), Err(CaptureError::NotFound));
    }

    #[test]
    fn a_still_never_prints_its_pixels() {
        let still = &TestStills::default().stills(&TWO, &[]).unwrap()[1];
        assert_eq!(format!("{still:?}"), "Still(9, 20x10)");
    }
}
