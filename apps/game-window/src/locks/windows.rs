//! Windows: WebView2. Most locks are words on the browser's command line, two are in
//! [`settings`], and calls are the page's policy's too (`crate::page`). Written on a Mac:
//! only GitHub's Windows has run it. The app offers no game here until the trial has passed.

#![allow(unsafe_code)] // Calls into Windows; each block says why it is sound.

use std::net::SocketAddr;
use std::path::Path;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    LaunchingExternalUriSchemeEventHandler, ProcessFailedEventHandler,
    ScreenCaptureStartingEventHandler,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::ProcessStatus::{
    GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
    TerminateProcess,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_W};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage,
};
#[cfg(feature = "trial")]
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, PostMessageW, WM_CLOSE},
};
use windows_core::Interface;
use winit::event_loop::EventLoop;
use winit::window::Window;
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
use yapp_web_game::link::inside::{PictureId, Place};
use yapp_web_game::link::{End, StoreId};

use super::{CLOSING, Posts, TellWindow, patiently, settings};
use crate::hands::Give;
use crate::kept::Folder;
use crate::window::{Event, Limits};

/// The first WebView2 the walls were tried on. An older one may not know them all; it brings
/// itself up to date, as a browser does.
const OLDEST_WEBVIEW: u32 = 158;

/// Whether the WebView2 Runtime is here: part of Windows 11, and of most Windows 10.
pub fn fits_here() -> Result<(), (End, String)> {
    let version = wry::webview_version().map_err(|e| (End::NoWebView, e.to_string()))?;
    let first = version.split('.').next().and_then(|n| n.parse().ok());
    match first {
        Some(OLDEST_WEBVIEW..) => Ok(()),
        _ => Err((End::NoWebView, format!("WebView2 {version} is too old"))),
    }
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
    // No keys of the browser's (print, find, save), and no menu under the right button.
    Ok(builder
        .with_additional_browser_args(words.join(" "))
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false))
}

pub struct Locks {
    view: Rc<WebView>,
}

impl Locks {
    /// Puts the locks on, then says [`Event::Locked`]. Nothing may be loaded before that.
    /// No page talks here yet: it has no `yapp`, and web messages stay off.
    pub fn new(
        view: &Rc<WebView>,
        _limits: Limits,
        tell: TellWindow,
        _posted: Posts,
    ) -> Result<Self, String> {
        let this = Self { view: view.clone() };
        this.lock(&tell).map_err(|e| e.to_string())?;
        #[cfg(feature = "trial")]
        this.say_which().map_err(|e| e.to_string())?;
        tell(Event::Locked);
        Ok(this)
    }

    fn lock(&self, window: &TellWindow) -> windows_core::Result<()> {
        // Without this list nothing would count the game's memory.
        self.list(|_| true)?;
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
            // Ctrl+W closes a window anywhere: the page never gets it.
            let tell = window.clone();
            self.view.controller().add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let (mut key, mut kind) = (0, COREWEBVIEW2_KEY_EVENT_KIND::default());
                    args.VirtualKey(&mut key)?;
                    args.KeyEventKind(&mut kind)?;
                    let held = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
                    if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && held
                        && key == u32::from(VK_W.0)
                    {
                        tell(Event::Leave);
                        args.SetHandled(true)?;
                    }
                    Ok(())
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

    /// The web view that runs, and not only the one that is installed.
    #[cfg(feature = "trial")]
    fn say_which(&self) -> windows_core::Result<()> {
        let mut version = windows_core::PWSTR::null();
        // Safety: a COM call on the thread that made the web view; the text is freed as it's taken.
        let version = unsafe {
            self.view.environment().BrowserVersionString(&mut version)?;
            webview2_com::take_pwstr(version)
        };
        crate::trial::line(&format!("trial web-view {version}"));
        Ok(())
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
        false
    }

    pub fn forget_the_screen(&self) {}

    /// The question about a page that doesn't answer isn't asked in this window yet: the app
    /// hears of it, and the keys that close a window work as always.
    pub fn ask_busy(&self, _asks: bool) {}

    pub fn keys_to_the_question(&self) -> bool {
        false
    }

    /// The window is there as it opened: none was ever out of sight, inside the app.
    pub fn show_unasked(&self) {}

    /// Calls back once all the page saved is with the browser. That writes it before it goes:
    /// it isn't ended with this program, but closes by itself, and keeps the folder until then.
    pub fn save(&self, then: impl Fn() + 'static) {
        let expression = format!("(async () => {{{}}})()", super::SAVED);
        let asked = serde_json::json!({ "expression": expression, "awaitPromise": true });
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
        let mut window = HWND::default();
        // Safety: COM calls on the thread that made the web view, and a message to its window.
        let _ = unsafe {
            let asked = self.view.controller().ParentWindow(&mut window);
            asked.and_then(|()| {
                let window = GetAncestor(window, GA_ROOT);
                PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0))
            })
        };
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
