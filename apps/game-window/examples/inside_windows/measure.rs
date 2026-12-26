//! Presses as a person would, looks at the screen, and says what held. What it reads there is
//! what the page painted about itself (`page.html`), after both programs and Windows.

#![allow(unsafe_code)] // Calls into Windows with memory of its own.

use std::fmt::Display;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOMOVE, SWP_NOZORDER,
    SetCursorPos, SetWindowPos,
};
use windows_core::{BOOL, PWSTR};

use crate::app::{Do, Reach, menu, place_on_screen};
use crate::draw::drawing;
use crate::screen::{Look, save};

/// The rows the page paints, in the order of `page.html`.
#[derive(Clone, Copy)]
enum Row {
    Frame,
    Clicks,
    Keys,
    Wheel,
    Scale,
    X,
    Y,
    Flags,
    Moved,
    Letter,
    Known,
}

const KNOWN: u16 = 0xA53C;
const FOCUS: u16 = 1;
const LOCKED: u16 = 4;
const REFUSED: u16 = 8;
const RIGHT: u16 = 16;
const WIDTH: i32 = 128;
const HEIGHT: i32 = 104;
const MENU: u32 = 0x00cc_1a80;
const PAGE: u32 = 0x0020_242c;
const SOON: Duration = Duration::from_secs(5);

/// What the page said of itself on the screen, at one moment.
#[derive(Clone, Copy, Default)]
struct Seen {
    rows: [u16; 11],
    /// Of pixels painted white and black in turn, how far the worst is off, of 255.
    off: u8,
}

impl Seen {
    fn of(&self, row: Row) -> u16 {
        self.rows[row as usize]
    }

    /// A page that isn't shown pixel for pixel is grey here: off by some 60 or more. A card
    /// that draws at a scale of 1.0000001 is off by a shade nobody can see.
    fn sharp(&self) -> bool {
        self.off <= 4
    }

    fn has(&self, flag: u16) -> bool {
        self.of(Row::Flags) & flag != 0
    }
}

pub fn folder() -> std::io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    let folder = program.with_file_name("game-trial");
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

struct Measuring<'a> {
    reach: &'a Reach,
    folder: &'a Path,
    log: fs::File,
    look: Look,
    /// Where the page's corner is on the screen.
    at: (i32, i32),
    wrong: u32,
}

/// Everything, one after the other. Whether all that must hold did.
pub fn all(reach: &Reach, folder: &Path, to_the_end: bool) -> bool {
    let open = || -> std::io::Result<Measuring<'_>> {
        Ok(Measuring {
            reach,
            folder,
            log: fs::File::create(folder.join("answers.txt"))?,
            look: Look::new(WIDTH, HEIGHT)?,
            at: (0, 0),
            wrong: 0,
        })
    };
    let mut m = match open() {
        Ok(m) => m,
        Err(why) => {
            println!("WRONG nothing could be measured: {why}");
            return false;
        }
    };
    m.about();
    if m.arrives() {
        m.nothing_else_shows();
        m.rate("inside the app");
        m.pointer();
        m.keys();
        m.menu();
        m.sharp();
        m.away();
        m.full();
        m.out();
        m.list();
        m.out_in_its_first_window();
        if to_the_end {
            m.ends();
        }
    }
    for line in reach.heard.all() {
        if line.starts_with("odd") || line.starts_with("error") {
            m.say(&format!("      it said: {line}"));
        }
    }
    m.say(&format!("{} wrong", m.wrong));
    if !to_the_end {
        m.say(
            "Play with it now. Click the game: it gets the keys, and Esc gives them back.\n\
             Without the keys: M a menu over it, F the full screen and back, O its own window,\n\
             I inside again, 1 2 3 at 100, 125 and 150 %, 0 as your screen, T pictures a second.",
        );
    }
    m.wrong == 0
}

impl Measuring<'_> {
    fn say(&mut self, line: &str) {
        println!("{line}");
        let _ = writeln!(self.log, "{line}");
    }

    fn check(&mut self, what: &str, holds: bool, found: impl Display) {
        self.wrong += u32::from(!holds);
        let word = if holds { "ok   " } else { "WRONG" };
        self.say(&format!("{word} {what}: {found}"));
    }

    fn picture(&mut self, name: &str) {
        let mut part = RECT::default();
        // Safety: a window of ours.
        let _ = unsafe { GetWindowRect(self.reach.window(), &mut part) };
        if let Err(why) = save(part, &self.folder.join(name).with_extension("bmp")) {
            self.say(&format!("      no picture {name}: {why}"));
        }
    }

    /// The page on the screen now, if it's what is there.
    fn now(&mut self) -> Option<Seen> {
        self.read().filter(|seen| seen.of(Row::Known) == KNOWN)
    }

    /// Whatever is where the page should be, read as if it were the page.
    fn read(&mut self) -> Option<Seen> {
        let pixels = self.look.at(self.at.0, self.at.1).ok()?;
        let light = |x: i32, y: i32| pixels[(y * WIDTH + x) as usize] & 0x00ff_ffff;
        let mut seen = Seen::default();
        for (row, word) in (0..).zip(&mut seen.rows) {
            for bit in 0..16 {
                let set = light(bit * 8 + 4, row * 8 + 4) & 0xff > 0x7f;
                *word |= u16::from(set) << bit;
            }
        }
        seen.off = (0..WIDTH)
            .map(|x| {
                let wanted = if x % 2 == 0 { 0xff } else { 0 };
                (0..3)
                    .map(|part| ((light(x, 100) >> (part * 8)) as u8).abs_diff(wanted))
                    .max()
            })
            .max()
            .flatten()
            .unwrap_or(0xff);
        Some(seen)
    }

    /// Why something isn't as it should be: what is on the screen there, and what the page and
    /// its program believe.
    fn tell(&mut self) {
        let seen = self.read().unwrap_or_default();
        let known = seen.of(Row::Known) == KNOWN;
        self.say(&format!(
            "      on the screen: the page {known}, rows {:x?}, its fine lines off by {}",
            seen.rows, seen.off
        ));
        let line = self.look.at(self.at.0, self.at.1 + 100);
        let line: Vec<_> = line.map_or(Vec::new(), |pixels| {
            let shades = pixels.iter().take(24);
            shades.map(|p| format!("{:06x}", p & 0x00ff_ffff)).collect()
        });
        self.say(&format!(
            "      the lines' first pixels: {}",
            line.join(" ")
        ));
        let since = self.reach.heard.count();
        self.reach.to_page.say("state");
        for word in ["told", "state"] {
            let said = self.reach.heard.wait(word, since, SOON);
            let said = said.unwrap_or_else(|| "nothing".into());
            self.say(&format!("      {word}: {said}"));
        }
        let before = self.count().0;
        std::thread::sleep(Duration::from_secs(1));
        let made = self.count().0.saturating_sub(before);
        self.say(&format!("      handed on in a second: {made}"));
    }

    /// The first moment it's as `wanted`, and how long that took.
    fn until(&mut self, most: Duration, wanted: impl Fn(&Seen) -> bool) -> Option<(Seen, f64)> {
        let began = Instant::now();
        while began.elapsed() < most {
            if let Some(seen) = self.now().filter(&wanted) {
                return Some((seen, began.elapsed().as_secs_f64() * 1000.0));
            }
        }
        None
    }

    /// The game's place on the screen, and from here on where the page is looked for.
    fn inside(&mut self, full: bool) -> RECT {
        let place = place_on_screen(self.reach.window(), full);
        self.at = (place.left, place.top);
        place
    }

    fn pixel(&mut self, x: i32, y: i32) -> u32 {
        let read = |look: &mut Look| look.at(x, y).map(|p| p[0] & 0x00ff_ffff);
        read(&mut self.look).unwrap_or(0xdead_0000)
    }

    fn about(&mut self) {
        let version = std::process::Command::new("cmd")
            .args(["/c", "ver"])
            .output();
        let version = version.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
        // Safety: COM calls on this thread, and a window of ours.
        let (card, dpi) = unsafe {
            let card = drawing().and_then(|d| d.adapter.GetDesc());
            let name = card.map(|d| String::from_utf16_lossy(&d.Description));
            (name, GetDpiForWindow(self.reach.window()))
        };
        let card = card.unwrap_or_default();
        let rate = self.look.refresh_rate();
        self.say(&format!(
            "      {}, drawn by {}, screen at {} % and {rate} a second",
            version.unwrap_or_default(),
            card.trim_end_matches('\0'),
            dpi * 100 / 96,
        ));
    }

    fn arrives(&mut self) -> bool {
        let heard = self.reach.heard.clone();
        let surface = heard.wait("surface", 0, Duration::from_secs(40)).is_some();
        let version = heard.wait("webview", 0, Duration::ZERO);
        let faster = heard.wait("faster-than-60", 0, Duration::ZERO);
        self.say(&format!(
            "      WebView2 {}, over 60 a second allowed: {}",
            version.unwrap_or_default(),
            faster.unwrap_or_default()
        ));
        self.check("the page's program hands over a picture", surface, surface);
        let loaded = heard.wait("loaded", 0, Duration::from_secs(20)).is_some();
        // The numbers that follow are for 100 %, whatever the screen.
        self.reach.ask(Do::Scale, 100);
        self.inside(false);
        let seen = self.until(Duration::from_secs(15), |s| s.of(Row::Scale) == 100);
        self.check(
            "the page is seen in the app's window",
            seen.is_some(),
            format!("loaded {loaded}, after {:.0} ms", seen.map_or(0.0, |s| s.1)),
        );
        self.picture("1-inside");
        if seen.is_none() {
            self.tell();
        }
        seen.is_some()
    }

    /// Of the page's program no window may show, WebView2's own neither. One without a size, off
    /// every screen or held back by Windows is told, and shows nobody anything.
    fn nothing_else_shows(&mut self) {
        let found = of_the_page(&windows(), &self.reach.others);
        let seen: Vec<_> = found.iter().filter(|w| w.seen).map(On::words).collect();
        for window in found.iter().filter(|w| !w.seen) {
            self.say(&format!("      not to be seen: {}", window.words()));
        }
        self.check(
            "nothing of the page's program is on the screen",
            seen.is_empty(),
            seen.join("; "),
        );
    }

    /// Pictures made so far, and the microseconds its program worked on them.
    fn count(&mut self) -> (u32, u64) {
        let since = self.reach.heard.count();
        self.reach.to_page.say("count");
        let said = self
            .reach
            .heard
            .wait("count", since, SOON)
            .unwrap_or_default();
        let mut words = said.split(' ');
        let made = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
        (made, words.next().and_then(|w| w.parse().ok()).unwrap_or(0))
    }

    fn rate(&mut self, what: &str) {
        let (made, worked) = self.count();
        let first = self.now().map_or(0, |s| s.of(Row::Frame));
        let (began, mut looks, mut fresh, mut last) = (Instant::now(), 0u32, 0u32, first);
        let mut longest = (Duration::ZERO, Instant::now());
        while began.elapsed() < SOON {
            let Some(seen) = self.now() else { continue };
            looks += 1;
            if seen.of(Row::Frame) != last {
                fresh += 1;
                last = seen.of(Row::Frame);
                longest = (longest.0.max(longest.1.elapsed()), Instant::now());
            }
        }
        let took = began.elapsed().as_secs_f64();
        let (then, more) = self.count();
        let made = then.saturating_sub(made);
        let each = more.saturating_sub(worked) as f64 / f64::from(made.max(1)) / 1000.0;
        let painted = last.wrapping_sub(first);
        self.check(
            &format!("pictures a second {what}"),
            fresh > 0,
            format!(
                "painted by the page {:.0}, handed on {:.0}, seen on the screen {:.0} (looked {:.0} times), longest gap {:.0} ms, {each:.2} ms of work each",
                f64::from(painted) / took,
                f64::from(made) / took,
                f64::from(fresh) / took,
                f64::from(looks) / took,
                longest.0.as_secs_f64() * 1000.0,
            ),
        );
    }

    fn pointer(&mut self) {
        let place = self.inside(false);
        let (x, y) = (300, 260);
        go(place.left + x, place.top + y);
        let mut took = Vec::new();
        for _ in 0..20 {
            let Some(before) = self.now().map(|s| s.of(Row::Clicks)) else {
                break;
            };
            press(&[MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP], 0);
            let clicked = self.until(SOON, |s| s.of(Row::Clicks) == before.wrapping_add(1));
            let Some((_, ms)) = clicked else { break };
            took.push(ms);
            std::thread::sleep(Duration::from_millis(37));
        }
        let seen = self.now().unwrap_or_default();
        let there = (i32::from(seen.of(Row::X)), i32::from(seen.of(Row::Y)));
        self.check(
            "a click gets to the page, at its pixel",
            took.len() == 20 && there == (x, y),
            format!(
                "{} of 20, at {there:?}, seen after {}",
                took.len(),
                middle(&mut took)
            ),
        );
        press(&[MOUSEEVENTF_WHEEL], -120);
        press(&[MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP], 0);
        let turned = self
            .until(SOON, |s| s.of(Row::Wheel) == 1 && s.has(RIGHT))
            .is_some();
        self.check("the wheel and the right button too", turned, turned);
        // Safety: a plain question.
        let front = unsafe { GetForegroundWindow() } == self.reach.window();
        self.check(
            "the app is still in front, with Windows' keys",
            front,
            front,
        );
    }

    fn keys(&mut self) {
        let mut took = Vec::new();
        for _ in 0..20 {
            let Some(before) = self.now().map(|s| s.of(Row::Keys)) else {
                break;
            };
            strike(VIRTUAL_KEY(0x57));
            let struck = self.until(SOON, |s| s.of(Row::Keys) == before.wrapping_add(1));
            let Some((_, ms)) = struck else { break };
            took.push(ms);
            std::thread::sleep(Duration::from_millis(37));
        }
        let seen = self.now().unwrap_or_default();
        let letter = char::from_u32(seen.of(Row::Letter).into()).unwrap_or('?');
        let known = seen.has(FOCUS);
        self.check(
            "a key gets to the page",
            took.len() == 20 && letter == 'w' && known,
            format!(
                "{} of 20, {letter:?}, it knows it has them: {known}, seen after {}",
                took.len(),
                middle(&mut took)
            ),
        );
        strike(VK_ESCAPE);
        std::thread::sleep(Duration::from_millis(300));
        let before = self.now().map(|s| s.of(Row::Keys));
        strike(VIRTUAL_KEY(0x57));
        std::thread::sleep(Duration::from_millis(300));
        let after = self.now().map(|s| s.of(Row::Keys));
        self.check(
            "Esc gives the keys back to the app",
            before.is_some() && before == after,
            format!("{before:?} then {after:?}"),
        );
    }

    fn menu(&mut self) {
        let place = self.inside(false);
        let part = menu(place);
        let (x, y) = ((part.left + part.right) / 2, (part.top + part.bottom) / 2);
        self.reach.ask(Do::Menu, 1);
        std::thread::sleep(Duration::from_millis(300));
        let colour = self.pixel(x, y);
        self.picture("2-menu-over-it");
        self.check(
            "our menu lies over the game",
            alike(colour, MENU),
            format!("{colour:06x}"),
        );
        let before = self.now().map(|s| s.of(Row::Clicks));
        let since = self.reach.heard.count();
        go(x, y);
        press(&[MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP], 0);
        let ours = self.reach.heard.wait("menu-pressed", since, SOON).is_some();
        let after = self.now().map(|s| s.of(Row::Clicks));
        self.check(
            "a click on it is the menu's alone",
            ours && before == after,
            format!("{ours}, {before:?} then {after:?}"),
        );
        self.reach.ask(Do::Under, 1);
        std::thread::sleep(Duration::from_millis(500));
        let (colour, there) = (self.pixel(x, y), self.now().is_some());
        self.picture("3-as-gpui-is-now");
        self.say(&format!("      in GPUI's order of today the menu is over the game: {}, and the game is seen: {there}", alike(colour, MENU)));
        self.reach.ask(Do::Under, 0);
        self.reach.ask(Do::Menu, 0);
        std::thread::sleep(Duration::from_millis(500));
    }

    fn sharp(&mut self) {
        for scale in [100u16, 125, 150] {
            self.reach.ask(Do::Scale, scale as isize);
            let seen = self.until(SOON, |s| s.of(Row::Scale) == scale && s.sharp());
            self.picture(&format!("4-at-{scale}"));
            self.check(
                &format!("at {scale} % every pixel is as painted"),
                seen.is_some(),
                match seen {
                    Some((seen, ms)) => format!("after {ms:.0} ms, off by {} of 255", seen.off),
                    None => "not in 5 s".into(),
                },
            );
            if seen.is_none() {
                self.tell();
            }
        }
        self.reach.ask(Do::Scale, 100);
        let window = self.reach.window();
        let mut frame = RECT::default();
        // Safety: a window of ours.
        let grown = unsafe {
            let _ = GetWindowRect(window, &mut frame);
            let (width, height) = (frame.right - frame.left + 41, frame.bottom - frame.top + 23);
            SetWindowPos(window, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER)
        };
        let place = self.inside(false);
        let corner = |m: &mut Self| m.pixel(place.right - 2, place.top + 60);
        let began = Instant::now();
        while !alike(corner(self), PAGE) && began.elapsed() < SOON {}
        let took = began.elapsed();
        let seen = self.until(SOON, |s| s.sharp()).is_some();
        self.check(
            "another size: it fills the place, and is sharp",
            grown.is_ok() && seen && took < SOON,
            format!("after {} ms", took.as_millis()),
        );
    }

    fn away(&mut self) {
        self.reach.ask(Do::Shown, 0);
        std::thread::sleep(Duration::from_millis(500));
        let before = self.count().0;
        std::thread::sleep(Duration::from_secs(2));
        let made = self.count().0.saturating_sub(before);
        let last = self.now().map(|s| s.of(Row::Frame));
        self.reach.ask(Do::Shown, 1);
        let again = self.until(SOON, |s| Some(s.of(Row::Frame)) != last);
        self.check(
            "put away it draws nothing, shown again it goes on",
            made <= 2 && again.is_some(),
            format!(
                "{made} pictures in 2 s, back after {:.0} ms",
                again.map_or(0.0, |s| s.1)
            ),
        );
    }

    fn full(&mut self) {
        self.reach.ask(Do::Full, 1);
        std::thread::sleep(Duration::from_millis(500));
        self.inside(true);
        let seen = self.until(SOON, |s| s.sharp());
        self.picture("5-full");
        self.check("over the whole screen", seen.is_some(), seen.is_some());
        if seen.is_some() {
            self.rate("over the whole screen");
        }
        self.reach.ask(Do::Full, 0);
        std::thread::sleep(Duration::from_millis(500));
        self.inside(false);
    }

    fn out(&mut self) {
        let Some(before) = self.go_out(false) else {
            return;
        };
        self.keeps_the_pointer("in its own window");
        self.come_back(before, false);
        self.keeps_the_pointer("inside");
    }

    /// As the first trial had it, which didn't come back: in the window WebView2 was made with.
    /// Only told, and which of three ways brings it back.
    fn out_in_its_first_window(&mut self) {
        let wrong = self.wrong;
        if let Some(before) = self.go_out(true)
            && !self.come_back(before, true)
        {
            for (what, asked) in [
                ("shown again", ["shown 0", "shown 1"]),
                ("captured again", ["again", "state"]),
            ] {
                asked.iter().for_each(|line| self.reach.to_page.say(line));
                let back = self.until(Duration::from_secs(3), |s| s.of(Row::Keys) == before);
                self.say(&format!("      {what}: back {}", back.is_some()));
            }
        }
        self.say("      the two above were the first trial's way: not counted");
        self.wrong = wrong;
    }

    /// Into a window of its own; the keys the page had heard until then.
    fn go_out(&mut self, same: bool) -> Option<u16> {
        self.inside(false);
        let before = self.now().map_or(0, |s| s.of(Row::Keys));
        let since = self.reach.heard.count();
        self.reach.ask(Do::Out, isize::from(same));
        let own = self
            .reach
            .heard
            .wait("own", since, SOON)
            .unwrap_or_default();
        let at: Vec<i32> = own.split(' ').filter_map(|w| w.parse().ok()).collect();
        let Some(&[x, y]) = at.first_chunk() else {
            self.check("a window of its own", false, own);
            return None;
        };
        self.at = (x, y);
        let seen = self.until(SOON, |s| s.sharp());
        self.picture("6-its-own-window");
        let stays = seen.is_some_and(|(s, _)| before > 0 && s.of(Row::Keys) == before);
        self.check(
            "a window of its own, with the page as it was",
            stays,
            format!("sharp {}, the same page {stays}", seen.is_some()),
        );
        if !stays {
            self.tell();
        }
        Some(before)
    }

    fn come_back(&mut self, before: u16, same: bool) -> bool {
        self.reach.ask(Do::In, isize::from(same));
        std::thread::sleep(Duration::from_millis(500));
        self.inside(false);
        // The page heard more keys if the pointer was tried meanwhile.
        let first = self.until(SOON, |s| s.of(Row::Keys) >= before && s.sharp());
        let goes_on = first
            .and_then(|(first, _)| self.until(SOON, |s| s.of(Row::Frame) != first.of(Row::Frame)));
        self.check(
            "and back inside, where it goes on",
            goes_on.is_some(),
            format!("seen {}, goes on {}", first.is_some(), goes_on.is_some()),
        );
        if goes_on.is_none() {
            self.tell();
        }
        goes_on.is_some()
    }

    /// For games you look round in. Only told, whatever comes of it.
    fn keeps_the_pointer(&mut self, place: &str) {
        // On the page: where it was looked for last is its corner.
        let (x, y) = self.at;
        go(x + 400, y + 300);
        press(&[MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP], 0);
        std::thread::sleep(Duration::from_millis(300));
        let heard = self.now().map(|s| (s.of(Row::Clicks), s.of(Row::Keys)));
        strike(VIRTUAL_KEY(0x4c));
        let kept = self.until(Duration::from_secs(3), |s| s.has(LOCKED) || s.has(REFUSED));
        let locked = kept.is_some_and(|(s, _)| s.has(LOCKED));
        let since = self.reach.heard.count();
        self.reach.to_page.say("state");
        let state = self.reach.heard.wait("state", since, SOON);
        let before = self.now().map_or(0, |s| s.of(Row::Moved));
        for _ in 0..10 {
            shove(7, 0);
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        let after = self.now();
        let moved = after.map_or(0, |s| s.of(Row::Moved)).wrapping_sub(before) as i16;
        strike(VK_ESCAPE);
        let free = self
            .until(Duration::from_secs(3), |s| !s.has(LOCKED))
            .is_some();
        self.say(&format!(
            "      {place}, the pointer kept: {locked}; clicks and keys {heard:?} then {:?}; ten moves by 7 came to {moved}; free after Esc: {free}; {}",
            after.map(|s| (s.of(Row::Clicks), s.of(Row::Keys))),
            state.unwrap_or_default(),
        ));
    }

    /// A list the page opens stands in a window of the browser's own. Only told: the real thing
    /// must refuse it, as on the Mac.
    fn list(&mut self) {
        let place = self.inside(false);
        let before = windows();
        go(place.left + 60, place.top + 212);
        press(&[MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP], 0);
        std::thread::sleep(Duration::from_secs(1));
        let new = windows().into_iter().filter(|w| !w.is_in(&before));
        let new: Vec<_> = new.map(|w| w.words()).collect();
        self.picture("7-a-list");
        self.say(&format!("      a list opened {} windows", new.len()));
        for window in new {
            self.say(&format!("        {window}"));
        }
        strike(VK_ESCAPE);
        std::thread::sleep(Duration::from_millis(500));
    }

    fn ends(&mut self) {
        let place = self.inside(false);
        let killed = (self
            .reach
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
        .kill();
        std::thread::sleep(Duration::from_secs(1));
        let left = self.now().is_some();
        self.say(&format!(
            "      its program killed ({}): the last picture stays by itself: {left}",
            killed.is_ok()
        ));
        self.reach.ask(Do::Empty, 0);
        self.reach.ask(Do::Menu, 1);
        std::thread::sleep(Duration::from_millis(500));
        let part = menu(place);
        let alive = alike(self.pixel(part.left + 80, part.top + 40), MENU);
        let gone = self.now().is_none();
        self.picture("8-its-program-ended");
        self.check(
            "the app goes on, with the place empty",
            alive && gone,
            format!("{alive}, {gone}"),
        );
    }
}

/// The same colour, but for how a graphics card rounds.
fn alike(one: u32, other: u32) -> bool {
    (0..3).all(|part| {
        let light = |colour: u32| (colour >> (part * 8)) as u8;
        light(one).abs_diff(light(other)) <= 2
    })
}

fn middle(took: &mut [f64]) -> String {
    took.sort_by(f64::total_cmp);
    match (took.get(took.len() / 2), took.last()) {
        (Some(middle), Some(longest)) => format!("{middle:.0} ms, at most {longest:.0}"),
        _ => "never".into(),
    }
}

fn go(x: i32, y: i32) {
    // Safety: numbers alone.
    let _ = unsafe { SetCursorPos(x, y) };
    shove(0, 0);
    std::thread::sleep(Duration::from_millis(100));
}

fn shove(right: i32, down: i32) {
    send(&[mouse(MOUSEEVENTF_MOVE, right, down, 0)]);
}

fn press(all: &[MOUSE_EVENT_FLAGS], turned: i32) {
    let all: Vec<_> = all.iter().map(|flag| mouse(*flag, 0, 0, turned)).collect();
    send(&all);
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, turned: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: turned as u32,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn strike(key: VIRTUAL_KEY) {
    let one = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    send(&[one(Default::default()), one(KEYEVENTF_KEYUP)]);
}

fn send(all: &[INPUT]) {
    // Safety: whole structures, of their true length.
    unsafe { SendInput(all, size_of::<INPUT>() as i32) };
}

/// A window that Windows calls visible.
#[derive(Clone)]
pub struct On {
    window: usize,
    kind: String,
    title: String,
    program: String,
    at: RECT,
    /// Whether a person could see it.
    seen: bool,
}

impl On {
    fn is_in(&self, others: &[On]) -> bool {
        others.iter().any(|other| other.window == self.window)
    }

    fn words(&self) -> String {
        let RECT {
            left,
            top,
            right,
            bottom,
        } = self.at;
        format!(
            "{} {:?} of {}, {} by {} at {left}, {top}, to be seen: {}",
            self.kind,
            self.title,
            self.program,
            right - left,
            bottom - top,
            self.seen
        )
    }
}

pub fn windows() -> Vec<On> {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        // Safety: the list below, which outlives the call.
        let found = unsafe { &mut *(found.0 as *mut Vec<On>) };
        // Safety: a question about a window that may be gone, which Windows answers with false.
        if unsafe { IsWindowVisible(window) }.as_bool() {
            found.push(about(window));
        }
        BOOL(1)
    }
    let mut found: Vec<On> = Vec::new();
    // Safety: the list lives until the call is over.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut found as isize)) };
    found
}

fn about(window: HWND) -> On {
    let text = |letters: &[u16], length: i32| {
        String::from_utf16_lossy(&letters[..length.clamp(0, letters.len() as i32) as usize])
    };
    let (mut kind, mut title, mut path) = ([0; 64], [0; 64], [0; 300]);
    let (mut at, mut program, mut held_back) = (RECT::default(), 0, 0u32);
    let mut length = path.len() as u32;
    // Safety: questions about a window that may be gone, with places of ours and their lengths.
    unsafe {
        let kind_length = GetClassNameW(window, &mut kind);
        let title_length = GetWindowTextW(window, &mut title);
        let _ = GetWindowRect(window, &mut at);
        GetWindowThreadProcessId(window, Some(&mut program));
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut held_back).cast(),
            size_of::<u32>() as u32,
        );
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, program) {
            let into = PWSTR(path.as_mut_ptr());
            if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, into, &mut length).is_err() {
                length = 0;
            }
            let _ = CloseHandle(process);
        } else {
            length = 0;
        }
        let screens = [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ];
        let [x, y, width, height] = screens.map(|what| GetSystemMetrics(what));
        let on_a_screen =
            at.left.max(x) < at.right.min(x + width) && at.top.max(y) < at.bottom.min(y + height);
        let path = text(&path, length as i32);
        On {
            window: window.0 as usize,
            kind: text(&kind, kind_length),
            title: text(&title, title_length),
            program: path.rsplit('\\').next().unwrap_or("").to_owned(),
            at,
            seen: on_a_screen && held_back == 0,
        }
    }
}

/// Of these, the ones the page's program could have made: its own window, and WebView2's. The
/// `others` were there before it: somebody's own browser looks the same.
fn of_the_page(all: &[On], others: &[On]) -> Vec<On> {
    let ours = |window: &On| {
        let kind = &window.kind;
        let ours = kind.starts_with("YappInsideTrialPage") || kind.starts_with("Chrome");
        ours && !window.is_in(others)
    };
    all.iter().filter(|w| ours(w)).cloned().collect()
}
