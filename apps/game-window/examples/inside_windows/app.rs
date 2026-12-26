//! The stand-in for YAPP: a window drawn the way GPUI 0.3 draws its own on Windows (one
//! DirectComposition visual over the whole window), with a hole where the game goes. The game's
//! picture is a second visual, from the handle alone. This program never reads a pixel of it.

#![allow(unsafe_code)] // Calls into Windows, on the thread that made the window.

use std::cell::RefCell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::io::AsRawHandle as _;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HWND, LPARAM, LRESULT, POINT,
    RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11DeviceContext1, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_UNKNOWN};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SWAP_CHAIN_FLAG, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    PtInRect, ScreenToClient, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, IUnknown, Interface as _, PCWSTR, w};

use crate::draw::{Drawing, chain, drawing};
use crate::{measure, page};

type Failure = Box<dyn std::error::Error>;

/// The game's place in the window at the size it opens: 720 by 480 pixels, whole points at
/// 100, 125 and 150 %.
const CLIENT: (i32, i32) = (900, 640);

/// What the measuring asks the window for, as `WM_APP` with one of these and a number.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(usize)]
pub enum Do {
    Surface = 1,
    Menu,
    Scale,
    /// 1: our own drawing under the game's, as GPUI has it today.
    Under,
    Shown,
    Out,
    In,
    /// The picture goes, as when its program ended.
    Empty,
    Full,
    Close,
}

const ALL: [Do; 10] = [
    Do::Surface,
    Do::Menu,
    Do::Scale,
    Do::Under,
    Do::Shown,
    Do::Out,
    Do::In,
    Do::Empty,
    Do::Full,
    Do::Close,
];

/// What the page's program said, for the thread that measures.
#[derive(Default)]
pub struct Heard {
    lines: Mutex<Vec<(Instant, String)>>,
    new: Condvar,
}

impl Heard {
    fn push(&self, line: String) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push((Instant::now(), line));
        self.new.notify_all();
    }

    pub fn count(&self) -> usize {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.len()
    }

    /// The first line after the first `since` that begins with `start`: what follows it.
    pub fn wait(&self, start: &str, since: usize, most: Duration) -> Option<String> {
        let end = Instant::now() + most;
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let found = lines.iter().skip(since).find_map(|(_, line)| {
                let rest = line.strip_prefix(start)?;
                Some(rest.trim_start().to_owned())
            });
            let left = end.saturating_duration_since(Instant::now());
            if found.is_some() || left.is_zero() {
                return found;
            }
            let waited = self.new.wait_timeout(lines, left);
            lines = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub fn all(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().map(|(_, line)| line.clone()).collect()
    }
}

/// The window and the page's program, for the thread that measures.
#[derive(Clone)]
pub struct Reach {
    window: isize,
    pub heard: Arc<Heard>,
    pub child: Arc<Mutex<Child>>,
    pub to_page: ToPage,
    /// The windows on the screen before the page's program was started.
    pub others: Arc<Vec<measure::On>>,
}

impl Reach {
    pub fn window(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    pub fn ask(&self, what: Do, number: isize) {
        // Safety: numbers alone, to a window of ours.
        let _ = unsafe {
            PostMessageW(
                Some(self.window()),
                WM_APP,
                WPARAM(what as usize),
                LPARAM(number),
            )
        };
    }
}

#[derive(Clone)]
pub struct ToPage(Arc<Mutex<ChildStdin>>);

impl ToPage {
    pub fn say(&self, line: &str) {
        let mut to = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // It ended: what it said last is in the log.
        let _ = writeln!(to, "{line}").and_then(|()| to.flush());
    }
}

/// One visual tree of the window's two.
struct Layer {
    device: IDCompositionDevice,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
}

struct App {
    window: HWND,
    drawing: Drawing,
    chain: IDXGISwapChain1,
    ours: Option<Layer>,
    game: Option<Layer>,
    surface: Option<HANDLE>,
    to_page: ToPage,
    heard: Arc<Heard>,
    menu: bool,
    under: bool,
    full: Option<RECT>,
    /// Of the page, in a hundred; 0 is the screen's own.
    scale: i32,
    has_keys: bool,
    held: u32,
    counted: (Instant, u32),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn run(only_measures: bool) -> Result<(), Failure> {
    // Safety: before there is a window.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let others = Arc::new(measure::windows());
    let mut child = Command::new(std::env::current_exe()?)
        .arg("page")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let kept = page::folder(child.id());
    let said = child.stdout.take().ok_or("no pipe")?;
    let to_page = ToPage(Arc::new(Mutex::new(child.stdin.take().ok_or("no pipe")?)));
    let window = open_window()?;
    let heard = Arc::new(Heard::default());
    let app = App::new(window, to_page.clone(), heard.clone())?;
    APP.with(|a| *a.borrow_mut() = Some(app));
    let reach = Reach {
        window: window.0 as isize,
        heard: heard.clone(),
        child: Arc::new(Mutex::new(child)),
        to_page: to_page.clone(),
        others,
    };
    let theirs = reach.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(said).lines().map_while(Result::ok) {
            if let Some(number) = line.strip_prefix("surface ") {
                match taken_over(&theirs, number) {
                    Ok(handle) => theirs.ask(Do::Surface, handle.0 as isize),
                    Err(why) => heard.push(format!("odd surface: {why}")),
                }
            }
            heard.push(line);
        }
        heard.push("gone".into());
    });
    // Safety: a window of ours.
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        if only_measures {
            // On GitHub's machine the window of whatever started this may lie over it.
            let (keep, over) = (SWP_NOMOVE | SWP_NOSIZE, Some(HWND_TOPMOST));
            let _ = SetWindowPos(window, over, 0, 0, 0, 0, keep);
        }
        let _ = SetForegroundWindow(window);
    }
    let folder = measure::folder()?;
    let measures = std::thread::spawn({
        let reach = reach.clone();
        move || {
            let held = measure::all(&reach, &folder, only_measures);
            if only_measures {
                reach.ask(Do::Close, 0);
            }
            held
        }
    });
    let mut message = MSG::default();
    // Safety: this thread's own messages.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    APP.with(|a| a.borrow_mut().take());
    to_page.say("stop");
    let ended = (reach.child.lock().unwrap_or_else(PoisonError::into_inner)).wait();
    println!("      the page's program ended: {ended:?}");
    // Its browser closes a moment later, and has the folder open until then.
    for _ in 0..50 {
        if std::fs::remove_dir_all(&kept).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !only_measures {
        return Ok(());
    }
    match measures.join() {
        Ok(true) => Ok(()),
        Ok(false) => Err("something didn't hold".into()),
        Err(_) => Err("the measuring stopped".into()),
    }
}

/// The page's program has the handle; this one, which started it, takes a copy. So nobody else
/// can use the number, and the page's program needs no way into this one.
fn taken_over(reach: &Reach, number: &str) -> Result<HANDLE, Failure> {
    let theirs = HANDLE(number.parse::<usize>()? as *mut _);
    let mut ours = HANDLE::default();
    let child = reach.child.lock().unwrap_or_else(PoisonError::into_inner);
    // Safety: the child's process handle is open while it's locked.
    unsafe {
        DuplicateHandle(
            HANDLE(child.as_raw_handle()),
            theirs,
            GetCurrentProcess(),
            &mut ours,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )?;
    }
    Ok(ours)
}

fn open_window() -> windows_core::Result<HWND> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(hears),
        lpszClassName: w!("YappInsideTrialApp"),
        // Safety: this program itself.
        hInstance: unsafe { GetModuleHandleW(None)? }.into(),
        // Safety: an arrow that is part of Windows.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        style: CS_DBLCLKS,
        ..Default::default()
    };
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: CLIENT.0,
        bottom: CLIENT.1,
    };
    // Safety: the class lives as long as the program.
    unsafe {
        AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW)?;
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_APPWINDOW,
            class.lpszClassName,
            w!("Game trial: measuring, hands off for a minute"),
            WS_OVERLAPPEDWINDOW,
            20,
            10,
            frame.right - frame.left,
            frame.bottom - frame.top,
            None,
            None,
            Some(class.hInstance),
            None,
        )
    }
}

unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let done = APP.with(|app| {
        // Windows calls in again from some of what the app does. It knows of that already.
        let mut app = app.try_borrow_mut().ok()?;
        app.as_mut()?.hears(message, w, l)
    });
    if message == WM_DESTROY {
        // Safety: ends this thread's loop.
        unsafe { PostQuitMessage(0) };
    }
    // Safety: what Windows gave, handed on.
    done.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, w, l) })
}

/// Where the game goes in a window this large.
pub fn place(width: i32, height: i32, full: bool) -> RECT {
    match full {
        true => RECT {
            left: 0,
            top: 0,
            right: width.max(1),
            bottom: height.max(1),
        },
        false => RECT {
            left: 100,
            top: 60,
            right: (width - 80).max(101),
            bottom: (height - 100).max(61),
        },
    }
}

/// A menu of ours over the game.
pub fn menu(place: RECT) -> RECT {
    RECT {
        left: place.left + 200,
        top: place.top + 150,
        right: place.left + 420,
        bottom: place.top + 330,
    }
}

impl App {
    fn new(window: HWND, to_page: ToPage, heard: Arc<Heard>) -> Result<App, Failure> {
        let drawing = drawing()?;
        // Safety: plain makers.
        let chain = unsafe {
            let factory: IDXGIFactory2 = drawing.adapter.GetParent()?;
            let look = chain(
                CLIENT.0 as u32,
                CLIENT.1 as u32,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            );
            factory.CreateSwapChainForComposition(&drawing.device, &look, None)?
        };
        let mut app = App {
            window,
            drawing,
            chain,
            ours: None,
            game: None,
            surface: None,
            to_page,
            heard,
            menu: false,
            under: false,
            full: None,
            scale: 0,
            has_keys: false,
            held: 0,
            counted: (Instant::now(), 0),
        };
        app.layers()?;
        app.sized()?;
        Ok(app)
    }

    /// Windows gives a window two visual trees, one over the other. GPUI takes the lower; ours
    /// has to be the upper for a menu to lie over the game.
    fn layers(&mut self) -> Result<(), Failure> {
        (self.ours, self.game) = (None, None);
        let ours = self.layer(!self.under)?;
        // Safety: COM calls on this thread.
        unsafe {
            ours.visual.SetContent(&self.chain)?;
            ours.device.Commit()?;
        }
        self.ours = Some(ours);
        if let Some(surface) = self.surface {
            let game = self.layer(self.under)?;
            // Safety: a handle of ours, open until the program ends.
            let picture: IUnknown = unsafe { game.device.CreateSurfaceFromHandle(surface)? };
            // Safety: COM calls on this thread.
            unsafe { game.visual.SetContent(&picture)? };
            self.game = Some(game);
            self.put_game()?;
        }
        Ok(())
    }

    fn layer(&self, upper: bool) -> Result<Layer, Failure> {
        let dxgi: IDXGIDevice = self.drawing.device.cast()?;
        // Safety: COM calls on this thread, for a window of ours.
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = device.CreateTargetForHwnd(self.window, upper)?;
            let visual = device.CreateVisual()?;
            target.SetRoot(&visual)?;
            Ok(Layer {
                device,
                _target: target,
                visual,
            })
        }
    }

    fn put_game(&self) -> Result<(), Failure> {
        let (Some(game), place) = (&self.game, self.place()) else {
            return Ok(());
        };
        let whole = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: (place.right - place.left) as f32,
            bottom: (place.bottom - place.top) as f32,
        };
        // Safety: COM calls on this thread.
        unsafe {
            game.visual.SetOffsetX2(place.left as f32)?;
            game.visual.SetOffsetY2(place.top as f32)?;
            // Whatever size its picture has, it's never larger than its place.
            game.visual.SetClip2(&whole)?;
            game.device.Commit()?;
        }
        Ok(())
    }

    fn client(&self) -> (i32, i32) {
        let mut client = RECT::default();
        // Safety: a window of ours.
        let _ = unsafe { GetClientRect(self.window, &mut client) };
        (client.right, client.bottom)
    }

    fn place(&self) -> RECT {
        let (width, height) = self.client();
        place(width, height, self.full.is_some())
    }

    fn sized(&mut self) -> Result<(), Failure> {
        let (width, height) = self.client();
        if width == 0 || height == 0 {
            return Ok(()); // Minimised.
        }
        // Safety: nobody holds a picture of the chain between drawings.
        unsafe {
            self.chain.ResizeBuffers(
                0,
                width as u32,
                height as u32,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.draw()?;
        self.put_game()?;
        let place = self.place();
        // Safety: a window of ours.
        let screen = unsafe { GetDpiForWindow(self.window) } as i32 * 100 / 96;
        let scale = if self.scale == 0 { screen } else { self.scale };
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        self.to_page.say(&format!("place {width} {height} {scale}"));
        Ok(())
    }

    /// Our own picture: dark, a hole for the game, and a menu over it.
    fn draw(&self) -> Result<(), Failure> {
        const DARK: [f32; 4] = [0.09, 0.1, 0.13, 1.0];
        const FRAME: [f32; 4] = [0.2, 0.45, 1.0, 1.0];
        const MENU: [f32; 4] = [0.8, 0.1, 0.5, 1.0];
        let place = self.place();
        let round = RECT {
            left: place.left - 3,
            top: place.top - 3,
            right: place.right + 3,
            bottom: place.bottom + 3,
        };
        // Safety: COM calls on this thread; the picture is let go before it's shown.
        unsafe {
            let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            let mut view = None;
            let device = &self.drawing.device;
            device.CreateRenderTargetView(&back, None, Some(&mut view))?;
            let view: ID3D11RenderTargetView = view.ok_or("no view")?;
            let context: ID3D11DeviceContext1 = self.drawing.context.cast()?;
            context.ClearRenderTargetView(&view, &DARK);
            if self.has_keys {
                context.ClearView(&view, &FRAME, Some(&[round]));
            }
            context.ClearView(&view, &[0.0; 4], Some(&[place]));
            if self.menu {
                context.ClearView(&view, &MENU, Some(&[menu(place)]));
            }
            drop((view, back));
            self.chain.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }

    fn hears(&mut self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let done = match message {
            WM_APP => self.does(*ALL.iter().find(|d| **d as usize == w.0)?, l.0),
            WM_SIZE => self.sized(),
            WM_PAINT => {
                // Safety: a window of ours.
                let _ = unsafe { ValidateRect(Some(self.window), None) };
                Ok(())
            }
            WM_TIMER => {
                self.title();
                Ok(())
            }
            WM_KILLFOCUS => self.keys(false),
            WM_MOUSEFIRST..=WM_MOUSELAST => return self.mouse(message, w, l),
            WM_KEYDOWN | WM_KEYUP | WM_CHAR => return self.key(message, w, l),
            _ => return None,
        };
        if let Err(why) = done {
            self.heard.push(format!("odd app {message:#x}: {why}"));
        }
        Some(LRESULT(0))
    }

    fn does(&mut self, what: Do, number: isize) -> Result<(), Failure> {
        let on = number != 0;
        match what {
            Do::Surface => {
                self.surface = Some(HANDLE(number as *mut _));
                self.layers()?;
                self.sized()?;
            }
            Do::Menu => {
                self.menu = on;
                self.draw()?;
            }
            Do::Scale => {
                self.scale = number as i32;
                self.sized()?;
            }
            Do::Under => {
                self.under = on;
                self.layers()?;
            }
            Do::Shown => self.to_page.say(&format!("shown {number}")),
            Do::Out => self.to_page.say(&format!("out {number}")),
            Do::In => self.to_page.say(&format!("in {number}")),
            Do::Empty => {
                self.game = None;
                if let Some(surface) = self.surface.take() {
                    // Safety: ours, and used no more.
                    unsafe { CloseHandle(surface)? };
                }
            }
            Do::Full => self.fill(on)?,
            // Safety: a window of ours.
            Do::Close => unsafe {
                PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0))?
            },
        }
        Ok(())
    }

    /// The window over the whole screen, and the game over the whole window.
    fn fill(&mut self, on: bool) -> Result<(), Failure> {
        // Safety: a window of ours, and structures of their true length.
        unsafe {
            let (style, to) = if on {
                let mut now = RECT::default();
                GetWindowRect(self.window, &mut now)?;
                self.full.get_or_insert(now);
                let screen = MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(screen, &mut info);
                (WS_POPUP, info.rcMonitor)
            } else if let Some(before) = self.full.take() {
                (WS_OVERLAPPEDWINDOW, before)
            } else {
                return Ok(());
            };
            SetWindowLongPtrW(self.window, GWL_STYLE, (style | WS_VISIBLE).0 as isize);
            SetWindowPos(
                self.window,
                None,
                to.left,
                to.top,
                to.right - to.left,
                to.bottom - to.top,
                SWP_FRAMECHANGED | SWP_NOZORDER,
            )?;
        }
        self.sized()
    }

    fn keys(&mut self, has: bool) -> Result<(), Failure> {
        if std::mem::replace(&mut self.has_keys, has) == has {
            return Ok(());
        }
        self.draw()
    }

    fn mouse(&mut self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let mut at = POINT {
            x: i32::from(l.0 as i16),
            y: i32::from((l.0 >> 16) as i16),
        };
        let wheel = matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
        if wheel {
            // Safety: a window of ours. Only the wheel says where on the screen it is.
            let _ = unsafe { ScreenToClient(self.window, &mut at) };
        }
        let place = self.place();
        // Safety: plain sums.
        let (over, on_menu) = unsafe {
            let on_menu = self.menu && PtInRect(&menu(place), at).as_bool();
            (PtInRect(&place, at).as_bool() && !on_menu, on_menu)
        };
        if self.held == 0 && !over {
            if message == WM_LBUTTONDOWN {
                if on_menu {
                    self.heard.push("menu-pressed".into());
                }
                let _ = self.keys(false);
            }
            return None;
        }
        // Safety: a window of ours.
        match message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK
            | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK => {
                self.held += 1;
                unsafe { SetCapture(self.window) };
                let _ = self.keys(true);
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                self.held = self.held.saturating_sub(1);
                if self.held == 0 {
                    let _ = unsafe { ReleaseCapture() };
                }
            }
            _ => {}
        }
        let held = w.0 & 0xffff;
        let turned = if wheel { (w.0 >> 16) as u16 } else { 0 };
        self.to_page.say(&format!(
            "mouse {message} {held} {} {} {}",
            i32::from(turned as i16),
            at.x - place.left,
            at.y - place.top
        ));
        Some(LRESULT(0))
    }

    fn key(&mut self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let key = w.0 as u32;
        if !self.has_keys {
            if message == WM_KEYDOWN {
                self.plays(key);
            }
            return None;
        }
        if key == u32::from(VK_ESCAPE.0) {
            let _ = self.keys(false);
            // A page that keeps the pointer lets go of it too.
            self.to_page
                .say(&key_words("rawKeyDown", 27, "Escape", "Escape"));
            self.to_page
                .say(&key_words("keyUp", 27, "Escape", "Escape"));
            return Some(LRESULT(0));
        }
        if message == WM_CHAR {
            let typed = char::from_u32(key).filter(|c| !c.is_control() || *c == '\r')?;
            let line = serde_json::json!({ "type": "char", "text": typed.to_string(), "modifiers": modifiers() });
            self.to_page.say(&format!("key {line}"));
            return Some(LRESULT(0));
        }
        let (name, code) = named(key);
        let kind = if message == WM_KEYUP {
            "keyUp"
        } else {
            "rawKeyDown"
        };
        let mut line = key_words(kind, key, &name, &code);
        if message == WM_KEYDOWN && l.0 >> 30 & 1 == 1 {
            line = line.replacen('{', "{\"autoRepeat\":true,", 1);
        }
        self.to_page.say(&line);
        Some(LRESULT(0))
    }

    /// The keys for whoever plays with the trial, while the game hasn't got them.
    fn plays(&mut self, key: u32) {
        let done = match char::from_u32(key) {
            Some('M') => self.does(Do::Menu, isize::from(!self.menu)),
            Some('F') => self.does(Do::Full, isize::from(self.full.is_none())),
            Some('O') => self.does(Do::Out, 0),
            Some('I') => self.does(Do::In, 0),
            Some('0') => self.does(Do::Scale, 0),
            Some('1') => self.does(Do::Scale, 100),
            Some('2') => self.does(Do::Scale, 125),
            Some('3') => self.does(Do::Scale, 150),
            Some('T') => {
                // Safety: a window of ours; the timer goes with it.
                unsafe { SetTimer(Some(self.window), 1, 1000, None) };
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(why) = done {
            println!("odd {why}");
        }
    }

    /// How many pictures a second, over the window.
    fn title(&mut self) {
        let last = self.heard.all().into_iter().rev();
        let count =
            last.filter_map(|line| line.strip_prefix("count ")?.split(' ').next()?.parse().ok());
        let now: u32 = count.take(1).next().unwrap_or(0);
        let (since, before) = std::mem::replace(&mut self.counted, (Instant::now(), now));
        let rate = f64::from(now.saturating_sub(before)) / since.elapsed().as_secs_f64();
        self.to_page.say("count");
        let title = HSTRING::from(format!("Game trial: {rate:.0} pictures a second"));
        // Safety: a window of ours, and text that outlives the call.
        let _ = unsafe { SetWindowTextW(self.window, PCWSTR(title.as_ptr())) };
    }
}

fn modifiers() -> i32 {
    // Safety: a plain question.
    let held = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    i32::from(held(VK_MENU.0))
        | i32::from(held(VK_CONTROL.0)) << 1
        | i32::from(held(VK_SHIFT.0)) << 3
}

fn key_words(kind: &str, number: u32, name: &str, code: &str) -> String {
    let line = serde_json::json!({
        "type": kind, "windowsVirtualKeyCode": number, "nativeVirtualKeyCode": number,
        "key": name, "code": code, "modifiers": modifiers(),
    });
    format!("key {line}")
}

/// A key's name and its place, for the few the trial needs. The real thing takes the place from
/// the keyboard's own number for it, on any layout.
fn named(key: u32) -> (String, String) {
    let same = |name: &str| (name.to_owned(), name.to_owned());
    match key {
        8 => same("Backspace"),
        9 => same("Tab"),
        13 => same("Enter"),
        16 => ("Shift".into(), "ShiftLeft".into()),
        17 => ("Control".into(), "ControlLeft".into()),
        32 => (" ".into(), "Space".into()),
        37 => same("ArrowLeft"),
        38 => same("ArrowUp"),
        39 => same("ArrowRight"),
        40 => same("ArrowDown"),
        48..=57 => {
            let digit = char::from(key as u8);
            (digit.to_string(), format!("Digit{digit}"))
        }
        65..=90 => {
            let letter = char::from(key as u8);
            (
                letter.to_ascii_lowercase().to_string(),
                format!("Key{letter}"),
            )
        }
        _ => (String::new(), String::new()),
    }
}

/// The place on the screen, for whoever looks there.
pub fn place_on_screen(window: HWND, full: bool) -> RECT {
    let mut client = RECT::default();
    let mut at = POINT::default();
    // Safety: a window of ours.
    unsafe {
        let _ = GetClientRect(window, &mut client);
        let _ = ClientToScreen(window, &mut at);
    }
    let place = place(client.right, client.bottom, full);
    RECT {
        left: place.left + at.x,
        top: place.top + at.y,
        right: place.right + at.x,
        bottom: place.bottom + at.y,
    }
}
