//! macOS: WKWebView. wry leaves four doors open here: it shows a file picker, it can't tell the
//! page from a frame in it, it can't switch WebRTC off, and it lets a page go full screen. So our
//! own delegate takes the place of wry's, and the engine's switches are set directly.
//!
//! Some of those switches are private to Apple. If one is ever gone, the game doesn't open.

#![allow(unsafe_code)] // Calls into macOS; each block says why it is sound.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::ffi::{c_char, c_void};
use std::hash::{Hash, Hasher};
use std::net::SocketAddr;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags,
    NSModalPanelRunLoopMode, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSDate, NSDictionary, NSError, NSHTTPURLResponse, NSNumber, NSOperatingSystemVersion,
    NSProcessInfo, NSRange, NSRunLoop, NSString, NSURL,
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKContentWorld, WKFrameInfo, WKMediaCaptureType,
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKOpenPanelParameters, WKPermissionDecision,
    WKPreferences, WKScriptMessage, WKScriptMessageHandler, WKSecurityOrigin, WKUIDelegate,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use winit::event_loop::EventLoop;
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
use wry::{
    WebView, WebViewBuilder, WebViewBuilderExtDarwin, WebViewBuilderExtMacos, WebViewExtDarwin,
    WebViewExtMacOS,
};
use yapp_web_game::link::talk::{LONGEST_SAID, Refused};
use yapp_web_game::link::{End, OLDEST_MACOS, StoreId};

use super::{Posts, TellWindow};
use crate::page::may_go;
use crate::window::{Event, Limits};

/// Switched off for every game: the switch, and the first macOS that must have it. Each is a
/// way to other computers, to devices, or to a system window that a page could use to ask for
/// something.
///
/// A game never opens with one left on, and not without the switch either, but for an older
/// macOS that can't have it: why is said at each. Read from WebKit's list of preferences at
/// its Safari 17 and 18 branches, and tried by trial/run.py on each macOS.
const OFF: &[(&str, isize)] = &[
    ("PeerConnectionEnabled", ALWAYS),
    // Came with Safari 17.4: no WebTransport before.
    ("WebTransportEnabled", 15),
    ("MediaDevicesEnabled", ALWAYS),
    ("ScreenCaptureEnabled", ALWAYS),
    ("SpeechRecognitionEnabled", ALWAYS),
    // The switch came after Safari 18, the feature is older: `Warden::place` refuses it on
    // every macOS.
    ("GeolocationAPIEnabled", 27),
    ("NotificationsEnabled", ALWAYS),
    ("PushAPIEnabled", ALWAYS),
    // Came with Safari 18.
    ("DeclarativeWebPush", 15),
    ("WebAuthenticationEnabled", ALWAYS),
    // Came with Safari 18, as a second way to do the same; the one above holds for both.
    ("WebAuthenticationASEnabled", 15),
    ("PictureInPictureAPIEnabled", ALWAYS),
    ("LinkPreconnect", ALWAYS),
    ("LinkPrefetchEnabled", ALWAYS),
    // Came after Safari 18.
    ("SpeculationRulesPrefetchEnabled", 27),
    // No use without internet.
    ("ServiceWorkersEnabled", ALWAYS),
    // No use to a single page, and a process whose memory nothing here could count.
    ("SharedWorkerEnabled", ALWAYS),
    ("BeaconAPIEnabled", ALWAYS),
    ("WebShareEnabled", ALWAYS),
];

/// The first macOS where a game can have a store of its own.
const ALWAYS: isize = 14;

/// Where YAPP's part of the page posts what the page says: `webkit.messageHandlers.yapp`.
const DOOR: &str = "yapp";

/// Whether this Mac is new enough: [`OLDEST_MACOS`]. Its web view comes with the system, so
/// nobody names one.
pub fn fits_here(_held: &[u32]) -> Result<(), (End, String)> {
    let info = NSProcessInfo::processInfo();
    let oldest = NSOperatingSystemVersion {
        majorVersion: OLDEST_MACOS,
        minorVersion: 0,
        patchVersion: 0,
    };
    match info.isOperatingSystemAtLeastVersion(oldest) {
        true => Ok(()),
        false => Err((
            End::OldSystem,
            info.operatingSystemVersionString().to_string(),
        )),
    }
}

pub fn prepare(_limits: Limits) {
    // Nothing reads along with what somebody types into a game. For this process only.
    let names = [
        "WebContinuousSpellCheckingEnabled",
        "WebGrammarCheckingEnabled",
        "WebAutomaticSpellingCorrectionEnabled",
        "WebAutomaticTextReplacementEnabled",
        "WebAutomaticLinkDetectionEnabled",
    ]
    .map(NSString::from_str);
    let names: Vec<&NSString> = names.iter().map(|name| &**name).collect();
    let off = vec![NSNumber::new_bool(false); names.len()];
    let off = NSDictionary::from_retained_objects(&names, &off);
    // Safety: a plain call with a dictionary of plain values.
    unsafe {
        let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let _: () = msg_send![&defaults, registerDefaults: &*off];
    }
    #[cfg(feature = "trial")]
    if _limits.quiet {
        clipboard::use_our_own();
    }
}

/// How much memory this computer has.
pub fn memory_here() -> Option<u64> {
    Some(NSProcessInfo::processInfo().physicalMemory())
}

/// `inside`: the game opens inside the app.
pub fn event_loop(limits: Limits, inside: bool) -> EventLoop<Event> {
    let mut builder = EventLoop::with_user_event();
    if limits.quiet || inside {
        // Not in the Dock, and nobody's window loses the keys.
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
    }
    builder.build().expect("an event loop")
}

/// Whether the program is in the Dock and in ⌘-Tab, as a game with a window of its own is.
pub fn in_dock(shown: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(mtm).setActivationPolicy(match shown {
        true => NSApplicationActivationPolicy::Regular,
        false => NSApplicationActivationPolicy::Accessory,
    });
}

pub fn dress<'a>(
    builder: WebViewBuilder<'a>,
    store: &Store,
    _nowhere: Option<SocketAddr>,
    limits: Limits,
) -> Result<WebViewBuilder<'a>, String> {
    let mtm = MainThreadMarker::new().ok_or("not the main thread")?;
    // Safety: plain calls on the main thread; the newer one is checked for first.
    let settings = unsafe {
        let settings = WKWebViewConfiguration::new(mtm);
        settings.setWebsiteDataStore(&store.kept);
        // Writing Tools send text to other computers. macOS 14 has none.
        if limits.walls && settings.respondsToSelector(sel!(setWritingToolsBehavior:)) {
            let _: () = msg_send![&settings, setWritingToolsBehavior: NO_WRITING_TOOLS];
        }
        settings
    };
    Ok(builder
        .with_allow_link_preview(false)
        .with_webview_configuration(settings))
}

/// `NSWritingToolsBehaviorNone`.
const NO_WRITING_TOOLS: isize = -1;

pub struct Locks {
    view: Retained<WKWebView>,
    tell: TellWindow,
    /// It makes no sound whatever it's told: the trial's.
    quiet: bool,
    silent: Cell<bool>,
    /// From the moment its window goes to fill the screen until it's back.
    fills_the_screen: Rc<Cell<bool>>,
    /// The question about a page that doesn't answer, while it's asked in this window.
    asking: RefCell<Option<Asking>>,
    // The web view only borrows its delegate.
    _warden: Retained<Warden>,
    // Listens for as long as it's held.
    _keys: Option<Retained<AnyObject>>,
}

impl Locks {
    /// Puts the locks on, then says [`Event::Locked`]. Nothing may be loaded before that.
    /// What the page says through `yapp` goes to `posted`.
    pub fn new(
        view: &Rc<WebView>,
        limits: Limits,
        _held: &[u32],
        tell: TellWindow,
        posted: Posts,
    ) -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("not the main thread")?;
        let wk: Retained<WKWebView> = Retained::into_super(view.webview());
        let warden = Warden::new(mtm, tell.clone(), limits.walls, posted);
        // Safety: plain calls on the main thread; private ones are checked for first.
        unsafe {
            wk.setNavigationDelegate(Some(ProtocolObject::from_ref(&*warden)));
            wk.setUIDelegate(Some(ProtocolObject::from_ref(&*warden)));
            // `yapp`: in the page itself and in no frame, before any script of the page's.
            let pages = wk.configuration().userContentController();
            let ours = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(crate::talk::SCRIPT),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            pages.addUserScript(&ours);
            pages.addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*warden),
                &NSString::from_str(DOOR),
            );
            let settings = wk.configuration().preferences();
            settings.setElementFullscreenEnabled(false);
            // Off in macOS 27 already. A name alone can carry a secret out, past every proxy.
            if !settings.respondsToSelector(sel!(_setDNSPrefetchingEnabled:)) {
                return Err("this macOS can't stop looking names up".into());
            }
            let _: () = msg_send![&settings, _setDNSPrefetchingEnabled: false];
            let store = wk.configuration().websiteDataStore();
            if !wk.respondsToSelector(sel!(_gpuProcessIdentifier))
                || !store.respondsToSelector(sel!(_networkProcessIdentifier))
            {
                return Err("this macOS doesn't say how much memory a game takes".into());
            }
            #[cfg(feature = "trial")]
            if limits.quiet {
                pretend_devices(&settings)?;
                let _: () = msg_send![&wk, _setPageMuted: 1usize];
                let _: () = msg_send![&wk, _setWindowOcclusionDetectionEnabled: false];
            }
            if limits.walls {
                selection::lock(&wk)?;
                switch_off(&settings)?;
                add_rules(&wk, mtm, tell.clone())?;
            } else {
                tell(Event::Locked);
            }
        }
        #[cfg(feature = "trial")]
        selection_trial::no_menus();
        let fills_the_screen = watch_full_screen(&wk, &tell);
        Ok(Self {
            view: wk,
            tell: tell.clone(),
            quiet: limits.quiet,
            silent: Cell::new(false),
            fills_the_screen,
            asking: RefCell::new(None),
            _warden: warden,
            _keys: leave_by_keys(tell),
        })
    }

    /// Runs a script as if the player had pressed something, and hands back its text.
    pub fn run(&self, script: &str, then: impl Fn(String) + Send + 'static) {
        let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            // Safety: WebKit passes a value, an error, or neither.
            let text = unsafe {
                match (value.as_ref(), error.as_ref()) {
                    (_, Some(error)) => format!("error: {}", error.localizedDescription()),
                    (Some(value), _) => match value.downcast_ref::<NSString>() {
                        Some(text) => text.to_string(),
                        None => "not text".to_owned(),
                    },
                    _ => String::new(),
                }
            };
            then(text);
        });
        // Safety: on the main thread, with a block WebKit copies.
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str(script), Some(&done));
        }
    }

    /// Whether it makes a sound from here on.
    pub fn mute(&self, silent: bool) {
        if self.silent.replace(silent) == silent {
            return;
        }
        // Safety: checked for first; a private setter that takes a set of flags: 1 is sound.
        unsafe {
            if self.view.respondsToSelector(sel!(_setPageMuted:)) {
                let _: () = msg_send![&self.view, _setPageMuted: usize::from(silent || self.quiet)];
            }
        }
    }

    /// Whether it would make none in a release.
    #[cfg(feature = "trial")]
    pub fn is_silent(&self) -> bool {
        self.silent.get()
    }

    /// Also while it's on its way there or back. [`Event::WindowAgain`] says it's over.
    pub fn fills_the_screen(&self) -> bool {
        // The window itself is asked too: it may fill the screen long after anybody waited
        // for it to come back.
        let fills =
            |window: Retained<NSWindow>| window.styleMask().contains(NSWindowStyleMask::FullScreen);
        self.fills_the_screen.get() || self.view.window().is_some_and(fills)
    }

    /// Asks in this window whether to wait for a page that doesn't answer or to close it, or
    /// takes the question away.
    pub fn ask_busy(&self, asks: bool) {
        let mut asking = self.asking.borrow_mut();
        match asks {
            true if asking.is_none() => *asking = Asking::over(&self.view, self.tell.clone()),
            true => {}
            false => *asking = None,
        }
    }

    /// Gives the keys to the question, if there is one in this window. Whether it has them.
    pub fn keys_to_the_question(&self) -> bool {
        let asking = self.asking.borrow();
        // The trial's window never takes the keys.
        asking
            .as_ref()
            .is_some_and(|asking| self.quiet || asking.take_keys())
    }

    /// The page fills the screen by itself here, and Escape ends it.
    pub fn filled(&self, _fills: bool) {}

    /// The question keeps to the window's size by itself.
    pub fn resized(&self) {}

    /// Whether the question is there, for the trial; and one of its buttons, pressed.
    #[cfg(feature = "trial")]
    pub fn asks_busy(&self) -> bool {
        self.asking.borrow().is_some()
    }

    #[cfg(feature = "trial")]
    pub fn answer(&self, answer: super::Answer) {
        if let Some(asking) = self.asking.borrow().as_ref() {
            asking.press(answer);
        }
    }

    /// Given up on: the system never said that it's over. What the window itself says of it
    /// still counts.
    pub fn forget_the_screen(&self) {
        self.fills_the_screen.set(false);
    }

    /// Show the window where it is, behind the one somebody works in, and leave them the keys.
    pub fn show_unasked(&self) {
        if let Some(window) = self.view.window() {
            window.orderFront(None);
        }
    }

    /// Calls back once all the page saved is written. WebKit gathers saves for half a second,
    /// in a process that macOS ends together with this one, with whatever it still holds.
    pub fn save(&self, then: impl Fn() + 'static) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let then: Rc<dyn Fn()> = Rc::new(then);
        // Safety: a plain getter on the main thread.
        let store = unsafe { self.view.configuration().websiteDataStore() };
        // A page that is gone or refuses is an answer too: what it saved before still counts.
        let arrived = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| {
            write_down(&store, then.clone());
        });
        // Safety: on the main thread, with a block WebKit copies. In a world of our own, where
        // the page can't change what the script uses.
        unsafe {
            self.view
                .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(super::SAVED),
                    None,
                    None,
                    &WKContentWorld::defaultClientWorld(mtm),
                    Some(&arrived),
                );
        }
    }

    /// The page's own process.
    pub fn pages(&self) -> Vec<u32> {
        // Safety: a private getter that returns a process id, there since macOS 12 and in 27.
        let id: i32 = unsafe { msg_send![&self.view, _webProcessIdentifier] };
        u32::try_from(id).into_iter().filter(|id| *id > 0).collect()
    }

    /// The memory of this window's web view: the page's process, and the two that work for it.
    /// Both belong to this program alone, whatever else shows web pages on this Mac.
    pub fn size(&self) -> u64 {
        // Safety: private getters that return a process id or 0; `new` checked for them.
        let (drawing, network): (i32, i32) = unsafe {
            let store = self.view.configuration().websiteDataStore();
            (
                msg_send![&self.view, _gpuProcessIdentifier],
                msg_send![&store, _networkProcessIdentifier],
            )
        };
        let there = |id: i32| u32::try_from(id).ok().filter(|id| *id > 0);
        let drawing = there(drawing).and_then(footprint);
        // It holds the page's Blobs, which macOS counts in no process's footprint.
        let network = there(network).and_then(|id| Some(memory(id)?.resident));
        let pages: u64 = self.pages().into_iter().filter_map(footprint).sum();
        pages + drawing.unwrap_or(0) + network.unwrap_or(0)
    }

    /// How many names the page got looked up ahead of any request, past the proxy.
    #[cfg(feature = "trial")]
    pub fn early_lookups(&self, then: impl Fn(usize) + 'static) {
        // Safety: checked for first; a private counter WebKit's own tests read.
        unsafe {
            let store = self.view.configuration().websiteDataStore();
            if !store.respondsToSelector(sel!(_prefetchedDNSHostnameCountForTesting:)) {
                return crate::trial::line("trial early-lookups unknown");
            }
            let done = RcBlock::new(then);
            let _: () = msg_send![&store, _prefetchedDNSHostnameCountForTesting: &*done];
        }
    }

    /// Calls back once the page is really drawn.
    pub fn when_drawn(&self, then: impl Fn() + 'static) {
        let done = RcBlock::new(then);
        // Safety: checked for first; WebKit copies the block.
        unsafe {
            if !self
                .view
                .respondsToSelector(sel!(_doAfterNextPresentationUpdate:))
            {
                return done.call(());
            }
            let _: () = msg_send![&self.view, _doAfterNextPresentationUpdate: &*done];
        }
    }
}

/// winit takes a window for back to its size before macOS has begun to shrink it.
fn watch_full_screen(view: &WKWebView, tell: &TellWindow) -> Rc<Cell<bool>> {
    let fills = Rc::new(Cell::new(false));
    let window = view.window();
    let window: Option<&AnyObject> = window.as_deref().map(|window| &****window);
    let there = fills.clone();
    listen(
        "NSWindowWillEnterFullScreenNotification",
        window,
        move |_| {
            there.set(true);
        },
    );
    let (there, tell) = (fills.clone(), tell.clone());
    listen("NSWindowDidExitFullScreenNotification", window, move |_| {
        there.set(false);
        tell(Event::WindowAgain);
    });
    fills
}

/// Calls `then` for each piece of news with this name, about `from` or anything, with what it's
/// about. For as long as the program runs.
fn listen(name: &str, from: Option<&AnyObject>, then: impl Fn(Option<&AnyObject>) + 'static) {
    let heard = RcBlock::new(move |news: NonNull<AnyObject>| {
        // Safety: the system passes a note, which names what it's about.
        let about: Option<Retained<AnyObject>> = unsafe { msg_send![news.as_ref(), object] };
        then(about.as_deref());
    });
    let none: Option<&AnyObject> = None;
    // Safety: plain calls on the main thread; the centre copies the block and keeps it.
    unsafe {
        let centre: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
        let _: Retained<AnyObject> = msg_send![&centre, addObserverForName: &*NSString::from_str(name),
            object: from, queue: none, usingBlock: &*heard];
    }
}

/// Has WebKit write what `store` holds, and calls back. Never does if this WebKit can't.
fn write_down(store: &WKWebsiteDataStore, then: Rc<dyn Fn()>) {
    type Write =
        unsafe extern "C" fn(*const c_void, *mut c_void, unsafe extern "C" fn(*mut c_void));
    unsafe extern "C" fn written(then: *mut c_void) {
        // Safety: the pointer made below, which WebKit hands back once.
        let then = unsafe { Box::from_raw(then.cast::<Rc<dyn Fn()>>()) };
        then();
    }
    // Safety: a private function of WebKit's, looked up as an older or newer one may lack it.
    // Its form is as in WKWebsiteDataStoreRef.h, the same from macOS 14 on. A store of the
    // public kind is what it takes, and it answers on the main thread.
    unsafe {
        let write = dlsym(
            FROM_ANYWHERE,
            c"WKWebsiteDataStoreSyncLocalStorage".as_ptr(),
        );
        if write.is_null() {
            return;
        }
        let write: Write = std::mem::transmute(write);
        let then = Box::into_raw(Box::new(then));
        write(std::ptr::from_ref(store).cast(), then.cast(), written);
    }
}

/// Lets the web view's own events go on for a moment, as while a dialog is open. In the usual
/// mode winit would hand on what happened to the window, though it's still in the call that
/// waits here, and that ends the program.
pub fn turn() {
    let end = NSDate::dateWithTimeIntervalSinceNow(super::TURN.as_secs_f64());
    // Safety: a constant of the system's.
    let mode = unsafe { NSModalPanelRunLoopMode };
    NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &end);
}

/// The keys that close a window anywhere on a Mac: the page never gets them.
fn leave_by_keys(tell: TellWindow) -> Option<Retained<AnyObject>> {
    let pressed = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // Safety: AppKit passes an event that lives as long as this call.
        let key = unsafe { event.as_ref() };
        let held = key.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let held = held & !NSEventModifierFlags::CapsLock;
        let typed = key.charactersIgnoringModifiers();
        let typed = typed.map(|t| t.to_string().to_lowercase());
        let leaves = matches!(typed.as_deref(), Some("w" | "q"));
        if held == NSEventModifierFlags::Command && leaves {
            tell(Event::Leave);
            return std::ptr::null_mut();
        }
        event.as_ptr()
    });
    // Safety: on the main thread, with a block AppKit copies.
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &pressed) }
}

/// Turns [`OFF`] off, or fails: a game never opens with one left as it was.
fn switch_off(settings: &WKPreferences) -> Result<(), String> {
    let class = AnyClass::get(c"WKPreferences").ok_or("no WKPreferences")?;
    if !class.metaclass().responds_to(sel!(_features))
        || !settings.respondsToSelector(sel!(_setEnabled:forFeature:))
        || !settings.respondsToSelector(sel!(_isEnabledForFeature:))
    {
        return Err("this macOS has no switches for the engine".into());
    }
    let system = NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion;
    let mut missing = Vec::new();
    // Safety: the selectors are there, and features are plain objects with a text key.
    unsafe {
        let features: Retained<NSArray<AnyObject>> = msg_send![class, _features];
        for (name, since) in OFF {
            let feature = features.iter().find(|f| {
                let key: Retained<NSString> = msg_send![&**f, key];
                key.to_string() == *name
            });
            let Some(feature) = feature else {
                eprintln!("yapp-game: macOS {system} has no switch {name}");
                if system >= *since {
                    missing.push(*name);
                }
                continue;
            };
            let _: () = msg_send![settings, _setEnabled: false, forFeature: &*feature];
            let on: bool = msg_send![settings, _isEnabledForFeature: &*feature];
            if on {
                return Err(format!("{name} can't be switched off"));
            }
        }
    }
    match missing.is_empty() {
        true => Ok(()),
        false => Err(format!("no way to switch off {}", missing.join(", "))),
    }
}

/// The trial never touches a real microphone or camera, not even to be refused one.
#[cfg(feature = "trial")]
fn pretend_devices(settings: &WKPreferences) -> Result<(), String> {
    // Safety: private switches; the answer is checked before any page is loaded.
    let on: bool = unsafe {
        let _: () = msg_send![settings, _setMockCaptureDevicesEnabled: true];
        let _: () = msg_send![settings, _setMockCaptureDevicesPromptEnabled: true];
        msg_send![settings, _mockCaptureDevicesEnabled]
    };
    if on {
        Ok(())
    } else {
        Err("no pretend devices".into())
    }
}

/// A game loads its own files and nothing else.
const RULES: &str = r#"[
{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
{"trigger":{"url-filter":"^game:"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^blob:"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^about:"},"action":{"type":"ignore-previous-rules"}}
]"#;

/// Adds the block list, then says so. macOS keeps a compiled list, and compiling leaves a file
/// behind each time, so it's done once for each version of the list.
fn add_rules(
    view: &Retained<WKWebView>,
    mtm: MainThreadMarker,
    tell: TellWindow,
) -> Result<(), String> {
    let mut version = DefaultHasher::new();
    RULES.hash(&mut version);
    let name = NSString::from_str(&format!("game-{:016x}", version.finish()));
    let rules = NSString::from_str(RULES);
    // Safety: on the main thread; WebKit copies the blocks and passes a list or an error.
    unsafe {
        let store = WKContentRuleListStore::defaultStore(mtm).ok_or("no store for block lists")?;
        let add = {
            let (view, tell) = (view.clone(), tell.clone());
            move |list: &WKContentRuleList| {
                view.configuration()
                    .userContentController()
                    .addContentRuleList(list);
                tell(Event::Locked);
            }
        };
        let compiled = {
            let add = add.clone();
            RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
                match list.as_ref() {
                    Some(list) => add(list),
                    None => tell(Event::Failed(format!("block list: {:?}", error.as_ref()))),
                }
            })
        };
        let looked_up = {
            let (store, name) = (store.clone(), name.clone());
            RcBlock::new(
                move |list: *mut WKContentRuleList, _: *mut NSError| {
                    match list.as_ref() {
                    Some(list) => add(list),
                    None => store
                        .compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                            Some(&name),
                            Some(&rules),
                            Some(&compiled),
                        ),
                }
                },
            )
        };
        store.lookUpContentRuleListForIdentifier_completionHandler(Some(&name), Some(&looked_up));
    }
    Ok(())
}

struct Ivars {
    tell: TellWindow,
    /// Without them the trial sees what the system does by itself.
    walls: bool,
    posted: Posts,
}

define_class!(
    /// Answers every question the web view asks. The answer is nearly always no.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Warden;

    unsafe impl NSObjectProtocol for Warden {}

    unsafe impl WKNavigationDelegate for Warden {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn action(
            &self,
            _view: &WKWebView,
            action: &WKNavigationAction,
            answer: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // Safety: plain getters.
            let (url, main, download) = unsafe {
                (
                    action.request().URL().and_then(|u| u.absoluteString()),
                    action.targetFrame().is_none_or(|f| f.isMainFrame()),
                    action.shouldPerformDownload(),
                )
            };
            let url = url.map(|u| u.to_string()).unwrap_or_default();
            let refused = if download {
                Some("download")
            } else {
                may_go(&url, main).err()
            };
            match refused {
                Some(why) => {
                    self.refuse(why, &url);
                    answer.call((WKNavigationActionPolicy::Cancel,));
                }
                None => answer.call((WKNavigationActionPolicy::Allow,)),
            }
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn response(
            &self,
            _view: &WKWebView,
            response: &WKNavigationResponse,
            answer: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            // Safety: plain getters.
            let (shown, attached) = unsafe {
                let reply = response.response();
                let header = reply.downcast_ref::<NSHTTPURLResponse>().and_then(|http| {
                    http.valueForHTTPHeaderField(&NSString::from_str("Content-Disposition"))
                });
                (
                    response.canShowMIMEType(),
                    header.is_some_and(|h| h.to_string().trim_start().starts_with("attachment")),
                )
            };
            if shown && !attached {
                answer.call((WKNavigationResponsePolicy::Allow,));
            } else {
                self.refuse("download", "a file the site sent");
                answer.call((WKNavigationResponsePolicy::Cancel,));
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            (self.ivars().tell)(Event::Loaded);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn ended(&self, _view: &WKWebView) {
            (self.ivars().tell)(Event::PageEnded);
        }
    }

    unsafe impl WKScriptMessageHandler for Warden {
        /// What a page posts through `yapp`. A page can post anything here, as often as it
        /// likes: only text from the page itself is taken, and none that is longer than a
        /// word of ours can be is even copied.
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn posted(&self, _pages: &WKUserContentController, message: &WKScriptMessage) {
            // Safety: plain getters of a message WebKit made.
            let (body, main) = unsafe { (message.body(), message.frameInfo().isMainFrame()) };
            let text = match body.downcast_ref::<NSString>() {
                Some(text) if main => text_of(text),
                _ => Err(Refused::Unknown),
            };
            (self.ivars().posted)(text);
        }
    }

    unsafe impl WKUIDelegate for Warden {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            // Safety: plain getters.
            let url = unsafe { action.request().URL().and_then(|u| u.absoluteString()) };
            self.refuse(
                "new-window",
                &url.map(|u| u.to_string()).unwrap_or_default(),
            );
            None
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn file_picker(
            &self,
            _view: &WKWebView,
            _parameters: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            answer: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            self.refuse("file-picker", "");
            answer.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            kind: WKMediaCaptureType,
            answer: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            self.refuse(
                "permission",
                match kind {
                    WKMediaCaptureType::Camera => "camera",
                    WKMediaCaptureType::Microphone => "microphone",
                    _ => "camera and microphone",
                },
            );
            answer.call((WKPermissionDecision::Deny,));
        }
    }

    /// Questions WebKit only asks through methods that aren't public.
    impl Warden {
        /// The menu under the right button: see [`selection`].
        #[unsafe(method(_webView:getContextMenuFromProposedMenu:forElement:userInfo:completionHandler:))]
        fn menu(
            &self,
            _view: &WKWebView,
            menu: *mut AnyObject,
            _element: *mut AnyObject,
            _user_info: *mut AnyObject,
            answer: &DynBlock<dyn Fn(*mut AnyObject)>,
        ) {
            if self.ivars().walls {
                self.refuse("menu", "");
                answer.call((std::ptr::null_mut(),));
            } else {
                answer.call((menu,));
            }
        }

        /// From macOS 27 on this says where a dragged thing may go.
        #[unsafe(method(_webView:sourceOperationMaskForDraggingContext:defaultOperationMask:))]
        fn drag(&self, _view: &WKWebView, context: isize, usual: usize) -> usize {
            match self.ivars().walls && context == selection::OUTSIDE {
                true => selection::NOWHERE,
                false => usual,
            }
        }

        #[unsafe(method(_webView:requestDisplayCapturePermissionForOrigin:initiatedByFrame:withSystemAudio:decisionHandler:))]
        fn screen(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            _audio: bool,
            answer: &DynBlock<dyn Fn(isize)>,
        ) {
            self.refuse("permission", "screen");
            answer.call((0,));
        }

        #[unsafe(method(_webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn place(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            answer: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            self.refuse("permission", "place");
            answer.call((WKPermissionDecision::Deny,));
        }

        #[unsafe(method(_webView:requestNotificationPermissionForSecurityOrigin:decisionHandler:))]
        fn notifications(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            answer: &DynBlock<dyn Fn(objc2::runtime::Bool)>,
        ) {
            self.refuse("permission", "notifications");
            answer.call((objc2::runtime::Bool::NO,));
        }

        #[unsafe(method(_webView:requestSpeechRecognitionPermissionForOrigin:decisionHandler:))]
        fn speech(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            answer: &DynBlock<dyn Fn(objc2::runtime::Bool)>,
        ) {
            self.refuse("permission", "speech");
            answer.call((objc2::runtime::Bool::NO,));
        }
    }
);

/// A page's text as ours, if it's short enough to be a word and is text at all. A page's
/// string can hold half a character, which no text of ours can: read sign by sign, so
/// nothing here trusts the system to have made text of it.
fn text_of(posted: &NSString) -> Result<String, Refused> {
    // Counted in the page's own signs, of which no text has more than it has bytes.
    let length = posted.length();
    if length > LONGEST_SAID {
        return Err(Refused::TooLong);
    }
    let mut signs = vec![0u16; length];
    if let Some(room) = NonNull::new(signs.as_mut_ptr()) {
        // Safety: there's room for exactly as many signs as the range has.
        unsafe { posted.getCharacters_range(room, NSRange::new(0, length)) };
    }
    String::from_utf16(&signs).map_err(|_| Refused::Unknown)
}

impl Warden {
    fn new(mtm: MainThreadMarker, tell: TellWindow, walls: bool, posted: Posts) -> Retained<Self> {
        let ivars = Ivars {
            tell,
            walls,
            posted,
        };
        let this = mtm.alloc::<Self>().set_ivars(ivars);
        // Safety: NSObject's plain init.
        unsafe { msg_send![super(this), init] }
    }

    fn refuse(&self, what: &'static str, detail: &str) {
        (self.ivars().tell)(Event::Refused(what, detail.to_owned()));
    }
}

mod alone;
mod asking;
use asking::Asking;
#[cfg(feature = "trial")]
pub mod clipboard;
mod inside;
mod selection;
#[cfg(feature = "trial")]
mod selection_trial;
#[cfg(feature = "trial")]
pub use selection_trial::quit;
mod store;
#[cfg(feature = "trial")]
pub mod windows_trial;

pub use inside::{Inside, fits_inside};
pub use store::Store;

/// Deletes everything the game with this store kept.
pub fn forget(store: StoreId, _stores: &Path, then: impl Fn(Result<(), String>) + Send + 'static) {
    // WebKit answers through its main loop, which only exists once something of it is made.
    if let Some(mtm) = MainThreadMarker::new() {
        // Safety: a plain object, made on the main thread.
        drop(unsafe { WKWebViewConfiguration::new(mtm) });
    }
    WebView::remove_data_store(&store.0, move |result| {
        then(result.map_err(|e| e.to_string()))
    });
}

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// `RTLD_DEFAULT`: every library this program has loaded.
const FROM_ANYWHERE: *mut c_void = std::ptr::without_provenance_mut(-2isize as usize);

struct Memory {
    /// What it holds now, whoever made it.
    resident: u64,
    /// What macOS counts as its own, as in Activity Monitor.
    footprint: u64,
}

fn memory(id: u32) -> Option<Memory> {
    const INFO_V4: i32 = 4;
    // 16 bytes of id, then numbers. These are the seventh and the eighth.
    const RESIDENT: usize = 2 + 6;
    let mut info = [0u64; 64];
    // Safety: the buffer is larger than the structure (296 bytes).
    let result = unsafe { proc_pid_rusage(id as i32, INFO_V4, info.as_mut_ptr()) };
    (result == 0).then(|| Memory {
        resident: info[RESIDENT],
        footprint: info[RESIDENT + 1],
    })
}

pub fn footprint(id: u32) -> Option<u64> {
    Some(memory(id)?.footprint)
}

pub fn end(id: u32) {
    const KILL: i32 = 9;
    // Safety: a process id WebKit gave us for this window's own page.
    unsafe { kill(id as i32, KILL) };
}
