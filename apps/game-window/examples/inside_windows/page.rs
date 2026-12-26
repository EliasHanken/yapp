//! The page's program: WebView2 draws into a visual that is in no window. Windows' own capture
//! makes a picture of that visual each time it changes, and the picture is copied, on the
//! graphics card, to a surface whose handle the app shows. Nothing else of the page leaves.

#![allow(unsafe_code)] // Calls into Windows and WebView2, all on this program's main thread.

use std::cell::RefCell;
use std::io::{BufRead as _, Write as _};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Instant;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
    NavigationCompletedEventHandler, ProcessFailedEventHandler,
};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, ContainerVisual};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::DCompositionCreateSurfaceHandle;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_UNKNOWN};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SWAP_CHAIN_FLAG, IDXGIDevice, IDXGIFactoryMedia, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, IInspectable, Interface as _, PCWSTR, w};

use crate::draw::{Drawing, chain, drawing};
use crate::{nowhere, settings};

type Failure = Box<dyn std::error::Error>;

/// More than any game's picture, and enough to say what a wrong size is.
const LARGEST: u32 = 8192;

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    // The app may be gone. Then the pipe we read ends too.
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

pub fn run() -> Result<(), Failure> {
    // Safety: once, at the start of the thread that does everything below.
    let _queue: DispatcherQueueController = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })?
    };
    let asked = hear_the_app();
    let page = Page::open()?;
    let mut message = MSG::default();
    // Safety: this thread's own messages.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        while let Ok(line) = asked.try_recv() {
            if line == "stop" {
                page.close();
                return Ok(());
            }
            if let Err(why) = page.asked(&line) {
                say(&format!(
                    "odd {}: {why}",
                    line.split(' ').next().unwrap_or("")
                ));
            }
        }
    }
    Ok(())
}

/// Lines from the app, each with a message that wakes the main thread.
fn hear_the_app() -> mpsc::Receiver<String> {
    let (to, from) = mpsc::channel();
    // Safety: a plain question, and messages without a pointer to a thread of ours.
    let main = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || {
        let lines = std::io::stdin().lock().lines();
        for line in lines.map_while(Result::ok).chain(["stop".to_owned()]) {
            if to.send(line).is_err() {
                return;
            }
            let _ = unsafe { PostThreadMessageW(main, WM_APP, WPARAM(0), LPARAM(0)) };
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
        std::process::exit(0);
    });
    from
}

/// The picture on its way from the page to the app.
struct Picture {
    drawing: Drawing,
    winrt: IDirect3DDevice,
    chain: IDXGISwapChain1,
    size: SizeInt32,
    frames: u32,
    /// How long this program worked on them, in all.
    worked: std::time::Duration,
}

struct Page {
    /// WebView2 wants a window. This one never shows.
    hidden: HWND,
    /// The game's own window, for when it's out.
    frame: HWND,
    web: ICoreWebView2,
    control: ICoreWebView2Controller,
    pointer: ICoreWebView2CompositionController,
    compositor: Compositor,
    /// Holds what the page draws. It's captured, and stands in `own` when the game is out.
    root: ContainerVisual,
    own: RefCell<Option<DesktopWindowTarget>>,
    picture: Rc<RefCell<Picture>>,
    capture: RefCell<Capture>,
}

struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}

thread_local! {
    /// What the game's own window hands the mouse and the keys to.
    static HANDS: RefCell<Option<(ICoreWebView2CompositionController, ICoreWebView2Controller)>> =
        const { RefCell::new(None) };
}

impl Page {
    fn open() -> Result<Page, Failure> {
        let hidden = window_of_ours()?;
        let frame = window_of_ours()?;
        let environment = environment()?;
        let mut version = windows_core::PWSTR::null();
        // Safety: COM calls on this thread; the text is copied before anything else.
        unsafe { environment.BrowserVersionString(&mut version)? };
        say(&format!("webview {}", webview2_com::take_pwstr(version)));
        let pointer = controller(&environment, hidden)?;
        let control: ICoreWebView2Controller = pointer.cast()?;

        let compositor = Compositor::new()?;
        let root = compositor.CreateContainerVisual()?;
        let inner = compositor.CreateContainerVisual()?;
        let mut whole = inner.RelativeSizeAdjustment()?;
        (whole.X, whole.Y) = (1.0, 1.0);
        inner.SetRelativeSizeAdjustment(whole)?;
        root.Children()?.InsertAtTop(&inner)?;
        let size = SizeInt32 {
            Width: 720,
            Height: 480,
        };
        let mut room = root.Size()?;
        (room.X, room.Y) = (size.Width as f32, size.Height as f32);
        root.SetSize(room)?;

        // Safety: COM calls on this thread, with values that outlive them.
        let web = unsafe {
            pointer.SetRootVisualTarget(&inner)?;
            let three = control.cast::<ICoreWebView2Controller3>()?;
            three.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            three.SetShouldDetectMonitorScaleChanges(false)?;
            three.SetRasterizationScale(1.0)?;
            control.SetBounds(RECT {
                left: 0,
                top: 0,
                right: size.Width,
                bottom: size.Height,
            })?;
            control.SetIsVisible(true)?;
            let web = control.CoreWebView2()?;
            let settings = web.Settings()?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            let mut token = 0;
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(|_, _| {
                    say("loaded");
                    Ok(())
                })),
                &mut token,
            )?;
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(|_, _| {
                    say("page-ended");
                    Ok(())
                })),
                &mut token,
            )?;
            web
        };
        // The keys never come to this program: the page is told that it has them.
        protocol(
            &web,
            "Emulation.setFocusEmulationEnabled",
            &serde_json::json!({ "enabled": true }),
        )?;
        let (picture, handle) = Picture::new(size)?;
        let picture = Rc::new(RefCell::new(picture));
        let capture = RefCell::new(capture(&root, &picture)?);
        // Safety: the text outlives the call.
        unsafe { web.NavigateToString(&HSTRING::from(include_str!("page.html")))? };
        say(&format!("surface {}", handle.0 as usize));
        HANDS.with(|hands| *hands.borrow_mut() = Some((pointer.clone(), control.clone())));
        Ok(Page {
            hidden,
            frame,
            web,
            control,
            pointer,
            compositor,
            root,
            own: RefCell::default(),
            picture,
            capture,
        })
    }

    fn close(&self) {
        // Safety: the last call to it.
        let _ = unsafe { self.control.Close() };
    }

    fn asked(&self, line: &str) -> Result<(), Failure> {
        let mut words = line.splitn(2, ' ');
        let (word, rest) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        let number = |at: usize| -> Result<i32, Failure> {
            let word = rest.split(' ').nth(at).ok_or("too short")?;
            Ok(word.parse()?)
        };
        match word {
            // Pixels, and how many of them in a hundred points.
            "place" => self.place(number(0)?, number(1)?, f64::from(number(2)?) / 100.0),
            "mouse" => self.mouse([number(0)?, number(1)?, number(2)?, number(3)?, number(4)?]),
            "key" => protocol(
                &self.web,
                "Input.dispatchKeyEvent",
                &serde_json::from_str(rest)?,
            ),
            "shown" => {
                // Safety: a COM call on this thread.
                unsafe { self.control.SetIsVisible(number(0)? != 0)? };
                Ok(())
            }
            // 1: in the window WebView2 was made with, as the first trial had it.
            "out" => self.out(number(0)? != 0),
            "in" => self.back(number(0)? != 0),
            "again" => self.capture_again(),
            "state" => self.state(),
            "count" => {
                let picture = self.picture.borrow();
                let worked = picture.worked.as_micros();
                say(&format!("count {} {worked}", picture.frames));
                Ok(())
            }
            _ => Err("unknown".into()),
        }
    }

    fn place(&self, width: i32, height: i32, scale: f64) -> Result<(), Failure> {
        let largest = 1..=LARGEST as i32;
        if !largest.contains(&width) || !largest.contains(&height) || !(0.5..=4.0).contains(&scale)
        {
            return Err("no such place".into());
        }
        let size = SizeInt32 {
            Width: width,
            Height: height,
        };
        let mut room = self.root.Size()?;
        (room.X, room.Y) = (width as f32, height as f32);
        self.root.SetSize(room)?;
        let mut picture = self.picture.borrow_mut();
        // Safety: COM calls on this thread. Nobody holds a picture of the chain between frames.
        unsafe {
            let three = self.control.cast::<ICoreWebView2Controller3>()?;
            three.SetRasterizationScale(scale)?;
            self.control.SetBounds(RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            })?;
            picture.chain.ResizeBuffers(
                0,
                width as u32,
                height as u32,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        picture.size = size;
        self.capture.borrow().pool.Recreate(
            &picture.winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        Ok(())
    }

    /// WebView2's numbers for what the mouse does are Windows' own.
    fn mouse(&self, [kind, keys, data, x, y]: [i32; 5]) -> Result<(), Failure> {
        // Safety: a COM call on this thread.
        unsafe {
            self.pointer.SendMouseInput(
                COREWEBVIEW2_MOUSE_EVENT_KIND(kind),
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys),
                data as u32,
                POINT { x, y },
            )?;
        }
        Ok(())
    }

    /// The same page, in a window of this program's own.
    fn out(&self, same: bool) -> Result<(), Failure> {
        let size = self.picture.borrow().size;
        let window = if same { self.hidden } else { self.frame };
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: size.Width,
            bottom: size.Height,
        };
        let mut at = POINT::default();
        // Safety: this program's own windows, on their own thread.
        unsafe {
            AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0))?;
            let target = self
                .compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(window, false)?;
            target.SetRoot(&self.root)?;
            *self.own.borrow_mut() = Some(target);
            self.control.SetParentWindow(window)?;
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                60,
                40,
                frame.right - frame.left,
                frame.bottom - frame.top,
                SWP_SHOWWINDOW,
            )?;
            let _ = ClientToScreen(window, &mut at);
        }
        say(&format!("own {} {}", at.x, at.y));
        Ok(())
    }

    /// Out of its window again. The visual is let go of before its window goes.
    fn back(&self, same: bool) -> Result<(), Failure> {
        let target = self.own.take();
        if !same && let Some(target) = &target {
            target.SetRoot(None)?;
        }
        drop(target);
        let window = if same { self.hidden } else { self.frame };
        // Safety: this program's own windows, and a COM call on this thread.
        unsafe {
            self.control.SetParentWindow(self.hidden)?;
            let _ = ShowWindow(window, SW_HIDE);
        }
        Ok(())
    }

    fn capture_again(&self) -> Result<(), Failure> {
        let mut now = self.capture.borrow_mut();
        now.session.Close()?;
        now.pool.Close()?;
        *now = capture(&self.root, &self.picture)?;
        Ok(())
    }

    /// What the page itself believes, and what WebView2 was told.
    fn state(&self) -> Result<(), Failure> {
        let (mut scale, mut visible) = (0.0, windows_core::BOOL(0));
        let answered = ExecuteScriptCompletedHandler::create(Box::new(|_, answer| {
            say(&format!("state {answer}"));
            Ok(())
        }));
        // Safety: COM calls on this thread, with places of ours to write to.
        unsafe {
            let three = self.control.cast::<ICoreWebView2Controller3>()?;
            three.RasterizationScale(&mut scale)?;
            self.control.IsVisible(&mut visible)?;
            say(&format!(
                "told scale {scale}, visible {}",
                visible.as_bool()
            ));
            self.web
                .ExecuteScript(windows_core::w!("state()"), &answered)?;
        }
        Ok(())
    }
}

/// The way the attack run talks to the page already. Documented, and the only one there is for
/// keys: WebView2 takes a pointer from another program's window, but no key.
fn protocol(web: &ICoreWebView2, name: &str, words: &serde_json::Value) -> Result<(), Failure> {
    let answered = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|done, _| {
        if let Err(why) = done {
            say(&format!("odd protocol: {why}"));
        }
        Ok(())
    }));
    // Safety: a COM call on this thread, with text that outlives it.
    unsafe {
        web.CallDevToolsProtocolMethod(
            &HSTRING::from(name),
            &HSTRING::from(words.to_string()),
            &answered,
        )?;
    }
    Ok(())
}

impl Picture {
    fn new(size: SizeInt32) -> Result<(Picture, HANDLE), Failure> {
        /// COMPOSITIONOBJECT_ALL_ACCESS, which the crate has no name for.
        const ALL_ACCESS: u32 = 3;
        let drawing = drawing()?;
        // Safety: plain makers. The handle stays open for as long as the program lives.
        unsafe {
            let handle = DCompositionCreateSurfaceHandle(ALL_ACCESS, None)?;
            let media: IDXGIFactoryMedia = drawing.adapter.GetParent()?;
            let chain = media.CreateSwapChainForCompositionSurfaceHandle(
                &drawing.device,
                Some(handle),
                &chain(
                    size.Width as u32,
                    size.Height as u32,
                    DXGI_ALPHA_MODE_IGNORE,
                ),
                None,
            )?;
            let dxgi: IDXGIDevice = drawing.device.cast()?;
            let picture = Picture {
                winrt: CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?,
                drawing,
                chain,
                size,
                frames: 0,
                worked: std::time::Duration::ZERO,
            };
            Ok((picture, handle))
        }
    }

    /// Hands on the newest picture there is.
    fn hand_on(&mut self, pool: &Direct3D11CaptureFramePool) -> windows_core::Result<()> {
        let began = Instant::now();
        let mut newest = None;
        while let Ok(frame) = pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(()) };
        let size = frame.ContentSize()?;
        if (size.Width, size.Height) != (self.size.Width, self.size.Height) {
            return Ok(()); // From before the place changed.
        }
        let taken = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?;
        let part = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: size.Width as u32,
            bottom: size.Height as u32,
            back: 1,
        };
        // Safety: both pictures are this device's and at least as large as the part.
        unsafe {
            let from: ID3D11Texture2D = taken.GetInterface()?;
            let to: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            self.drawing
                .context
                .CopySubresourceRegion(&to, 0, 0, 0, 0, &from, 0, Some(&part));
            self.chain.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        self.frames += 1;
        self.worked += began.elapsed();
        Ok(())
    }
}

/// Windows wants callbacks that could move to another thread. A pool made with `Create` calls
/// back on the thread that made it.
struct Here(Rc<RefCell<Picture>>);
// Safety: made, called and dropped on the main thread only, as above.
unsafe impl Send for Here {}

impl Here {
    fn hand_on(&self, pool: Option<&Direct3D11CaptureFramePool>) {
        let Some(pool) = pool else { return };
        // Busy only while its size changes, and then this frame is the old one.
        if let Ok(mut picture) = self.0.try_borrow_mut()
            && let Err(why) = picture.hand_on(pool)
        {
            say(&format!("odd frame: {why}"));
        }
    }
}

fn capture(root: &ContainerVisual, picture: &Rc<RefCell<Picture>>) -> Result<Capture, Failure> {
    let (winrt, size) = {
        let picture = picture.borrow();
        (picture.winrt.clone(), picture.size)
    };
    let item = GraphicsCaptureItem::CreateFromVisual(root)?;
    let pool = Direct3D11CaptureFramePool::Create(
        &winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )?;
    let here = Here(picture.clone());
    pool.FrameArrived(
        &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            here.hand_on(pool.as_ref());
            Ok(())
        }),
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    // Not on every Windows. The first two are about a window's picture anyway.
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);
    // Else it's 60 a second at most, on a faster screen too.
    let faster = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000 });
    say(&format!("faster-than-60 {}", faster.is_ok()));
    session.StartCapture()?;
    Ok(Capture { pool, session })
}

/// What the browser of this page's program keeps, for as long as it runs.
pub fn folder(program: u32) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("yapp-inside-trial-{program}"))
}

fn environment() -> Result<ICoreWebView2Environment, Failure> {
    let folder = folder(std::process::id());
    settings::write(&folder)?;
    let options = CoreWebView2EnvironmentOptions::default();
    // Safety: before anything reads them.
    unsafe {
        options.set_additional_browser_arguments(settings::words(Some(nowhere::open()?), true));
    }
    let options = ICoreWebView2EnvironmentOptions::from(options);
    let (to, made) = mpsc::channel();
    let folder = HSTRING::from(folder.as_path());
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |done, environment| {
            done?;
            let _ = to.send(environment);
            Ok(())
        }),
    )
    .map_err(|e| format!("no WebView2: {e:?}"))?;
    Ok(made.recv()?.ok_or("no WebView2")?)
}

fn controller(
    environment: &ICoreWebView2Environment,
    window: HWND,
) -> Result<ICoreWebView2CompositionController, Failure> {
    let environment: ICoreWebView2Environment3 = environment.cast()?;
    let (to, made) = mpsc::channel();
    CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            environment
                .CreateCoreWebView2CompositionController(window, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |done, controller| {
            done?;
            let _ = to.send(controller);
            Ok(())
        }),
    )
    .map_err(|e| format!("no page: {e:?}"))?;
    Ok(made.recv()?.ok_or("no page")?)
}

/// A window that doesn't show yet.
fn window_of_ours() -> windows_core::Result<HWND> {
    unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match message {
            WM_MOUSEFIRST..=WM_MOUSELAST | WM_SETFOCUS => {
                // Out of the way first: WebView2 may call back in here.
                let hands = HANDS.with(|hands| hands.try_borrow().ok()?.clone());
                if let Some((pointer, control)) = hands {
                    hand_on(window, &pointer, &control, message, w, l);
                }
                if message != WM_SETFOCUS {
                    return LRESULT(0);
                }
            }
            WM_CLOSE => return LRESULT(0),
            _ => {}
        }
        // Safety: what Windows gave, handed on.
        unsafe { DefWindowProcW(window, message, w, l) }
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(hears),
        lpszClassName: w!("YappInsideTrialPage"),
        // Safety: this program itself.
        hInstance: unsafe { GetModuleHandleW(None)? }.into(),
        ..Default::default()
    };
    // Safety: the class lives as long as the program. The second time it's there already.
    unsafe {
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            class.lpszClassName,
            w!("The game's own window"),
            WS_OVERLAPPEDWINDOW,
            -32_000,
            -32_000,
            100,
            100,
            None,
            None,
            Some(class.hInstance),
            None,
        )
    }
}

/// In its own window the page has Windows' keys by itself. The mouse is still handed to it.
fn hand_on(
    window: HWND,
    pointer: &ICoreWebView2CompositionController,
    control: &ICoreWebView2Controller,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) {
    let mut at = POINT {
        x: i32::from(l.0 as i16),
        y: i32::from((l.0 >> 16) as i16),
    };
    let wheel = matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
    let turned = if wheel { (w.0 >> 16) as u16 } else { 0 };
    // Safety: a window of ours, and COM calls on this thread.
    let done = unsafe {
        if wheel {
            let _ = ScreenToClient(window, &mut at);
        }
        match message {
            WM_SETFOCUS => control.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC),
            _ => pointer.SendMouseInput(
                COREWEBVIEW2_MOUSE_EVENT_KIND(message as i32),
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((w.0 & 0xffff) as i32),
                i32::from(turned as i16) as u32,
                at,
            ),
        }
    };
    if let Err(why) = done {
        say(&format!("odd own {message:#x}: {why}"));
    }
}
