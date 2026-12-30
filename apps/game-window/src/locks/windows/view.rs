//! WebView2, made and held by us. A page asks its browser for much; this decides all that the
//! browser asks its program about, and answers with the package's files.
//!
//! Every wall that is a call is put up or the game doesn't open: one this web view doesn't have is
//! an error, and the settings are read back. **That can't be said of the words on the browser's
//! command line and the two entries in its settings files** (`words`, `locks/settings.rs`): one it
//! doesn't know any more is ignored without a word. Only the trial shows that they still hold, in
//! each version of the web view before games are played in it.
//!
//! Where a wall is asked about something, it says no first and only then looks what it was, so an
//! error on the way is a no as well.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;

use http::Response;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DownloadStartingEventHandler, ExecuteScriptWithResultCompletedHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    WebMessageReceivedEventHandler, WebResourceRequestedEventHandler, take_pwstr, wait_with_pump,
};
use windows::Win32::Foundation::{
    E_FAIL, E_POINTER, E_UNEXPECTED, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Globalization::{
    GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};
use winit::dpi::PhysicalSize;
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use yapp_web_game::link::talk::{LONGEST_SAID, Refused};

use crate::locks::{Opening, Posts};
use crate::window::{Event, Limits, Wall};
use crate::{page, talk};

/// The package's files, for whoever in the page asks for them.
const OURS: PCWSTR = w!("http://game.play/*");
/// Those, and whatever else a page can ask for.
const ALL: PCWSTR = w!("*");

pub struct View {
    environment: ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    web: ICoreWebView2,
    around: Around,
}

/// The web view that is installed here, or why there is none.
pub fn installed() -> windows_core::Result<String> {
    // Safety: the call writes a text of its own, and `text` frees it.
    text(|to| unsafe { GetAvailableCoreWebView2BrowserVersionString(None, to) })
}

impl View {
    /// The web view with these words on its browser's command line, in the game's window.
    pub fn open(opening: &Opening) -> Result<View, String> {
        let words = super::words(opening)?;
        let RawWindowHandle::Win32(frame) = opening
            .window
            .window_handle()
            .map_err(|e| e.to_string())?
            .as_raw()
        else {
            return Err("a window that isn't Windows' own".into());
        };
        let view = Self::made(
            HWND(frame.hwnd.get() as *mut _),
            words,
            &opening.store.folder.path,
        );
        let view = view.map_err(|e| e.to_string())?;
        view.lock(opening).map_err(|e| e.to_string())?;
        if opening.focused {
            view.focus();
        }
        Ok(view)
    }

    fn made(frame: HWND, words: String, folder: &Path) -> webview2_com::Result<View> {
        // Safety: this thread has a message loop and keeps to it. It may have been made ready
        // before, and that is no error.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let environment = environment(words, folder)?;
        let around = Around::over(frame)?;
        let controller = controller(&environment, around.0)?;
        // Safety: COM calls on the thread that made it.
        let web = unsafe {
            controller.SetIsVisible(true)?;
            controller.CoreWebView2()?
        };
        Ok(View {
            environment,
            controller,
            web,
            around,
        })
    }

    pub fn webview(&self) -> &ICoreWebView2 {
        &self.web
    }

    pub fn environment(&self) -> &ICoreWebView2Environment {
        &self.environment
    }

    pub fn controller(&self) -> &ICoreWebView2Controller {
        &self.controller
    }

    pub fn load(&self) -> Result<(), String> {
        // Safety: a COM call on this thread, with text that outlives it.
        unsafe { self.web.Navigate(&HSTRING::from(page::START)) }.map_err(|e| e.to_string())
    }

    /// Runs a script in the page and hands back what it came to, as JSON; nothing if it failed.
    pub fn run(&self, script: &str, then: impl Fn(String) + 'static) {
        let done =
            ExecuteScriptWithResultCompletedHandler::create(Box::new(move |error, result| {
                let Some(result) = result else {
                    // Whoever asked waits for an answer, and this is one.
                    then(String::new());
                    return error;
                };
                let mut worked = BOOL::default();
                // Safety: COM calls on the thread that made the web view.
                let _ = unsafe { result.Succeeded(&mut worked) };
                let said = text(|to| unsafe { result.ResultAsJson(to) });
                then(match worked.as_bool() {
                    true => said.unwrap_or_default(),
                    false => String::new(),
                });
                Ok(())
            }));
        // An error here means the view is gone, and then nobody waits for the answer.
        // Safety: a COM call on this thread, with text that outlives it.
        let _ = unsafe {
            let web = self.web.cast::<ICoreWebView2_21>();
            web.and_then(|web| web.ExecuteScriptWithResult(&HSTRING::from(script), &done))
        };
    }

    // These only fail for a view that is already gone, or a window that is as small as can be.

    pub fn focus(&self) {
        // Safety: a COM call on the thread that made it.
        let _ = unsafe {
            self.controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
        };
    }

    pub fn hide(&self) {
        // Safety: this thread's own window and web view.
        unsafe {
            let _ = ShowWindow(self.around.0, SW_HIDE);
            let _ = self.controller.SetIsVisible(false);
        }
    }

    /// As large as its window, whose inside has this size.
    pub fn fill(&self, size: PhysicalSize<u32>, _scale: f64) {
        let (width, height) = (size.width as i32, size.height as i32);
        let all = RECT {
            right: width,
            bottom: height,
            ..RECT::default()
        };
        // Safety: this thread's own window and web view.
        unsafe {
            let _ = self.controller.SetBounds(all);
            // Where it lies stays: our bar may be above it.
            let how = SWP_NOACTIVATE | SWP_NOZORDER;
            let _ = SetWindowPos(self.around.0, None, 0, 0, width, height, how);
        }
    }

    fn lock(&self, opening: &Opening) -> windows_core::Result<()> {
        self.settle(opening.limits)?;
        self.keep_here(opening)?;
        self.refuse_windows(opening)?;
        self.refuse_downloads(opening)?;
        self.refuse_permissions(opening)?;
        self.answer(opening)?;
        let loaded = opening.to_loop.clone();
        let handler = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
            let _ = loaded.send_event(Event::Loaded);
            Ok(())
        }));
        // Safety: a COM call on the thread that made it.
        unsafe { self.web.add_NavigationCompleted(&handler, &mut 0) }
    }

    /// Nothing of the browser's own round the page. `window.close()` isn't among it: nobody
    /// hears it, so nothing happens.
    fn settle(&self, limits: Limits) -> windows_core::Result<()> {
        let open = !limits.has(Wall::Settings);
        // Safety: COM calls on the thread that made it.
        unsafe {
            let all = self.web.Settings()?;
            all.SetIsScriptEnabled(true)?;
            // What a page says through `yapp` comes this way (`Self::hear`), and nothing goes back
            // by it.
            all.SetIsWebMessageEnabled(true)?;
            all.SetAreHostObjectsAllowed(false)?;
            all.SetAreDefaultScriptDialogsEnabled(false)?;
            all.SetIsStatusBarEnabled(open)?;
            // No keys of the browser's (print, find, save), and no menu under the right button.
            all.SetAreDefaultContextMenusEnabled(open)?;
            all.SetAreDevToolsEnabled(open)?;
            all.SetIsZoomControlEnabled(open)?;
            all.cast::<ICoreWebView2Settings3>()?
                .SetAreBrowserAcceleratorKeysEnabled(open)?;
            let forms = all.cast::<ICoreWebView2Settings4>()?;
            forms.SetIsPasswordAutosaveEnabled(false)?;
            forms.SetIsGeneralAutofillEnabled(false)?;
            all.cast::<ICoreWebView2Settings5>()?
                .SetIsPinchZoomEnabled(false)?;
            all.cast::<ICoreWebView2Settings6>()?
                .SetIsSwipeNavigationEnabled(false)?;
            // No part of a page drags the window.
            all.cast::<ICoreWebView2Settings9>()?
                .SetIsNonClientRegionSupportEnabled(false)?;
            // It gets no file by its picker, and none that is dropped on it.
            self.controller
                .cast::<ICoreWebView2Controller4>()?
                .SetAllowExternalDrop(false)
        }
    }

    /// Puts `yapp` into the page before any script of the page's, and hands what it posts to
    /// `posted`. A page can post anything here, as often as it likes: only text from the page
    /// itself is taken. What a frame posts goes to the frame's own listeners, and there are none.
    pub fn hear(&self, posted: Posts) -> Result<(), String> {
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            let args = args.ok_or(E_POINTER)?;
            // Safety: a COM call on the thread that made the web view.
            let from = text(|to| unsafe { args.Source(to) }).unwrap_or_default();
            posted(match page::ours(&from) {
                Some(_) => said(&args),
                None => Err(Refused::Unknown),
            });
            Ok(())
        }));
        let (tell, told) = mpsc::channel();
        let there = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
            move |error, _| tell.send(error).map_err(|_| E_UNEXPECTED.into()),
        ));
        // Safety: COM calls on the thread that made it, with text that outlives them.
        unsafe {
            self.web
                .add_WebMessageReceived(&handler, &mut 0)
                .map_err(|e| e.to_string())?;
            self.web
                .AddScriptToExecuteOnDocumentCreated(&HSTRING::from(talk::SCRIPT), &there)
                .map_err(|e| e.to_string())?;
        }
        // A page that loads before it's there would have no `yapp`.
        let there = wait_with_pump(told).map_err(|e| e.to_string())?;
        there.map_err(|e| e.to_string())
    }

    /// The page goes nowhere else, and neither does a frame in it. This is about what is shown:
    /// the request for it may have begun before we're asked. That one goes nowhere by [`Self::answer`]
    /// and the walls behind it.
    fn keep_here(&self, opening: &Opening) -> windows_core::Result<()> {
        if !opening.limits.has(Wall::Leaving) {
            return Ok(());
        }
        let ask = |whole: bool| {
            let refuse = refuse(opening, "leaving");
            NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let args = args.ok_or(E_POINTER)?;
                // Safety: COM calls on the thread that made the web view.
                unsafe {
                    args.SetCancel(true)?;
                    let to = text(|to| args.Uri(to)).inspect_err(|_| refuse(String::new()))?;
                    if page::may_go(&to, whole).is_ok() {
                        return args.SetCancel(false);
                    }
                    refuse(to);
                }
                Ok(())
            }))
        };
        // Safety: COM calls on the thread that made it.
        unsafe {
            self.web.add_NavigationStarting(&ask(true), &mut 0)?;
            self.web.add_FrameNavigationStarting(&ask(false), &mut 0)
        }
    }

    fn refuse_windows(&self, opening: &Opening) -> windows_core::Result<()> {
        if !opening.limits.has(Wall::NewWindow) {
            return Ok(());
        }
        let refuse = refuse(opening, "new-window");
        let handler = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            let args = args.ok_or(E_POINTER)?;
            // Safety: COM calls on the thread that made the web view. Handled, and given no
            // window, is none.
            unsafe { args.SetHandled(true)? };
            refuse(text(|to| unsafe { args.Uri(to) }).unwrap_or_default());
            Ok(())
        }));
        // Safety: a COM call on the thread that made it.
        unsafe { self.web.add_NewWindowRequested(&handler, &mut 0) }
    }

    fn refuse_downloads(&self, opening: &Opening) -> windows_core::Result<()> {
        if !opening.limits.has(Wall::Download) {
            return Ok(());
        }
        let refuse = refuse(opening, "download");
        let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
            let args = args.ok_or(E_POINTER)?;
            // Safety: COM calls on the thread that made the web view. The browser shows nothing of
            // it either.
            unsafe {
                args.SetCancel(true)?;
                args.SetHandled(true)?;
            }
            refuse(String::new());
            Ok(())
        }));
        // Safety: a COM call on the thread that made it.
        unsafe {
            self.web
                .cast::<ICoreWebView2_4>()?
                .add_DownloadStarting(&handler, &mut 0)
        }
    }

    /// No to everything a person would be asked about.
    fn refuse_permissions(&self, opening: &Opening) -> windows_core::Result<()> {
        if !opening.limits.has(Wall::Permission) {
            return Ok(());
        }
        let refuse = refuse(opening, "permission");
        let handler = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let args = args.ok_or(E_POINTER)?;
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            // Safety: COM calls on the thread that made the web view.
            unsafe {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                let _ = args.PermissionKind(&mut kind);
            }
            refuse(kind.0.to_string());
            Ok(())
        }));
        // Safety: a COM call on the thread that made it.
        unsafe { self.web.add_PermissionRequested(&handler, &mut 0) }
    }

    /// The package's files at the page's address, for the page, its frames and its workers. All
    /// else they ask for gets an empty no from us, and with an answer there the browser doesn't
    /// ask for it. It isn't asked about sockets, calls and connections made ahead: those are up
    /// to the walls behind this one.
    fn answer(&self, opening: &Opening) -> windows_core::Result<()> {
        let package = opening.package.clone();
        let policy = opening.limits.has(Wall::Policy);
        let refuse = refuse(opening, "elsewhere");
        let environment = self.environment.clone();
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let args = args.ok_or(E_POINTER)?;
            let no = in_its_words(&environment, &page::no_answer())?;
            // Safety: COM calls on the thread that made the web view.
            let asked = unsafe {
                args.SetResponse(&no)?;
                let request = args.Request()?;
                text(|to| request.Uri(to))?
            };
            let Some(asked) = page::ours(&asked) else {
                refuse(asked);
                return Ok(());
            };
            let answer = page::answer(&package, &asked, policy);
            #[cfg(feature = "trial")]
            let answer = crate::trial::sent_on(&asked).unwrap_or(answer);
            let answer = in_its_words(&environment, &answer)?;
            // Safety: as above.
            unsafe { args.SetResponse(&answer) }
        }));
        let whose = match opening.limits.has(Wall::Elsewhere) {
            true => ALL,
            false => OURS,
        };
        // Safety: COM calls on the thread that made it.
        unsafe {
            self.web
                .cast::<ICoreWebView2_22>()?
                .AddWebResourceRequestedFilterWithRequestSourceKinds(
                    whose,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?;
            self.web.add_WebResourceRequested(&handler, &mut 0)
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // Safety: a COM call on the thread that made it. Its browser ends, once all is written.
        let _ = unsafe { self.controller.Close() };
    }
}

/// Tells the window that the page didn't get something: what, and a detail.
fn refuse(opening: &Opening, what: &'static str) -> Rc<dyn Fn(String)> {
    let to_loop = opening.to_loop.clone();
    Rc::new(move |detail| drop(to_loop.send_event(Event::Refused(what, detail))))
}

/// The text a call writes, which is ours to free then.
fn text(
    asked: impl FnOnce(*mut PWSTR) -> windows_core::Result<()>,
) -> windows_core::Result<String> {
    let mut text = PWSTR::null();
    asked(&mut text)?;
    Ok(take_pwstr(text))
}

/// What a page posted, if it's text and short enough to be a word of ours. WebView2 copies all of
/// it before its length can be seen; of a longer one we make no text of our own. A page's string can hold half a character, which no text of ours can.
fn said(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Result<String, Refused> {
    let mut text = PWSTR::null();
    // Safety: a COM call on the thread that made the web view. The text it writes ends in a zero,
    // is read before it's freed, and is freed once.
    unsafe {
        // Anything but text is an error.
        args.TryGetWebMessageAsString(&mut text)
            .map_err(|_| Refused::Unknown)?;
        if text.is_null() {
            return Err(Refused::Unknown);
        }
        let signs = text.as_wide();
        // Counted in the page's own signs, of which no text has more than it has bytes.
        let said = match signs.len() > LONGEST_SAID {
            true => Err(Refused::TooLong),
            false => String::from_utf16(signs).map_err(|_| Refused::Unknown),
        };
        CoTaskMemFree(Some(text.as_ptr().cast()));
        said
    }
}

fn environment(words: String, folder: &Path) -> webview2_com::Result<ICoreWebView2Environment> {
    let options = CoreWebView2EnvironmentOptions::default();
    // Safety: plain values, set before anybody else has the options.
    unsafe {
        options.set_additional_browser_arguments(words);
        options.set_are_browser_extensions_enabled(false);
        options.set_language(language());
        // What is left of a page that crashed is to stay in the game's folder. Not tried.
        options.set_is_custom_crash_reporting_enabled(true);
    }
    let (tell, told) = mpsc::channel();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |error, environment| {
            let made = error.and_then(|()| environment.ok_or_else(|| E_POINTER.into()));
            tell.send(made).map_err(|_| E_UNEXPECTED.into())
        },
    ));
    let options = ICoreWebView2EnvironmentOptions::from(options);
    // Safety: a COM call on this thread, with texts that outlive it.
    unsafe {
        let folder = HSTRING::from(folder);
        CreateCoreWebView2EnvironmentWithOptions(None, &folder, &options, &handler)?;
    }
    Ok(wait_with_pump(told)??)
}

fn controller(
    environment: &ICoreWebView2Environment,
    window: HWND,
) -> webview2_com::Result<ICoreWebView2Controller> {
    let (tell, told) = mpsc::channel();
    let handler =
        CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |error, controller| {
            let made = error.and_then(|()| controller.ok_or_else(|| E_POINTER.into()));
            tell.send(made).map_err(|_| E_UNEXPECTED.into())
        }));
    // Safety: COM calls on this thread, into a window of its own.
    unsafe {
        let environment = environment.cast::<ICoreWebView2Environment10>()?;
        let options = environment.CreateCoreWebView2ControllerOptions()?;
        // What a game saves is there the next time.
        options.SetIsInPrivateModeEnabled(false)?;
        environment.CreateCoreWebView2ControllerWithOptions(window, &options, &handler)?;
    }
    Ok(wait_with_pump(told)??)
}

/// The language Windows speaks to this person, as pages know it: else it's the browser's guess.
fn language() -> String {
    let mut name = [0; 85];
    // Safety: a question, with a place to write to whose length goes along.
    let length = unsafe {
        let language = u32::from(GetUserDefaultUILanguage());
        LCIDToLocaleName(language, Some(&mut name), LOCALE_ALLOW_NEUTRAL_NAMES)
    };
    // Its length counts the zero at the end.
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).saturating_sub(1)])
}

fn in_its_words(
    environment: &ICoreWebView2Environment,
    answer: &Response<Cow<'static, [u8]>>,
) -> windows_core::Result<ICoreWebView2WebResourceResponse> {
    let mut headers = String::new();
    for (name, value) in answer.headers() {
        // Without a header of ours a file goes to no page.
        let value = value.to_str().map_err(|_| E_FAIL)?;
        let _ = writeln!(headers, "{name}: {value}");
    }
    let bytes = answer.body().as_ref();
    let status = answer.status();
    let reason = HSTRING::from(status.canonical_reason().unwrap_or("OK"));
    // Safety: the bytes are copied, and the texts outlive the call.
    unsafe {
        let stream = match bytes {
            [] => None,
            bytes => Some(SHCreateMemStream(Some(bytes)).ok_or(E_FAIL)?),
        };
        environment.CreateWebResourceResponse(
            stream.as_ref(),
            i32::from(status.as_u16()),
            &reason,
            &HSTRING::from(headers),
        )
    }
}

/// The window the web view draws in, inside the game's own.
struct Around(HWND);

impl Around {
    fn over(frame: HWND) -> windows_core::Result<Around> {
        let class = WNDCLASSW {
            lpfnWndProc: Some(hears),
            lpszClassName: w!("YappGameView"),
            // Safety: this program itself.
            hInstance: unsafe { GetModuleHandleW(None)? }.into(),
            ..Default::default()
        };
        // The page draws nothing where our bar lies above it.
        let style = WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        // Safety: a class that lives as long as the program, the second time there already, and
        // `frame` is this thread's.
        let window = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                None,
                style,
                0,
                0,
                0,
                0,
                Some(frame),
                None,
                Some(class.hInstance),
                None,
            )?
        };
        Ok(Around(window))
    }
}

impl Drop for Around {
    fn drop(&mut self) {
        // Safety: this thread's own window. One that went with the game's is only an error here.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The keys go on to the web view, which is the only window in here.
unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Safety: what Windows gave, handed on, and this thread's own windows.
    unsafe {
        if message == WM_SETFOCUS
            && let Ok(view) = GetWindow(window, GW_CHILD)
        {
            let _ = SetFocus(Some(view));
        }
        DefWindowProcW(window, message, w, l)
    }
}
