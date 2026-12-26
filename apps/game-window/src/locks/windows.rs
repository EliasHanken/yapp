//! Windows: WebView2. Most locks are words on the browser's command line, two are in
//! [`settings`], and calls are the page's policy's too (`crate::page`). Written on a Mac:
//! only GitHub's Windows has run it. The app offers no game here until the trial has passed.

#![allow(unsafe_code)] // Calls into Windows; each block says why it is sound.

use std::cell::{Cell, RefCell};
use std::net::SocketAddr;
use std::path::Path;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    LaunchingExternalUriSchemeEventHandler, ProcessFailedEventHandler,
    ScreenCaptureStartingEventHandler,
};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HWND};
use windows::Win32::System::ProcessStatus::{
    GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
    TerminateProcess,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GA_ROOT, GWL_STYLE, GetAncestor, GetWindowLongPtrW, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
    TranslateMessage, WS_CLIPSIBLINGS,
};
#[cfg(feature = "trial")]
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
};
use windows_core::Interface;
use winit::event_loop::EventLoop;
use winit::window::Window;
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
use yapp_web_game::held::fits;
use yapp_web_game::link::inside::{PictureId, Place};
use yapp_web_game::link::{End, StoreId};

use bar::{Bar, Says};

use super::{CLOSING, Posts, TellWindow, keys, patiently, settings};
use crate::hands::Give;
use crate::kept::Folder;
use crate::window::{Event, Limits, Wall};

mod bar;

/// Whether the WebView2 Runtime is here, part of Windows 11 and of most Windows 10, and the
/// walls have `held` in it.
pub fn fits_here(held: &[u32]) -> Result<(), (End, String)> {
    let version = wry::webview_version().map_err(|e| (End::NoWebView, e.to_string()))?;
    held_in(&version, held)
}

fn held_in(version: &str, held: &[u32]) -> Result<(), (End, String)> {
    fits(version, held).map_err(|end| {
        let why = match end {
            End::Untried => "isn't one the walls have held in",
            _ => "is too old",
        };
        (end, format!("WebView2 {version} {why}"))
    })
}

pub fn prepare(_limits: Limits) {}

/// How much memory this computer has.
pub fn memory_here() -> Option<u64> {
    let mut all = PERFORMANCE_INFORMATION::default();
    let length = size_of::<PERFORMANCE_INFORMATION>() as u32;
    // Safety: the structure's true length is passed.
    unsafe { GetPerformanceInfo(&raw mut all, length) }.ok()?;
    Some(all.PhysicalTotal as u64 * all.PageSize as u64)
}

pub fn event_loop(_limits: Limits, _inside: bool) -> EventLoop<Event> {
    EventLoop::with_user_event().build().expect("an event loop")
}

/// The taskbar shows every window by itself.
pub fn in_dock(_shown: bool) {}

/// Whether a game can be inside the app here. It can't yet: nobody has tried how one program's
/// WebView2 would show in another's window.
pub fn fits_inside(_limits: Limits) -> Result<(), String> {
    Err("not on Windows yet".into())
}

/// A game inside the app: there is none.
pub enum Inside {}

impl Inside {
    pub fn enter(
        _locks: &Locks,
        _frame: &Window,
        _place: Place,
        _seen: bool,
        limits: Limits,
    ) -> Result<Inside, String> {
        fits_inside(limits).and(Err("not on Windows yet".into()))
    }

    pub fn leave(self, _frame: &Window) {
        match self {}
    }

    pub fn picture(&self) -> Option<PictureId> {
        match *self {}
    }

    pub fn place(&self, _place: Place) {
        match *self {}
    }

    pub fn shown(&self, _shown: bool) {
        match *self {}
    }

    pub fn keys(&self, _has: bool) {
        match *self {}
    }

    pub fn give(&self, _give: &Give) {
        match *self {}
    }
}

/// What a game keeps: a folder with all that WebView2 needs for this game alone.
pub struct Store {
    pub folder: Folder,
}

impl Store {
    pub fn open(id: StoreId, stores: &Path) -> Result<Store, String> {
        Ok(Store {
            folder: Folder {
                path: stores.join(id.to_string()),
                besides: CACHES,
            },
        })
    }
}

/// What WebView2 makes by itself, and again once it's gone. The folder of an empty page is
/// far over a game's limit with these.
const CACHES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "GrShaderCache",
    "ShaderCache",
    "Crashpad",
    "component_crx_cache",
    "BrowserMetrics",
];

pub fn dress<'a>(
    builder: WebViewBuilder<'a>,
    store: &Store,
    nowhere: Option<SocketAddr>,
    limits: Limits,
) -> Result<WebViewBuilder<'a>, String> {
    // The first two are wry's own, which naming any takes away.
    let mut words =
        vec!["--disable-features=msWebOOUI,msPdfOOUI,WebBluetooth,WebUSB,Serial,WebHID".to_owned()];
    if let Some(nowhere) = nowhere {
        // No use without internet, or to a single page. A voice may be made on a server.
        for feature in ["notifications", "shared-workers", "speech-api"] {
            words.push(format!("--disable-{feature}"));
        }
        words.push(format!("--proxy-server=http://{nowhere}"));
        // Chromium leaves this computer's own addresses out of the proxy unless told not to.
        words.push("--proxy-bypass-list=<-loopback>".to_owned());
        words.push("--disable-quic".to_owned());
        words.push("--dns-prefetch-disable".to_owned());
        // A name alone can carry something out, to whoever runs its domain. None is looked up.
        let nothing = format!("MAP * ~NOTFOUND , EXCLUDE {}", nowhere.ip());
        words.push(format!("--host-resolver-rules=\"{nothing}\""));
        settings::write(&store.folder.path).map_err(|e| format!("no settings: {e}"))?;
    }
    if limits.quiet {
        words.push("--mute-audio".to_owned());
        words.push("--use-fake-device-for-media-stream".to_owned());
    }
    #[cfg(feature = "trial")]
    words.extend(crate::trial::secure());
    // No keys of the browser's (print, find, save), and no menu under the right button.
    let open = !limits.has(Wall::Settings);
    Ok(builder
        .with_additional_browser_args(words.join(" "))
        .with_browser_accelerator_keys(open)
        .with_hotkeys_zoom(open)
        .with_default_context_menus(open))
}

pub struct Locks {
    view: Rc<WebView>,
    tell: TellWindow,
    quiet: bool,
    /// The bar over the page, while there is one.
    bar: RefCell<Option<Bar>>,
    /// The game's window fills the screen.
    fills: Rc<Cell<bool>>,
}

impl Locks {
    /// Puts the locks on, then says [`Event::Locked`]. Nothing may be loaded before that.
    /// No page talks here yet: it has no `yapp`, and web messages stay off.
    pub fn new(
        view: &Rc<WebView>,
        limits: Limits,
        held: &[u32],
        tell: TellWindow,
        _posted: Posts,
    ) -> Result<Self, String> {
        let this = Self {
            view: view.clone(),
            tell: tell.clone(),
            quiet: limits.quiet,
            bar: RefCell::default(),
            fills: Rc::default(),
        };
        // Another one than the one looked at first may run: it brings itself up to date.
        let runs = this.version().map_err(|e| e.to_string())?;
        held_in(&runs, held).map_err(|(_, why)| why)?;
        this.lock(&tell).map_err(|e| e.to_string())?;
        #[cfg(feature = "trial")]
        crate::trial::line(&format!("trial web-view {runs}"));
        tell(Event::Locked);
        Ok(this)
    }

    fn lock(&self, window: &TellWindow) -> windows_core::Result<()> {
        // Without this list nothing would count the game's memory.
        self.list(|_| true)?;
        self.keep_under_the_bar()?;
        let web = self.view.webview();
        let mut token = 0;
        // Safety: COM calls on the thread that made the web view.
        unsafe {
            let settings = web.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            let tell = window.clone();
            web.cast::<ICoreWebView2_18>()?
                .add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(move |_, args| {
                        tell(Event::Refused("other-program", String::new()));
                        args.map_or(Ok(()), |args| args.SetCancel(true))
                    })),
                    &mut token,
                )?;
            let tell = window.clone();
            web.cast::<ICoreWebView2_27>()?.add_ScreenCaptureStarting(
                &ScreenCaptureStartingEventHandler::create(Box::new(move |_, args| {
                    tell(Event::Refused("permission", "screen".into()));
                    args.map_or(Ok(()), |args| args.SetCancel(true))
                })),
                &mut token,
            )?;
            // Ctrl+W closes a window anywhere, and F11 fills the screen with it or not: the page
            // never gets them. Escape always ends that. It's heard here and not from the page,
            // so one that hangs can't keep the screen.
            let tell = window.clone();
            let fills = self.fills.clone();
            self.view.controller().add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let (mut key, mut kind) = (0, COREWEBVIEW2_KEY_EVENT_KIND::default());
                    args.VirtualKey(&mut key)?;
                    args.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                        return Ok(());
                    }
                    let control = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
                    let key = key as u16;
                    let Some(event) = keys::of_the_window(key, control, fills.get()) else {
                        return Ok(());
                    };
                    tell(event);
                    args.SetHandled(true)
                })),
                &mut token,
            )?;
            let tell = window.clone();
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                    tell(Event::PageEnded);
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    /// The page draws nothing where our bar lies. Windows lets a window draw over one that lies
    /// above it in the same frame, unless it's told not to, and wry's isn't told.
    fn keep_under_the_bar(&self) -> windows_core::Result<()> {
        let mut around = HWND::default();
        let clips = WS_CLIPSIBLINGS.0 as isize;
        // Safety: a COM call and a window of ours, on the thread that made both.
        unsafe {
            self.view.controller().ParentWindow(&mut around)?;
            let style = GetWindowLongPtrW(around, GWL_STYLE);
            SetWindowLongPtrW(around, GWL_STYLE, style | clips);
            // The new style counts from here on.
            let nothing_else =
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(around, None, 0, 0, 0, 0, nothing_else)?;
            match GetWindowLongPtrW(around, GWL_STYLE) & clips {
                0 => Err(E_FAIL.into()),
                _ => Ok(()),
            }
        }
    }

    /// The web view that runs, and not only the one that is installed.
    fn version(&self) -> windows_core::Result<String> {
        let mut version = windows_core::PWSTR::null();
        // Safety: a COM call on the thread that made the web view; the text is freed as it's taken.
        unsafe {
            self.view.environment().BrowserVersionString(&mut version)?;
            Ok(webview2_com::take_pwstr(version))
        }
    }

    /// The game's window.
    fn frame(&self) -> windows_core::Result<HWND> {
        let mut inside = HWND::default();
        // Safety: a COM call on the thread that made the web view, and a question about a window.
        unsafe {
            self.view.controller().ParentWindow(&mut inside)?;
            Ok(GetAncestor(inside, GA_ROOT))
        }
    }

    pub fn run(&self, script: &str, then: impl Fn(String) + Send + 'static) {
        // An error here means the view is gone, and then nobody waits for the answer.
        let _ = self.view.evaluate_script_with_callback(script, then);
    }

    /// Whether it makes a sound from here on.
    pub fn mute(&self, silent: bool) {
        // Safety: COM calls on the thread that made the web view.
        let _ = unsafe {
            let web = self.view.webview().cast::<ICoreWebView2_8>();
            web.and_then(|web| web.SetIsMuted(silent))
        };
    }

    pub fn fills_the_screen(&self) -> bool {
        self.fills.get()
    }

    pub fn forget_the_screen(&self) {
        self.fills.set(false);
    }

    /// The window fills the screen from now on, or doesn't any more. Whoever sees it is told
    /// how to leave, as a page that fills the screen can look like anything. Only a person's key
    /// does this: a page's own full screen goes no further than its window.
    pub fn filled(&self, fills: bool) {
        if self.fills.replace(fills) == fills {
            return;
        }
        let asks = self.asks();
        if !asks {
            self.put_up(fills.then_some(Says::FullScreen));
        }
    }

    /// Asks in this window whether to wait for a page that doesn't answer or to close it, or
    /// takes the question away. Then it says how to leave the full screen, as somebody may have
    /// filled it meanwhile.
    pub fn ask_busy(&self, asks: bool) {
        if asks != self.asks() {
            let fills = self.fills.get().then_some(Says::FullScreen);
            self.put_up(if asks { Some(Says::Busy) } else { fills });
        }
    }

    fn asks(&self) -> bool {
        self.bar
            .borrow()
            .as_ref()
            .is_some_and(|bar| bar.says == Says::Busy)
    }

    fn put_up(&self, says: Option<Says>) {
        // The old one goes first, and outside of the borrow: Windows calls back meanwhile.
        drop(self.bar.take());
        let Some(says) = says else { return };
        let bar = self
            .frame()
            .and_then(|frame| Bar::over(frame, says, self.tell.clone(), self.fills.clone()));
        match bar {
            Ok(bar) => *self.bar.borrow_mut() = Some(bar),
            // The app says it too, and the keys that close a window work as always.
            Err(e) => eprintln!("yapp-game: no bar over the page: {e}"),
        }
    }

    /// Gives the keys to the question, if there is one in this window. Whether it has them.
    pub fn keys_to_the_question(&self) -> bool {
        let bar = self.bar.borrow();
        // The trial's window never takes the keys.
        bar.as_ref()
            .is_some_and(|bar| bar.says == Says::Busy && (self.quiet || bar.take_keys()))
    }

    /// The window has another size.
    pub fn resized(&self) {
        if let Some(bar) = self.bar.borrow().as_ref() {
            bar.place();
        }
    }

    /// Whether the question is there and nothing lies over it, for the trial; one of its
    /// buttons, pressed; what F11 does; whether the window has the whole screen; and a script run as if
    /// somebody had just pressed something, without which no page may fill the screen.
    #[cfg(feature = "trial")]
    pub fn asks_busy(&self) -> bool {
        let bar = self.bar.borrow();
        bar.as_ref()
            .is_some_and(|bar| bar.says == Says::Busy && bar.is_seen())
    }

    #[cfg(feature = "trial")]
    pub fn answer(&self, answer: super::Answer) {
        if let Some(bar) = self.bar.borrow().as_ref() {
            bar.press(answer);
        }
    }

    /// What the web view itself says of its settings: some can fail to be set without a word.
    #[cfg(feature = "trial")]
    pub fn settings(&self) -> windows_core::Result<serde_json::Value> {
        // Safety: COM calls on the thread that made the web view, each with a place to write to.
        macro_rules! are {
            ($($name:literal: $of:expr, $asked:ident;)*) => {{
                let mut all = serde_json::Map::new();
                $(let mut on = windows_core::BOOL::default();
                unsafe { $of.$asked(&mut on)? };
                all.insert($name.into(), on.as_bool().into());)*
                Ok(all.into())
            }};
        }
        let settings = unsafe { self.view.webview().Settings()? };
        let controller = self.view.controller();
        are! {
            "scripts": settings, IsScriptEnabled;
            "messages": settings, IsWebMessageEnabled;
            "dialogs": settings, AreDefaultScriptDialogsEnabled;
            "objects": settings, AreHostObjectsAllowed;
            "status": settings, IsStatusBarEnabled;
            "menus": settings, AreDefaultContextMenusEnabled;
            "tools": settings, AreDevToolsEnabled;
            "zoom": settings, IsZoomControlEnabled;
            "keys": settings.cast::<ICoreWebView2Settings3>()?, AreBrowserAcceleratorKeysEnabled;
            "passwords": settings.cast::<ICoreWebView2Settings4>()?, IsPasswordAutosaveEnabled;
            "autofill": settings.cast::<ICoreWebView2Settings4>()?, IsGeneralAutofillEnabled;
            "pinch": settings.cast::<ICoreWebView2Settings5>()?, IsPinchZoomEnabled;
            "swipe": settings.cast::<ICoreWebView2Settings6>()?, IsSwipeNavigationEnabled;
            "dragged by the page": settings.cast::<ICoreWebView2Settings9>()?, IsNonClientRegionSupportEnabled;
            "files dropped": controller.cast::<ICoreWebView2Controller4>()?, AllowExternalDrop;
        }
    }

    #[cfg(feature = "trial")]
    pub fn fill_or_not(&self) {
        (self.tell)(Event::FullScreen(!self.fills.get()));
    }

    #[cfg(feature = "trial")]
    pub fn has_the_screen(&self) -> bool {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let Ok(frame) = self.frame() else {
            return false;
        };
        let mut screen = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut here = RECT::default();
        // Safety: questions about this thread's own window, with places of ours to write to.
        unsafe {
            let on = MonitorFromWindow(frame, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(on, &mut screen);
            let _ = GetWindowRect(frame, &mut here);
        }
        here == screen.rcMonitor
    }

    #[cfg(feature = "trial")]
    pub fn pressed(&self, script: &str) {
        self.evaluate(
            serde_json::json!({ "expression": script, "userGesture": true }),
            || {},
        );
    }

    /// The window is there as it opened: none was ever out of sight, inside the app.
    pub fn show_unasked(&self) {}

    /// Calls back once all the page saved is with the browser. That writes it before it goes:
    /// it isn't ended with this program, but closes by itself, and keeps the folder until then.
    pub fn save(&self, then: impl Fn() + 'static) {
        let expression = format!("(async () => {{{}}})()", super::SAVED);
        self.evaluate(
            serde_json::json!({ "expression": expression, "awaitPromise": true }),
            then,
        );
    }

    fn evaluate(&self, asked: serde_json::Value, then: impl Fn() + 'static) {
        let arrived = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
            then();
            Ok(())
        }));
        // An error here means the page is gone; then the wait ends by itself.
        // Safety: COM calls on the thread that made the web view, with text that outlives them.
        let _ = unsafe {
            self.view.webview().CallDevToolsProtocolMethod(
                windows_core::w!("Runtime.evaluate"),
                &windows_core::HSTRING::from(asked.to_string()),
                &arrived,
            )
        };
    }

    /// The page's own processes.
    pub fn pages(&self) -> Vec<u32> {
        self.list(|kind| kind == COREWEBVIEW2_PROCESS_KIND_RENDERER)
            .unwrap_or_default()
    }

    /// The memory of every process of this window's web view. No other window shares them:
    /// each game has a folder of its own, and so a browser of its own.
    pub fn size(&self) -> u64 {
        let all = self.list(|_| true).unwrap_or_default();
        all.into_iter().filter_map(footprint).sum()
    }

    fn list(
        &self,
        wanted: impl Fn(COREWEBVIEW2_PROCESS_KIND) -> bool,
    ) -> windows_core::Result<Vec<u32>> {
        let mut found = Vec::new();
        // Safety: COM calls on the thread that made the web view.
        unsafe {
            let list = self
                .view
                .environment()
                .cast::<ICoreWebView2Environment8>()?
                .GetProcessInfos()?;
            let mut count = 0;
            list.Count(&mut count)?;
            for at in 0..count {
                let info = list.GetValueAtIndex(at)?;
                let (mut id, mut kind) = (0, COREWEBVIEW2_PROCESS_KIND::default());
                info.ProcessId(&mut id)?;
                info.Kind(&mut kind)?;
                if wanted(kind) {
                    found.push(id as u32);
                }
            }
        }
        Ok(found)
    }

    /// Nothing here counts them; trial/lookups.py watches the network instead.
    #[cfg(feature = "trial")]
    pub fn early_lookups(&self, _: impl Fn(usize) + 'static) {
        crate::trial::line("trial early-lookups unknown");
    }

    /// What the button that closes the window sends.
    #[cfg(feature = "trial")]
    pub fn press_close(&self) {
        let _ = self.frame().and_then(|frame| {
            // Safety: a message to this thread's own window.
            unsafe { PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)) }
        });
    }

    /// Not a press: whether a press would open the browser's menu.
    #[cfg(feature = "trial")]
    pub fn right_click(&self) {
        let mut opens = windows_core::BOOL::default();
        // Safety: COM calls on the thread that made the web view.
        let asked = unsafe {
            let settings = self.view.webview().Settings();
            settings.and_then(|s| s.AreDefaultContextMenusEnabled(&mut opens))
        };
        if asked.is_err() || opens.as_bool() {
            crate::trial::line("trial menu-opened");
        }
    }

    pub fn when_drawn(&self, then: impl Fn() + 'static) {
        // The end of loading stands in for it here.
        then();
    }
}

/// Lets the system's own events go on for a moment.
pub fn turn() {
    let mut message = MSG::default();
    // Safety: messages of this thread's own windows, handled as the main loop does.
    unsafe {
        MsgWaitForMultipleObjects(None, false, super::TURN.as_millis() as u32, QS_ALLINPUT);
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Deletes everything the game with this store kept.
pub fn forget(store: StoreId, stores: &Path, then: impl Fn(Result<(), String>) + Send + 'static) {
    let folder = stores.join(store.to_string());
    // Asked for right after the game closed, its browser may still have files open.
    then(patiently(CLOSING, || {
        match std::fs::remove_dir_all(&folder) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }));
}

/// The memory a process keeps for itself.
pub fn footprint(id: u32) -> Option<u64> {
    let mut sizes = PROCESS_MEMORY_COUNTERS_EX::default();
    let length = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // Safety: the handle is closed again, and the structure's true length is passed.
    unsafe {
        let process = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
            false,
            id,
        )
        .ok()?;
        let read = GetProcessMemoryInfo(
            process,
            (&raw mut sizes).cast::<PROCESS_MEMORY_COUNTERS>(),
            length,
        );
        let _ = CloseHandle(process);
        read.ok()?;
    }
    Some(sizes.PrivateUsage as u64)
}

pub fn end(id: u32) {
    // Safety: a process of this window's own web view; the handle is closed again.
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, id) {
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
        }
    }
}
