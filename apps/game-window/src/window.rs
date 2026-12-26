//! The window itself, and what ends it.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, Read as _};
use std::net::SocketAddr;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId, WindowLevel};
use wry::{
    NewWindowResponse, PermissionResponse, ProxyConfig, ProxyEndpoint, Rect, WebContext, WebView,
    WebViewBuilder,
};
use yapp_web_game::link::inside::{PictureId, Place, ToPage};
use yapp_web_game::link::later::Later;
use yapp_web_game::link::talk::{Door, Posted, Refused};
use yapp_web_game::link::{Ask, End, LONGEST_ASK, Play, StoreId, TO_LEAVE, Tell};
use yapp_web_game::package::{Error, Package};
use yapp_web_game::page::RULES;

use crate::busy::{GIVES_UP, LOOK, PATIENCE, Silence, Verdict};
use crate::hands::Hands;
use crate::locks::{self, Inside, Locks, Store};
use crate::talk::{self, Road};
use crate::{ended, kept, memory, nowhere, page, say};

/// How long a page may stay, unseen, until what it saved is written. WebKit writes by itself
/// half a second after a save, so this is enough even where asking it to fails. A page that
/// hangs, or never stops saving, gets no longer.
const TO_SAVE: Duration = Duration::from_secs(2);
const _: () = assert!(TO_SAVE.as_millis() < TO_LEAVE.as_millis());

/// How long a page may take to load. It can put that off for ever, and a game is used by then:
/// one inside the app, which shows nothing yet, gets a window of its own.
const TO_LOAD: Duration = Duration::from_secs(10);
/// One that loads may be busy with that alone, so it may leave more looks without an answer
/// before anybody is asked about it.
const LOADS_FOR: u32 = 4;
/// How long after it has loaded a page may take to draw its first picture for the app. Then
/// the game gets a window of its own.
const TO_DRAW: Duration = Duration::from_secs(2);
/// How long the system may take to bring a window back from the full screen.
const TO_SHRINK: Duration = Duration::from_secs(5);

/// The size of a window of its own, in points.
pub const OWN_SIZE: (f64, f64) = (900.0, 700.0);

/// The walls and limits as this window has them. A release has only [`Limits::ours`].
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub walls: bool,
    /// The page's policy, which is one of the walls.
    pub policy: bool,
    /// How many looks a page may leave without an answer before somebody is asked about it,
    /// and how many before it's ended ([`crate::busy`]).
    pub patience: u32,
    pub gives_up: u32,
    pub to_load: Duration,
    /// How much memory the game may take ([`memory`]).
    pub max_memory: u64,
    /// The most the store's folder takes ([`kept`]).
    pub max_kept: u64,
    /// No focus, no sound, and nothing of this computer's.
    pub quiet: bool,
    /// Inside the app also on a system where nobody has looked at it.
    #[cfg_attr(
        all(windows, not(feature = "trial")),
        expect(dead_code, reason = "no game is inside the app there yet")
    )]
    pub any_system: bool,
    /// What goes wrong on purpose with a game inside the app.
    pub fault: Option<Fault>,
    /// The one wall that isn't put up, to see that without it something gets through.
    pub without: Option<Wall>,
}

/// Walls that can be tried one by one: each is attacked with it and without it, as else another
/// one may be what stops an attack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wall {
    /// The page goes nowhere else.
    Leaving,
    NewWindow,
    Download,
    /// Nobody is asked for a camera, a place or the like: the answer is no.
    Permission,
    /// What of a browser's own a person could reach by keys: its tools, printing, the zoom.
    Settings,
}

/// What can keep a game out of the app's window. The trial has each happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "trial"), expect(dead_code, reason = "only the trial's"))]
pub enum Fault {
    /// A system nobody has looked at.
    System,
    /// A call that is gone.
    Calls,
    /// No picture's number.
    Number,
    /// A page that never says it's drawn.
    Drawn,
}

impl Limits {
    /// Whether this wall is put up.
    pub fn has(&self, wall: Wall) -> bool {
        self.without != Some(wall)
    }

    pub fn ours() -> Limits {
        Limits {
            walls: true,
            policy: true,
            patience: PATIENCE,
            gives_up: GIVES_UP,
            to_load: TO_LOAD,
            max_memory: memory::limit(locks::memory_here()),
            max_kept: kept::MOST_ON_DISK,
            quiet: false,
            any_system: false,
            fault: None,
            without: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Every wall stands: the page may load.
    Locked,
    /// One can't be put up.
    #[cfg_attr(windows, expect(dead_code, reason = "known at once there"))]
    Failed(String),
    Loaded,
    /// The page can be seen.
    Drawn,
    /// The window doesn't fill the screen any more.
    #[cfg_attr(windows, expect(dead_code, reason = "no game goes into the app there"))]
    WindowAgain,
    /// Something the page wanted and didn't get: what, and a detail.
    Refused(&'static str, String),
    /// The page's process is gone.
    PageEnded,
    /// The game kept too much: what of.
    TooFull(String),
    /// The keys that close a window were pressed, or Close where somebody was asked about a
    /// page that doesn't answer.
    Leave,
    /// Wait, where somebody was asked about a page that doesn't answer.
    Wait,
    /// The window is to fill the screen, or not any more.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "the system does it on a Mac")
    )]
    FullScreen(bool),
    /// The page said something through `yapp`, and it passed the door.
    Posted(Posted),
    /// The page took so many bytes of what it was handed to hear.
    Taken(usize),
    Asked(String),
    /// The app closed the pipe.
    AppGone,
}

/// Show the game whose package comes `from` the app until its window closes, and say how it
/// ended.
pub fn play(play: Play, from: impl BufRead) {
    #[cfg(feature = "trial")]
    let limits = crate::trial::limits();
    #[cfg(not(feature = "trial"))]
    let limits = Limits::ours();
    if let Err((end, why)) = locks::fits_here(&play.web_views) {
        return ended(end, &why);
    }
    let package = match Package::receive(from, play.size, &play.digest, &RULES) {
        Ok(package) => package,
        Err(e @ Error::Io(_)) => return ended(End::Failed, &e.to_string()),
        Err(e) => return ended(End::WrongPackage, &e.to_string()),
    };
    locks::prepare(limits);
    let store = match Store::open(play.store, &play.stores) {
        Ok(store) => store,
        Err(why) => return ended(End::Failed, &why),
    };
    if let Some(why) = store.folder.full(limits.max_kept) {
        return ended(End::TooFull, &why);
    }
    let opens = match play.inside.map(|place| (place, locks::fits_inside(limits))) {
        None => Opens::Window,
        Some((place, Ok(()))) => Opens::Inside(place),
        Some((_, Err(why))) => {
            not_inside(&why);
            Opens::Unasked
        }
    };
    let events = locks::event_loop(limits, opens != Opens::Window);
    let to_loop = events.create_proxy();
    let full = to_loop.clone();
    (store.folder.clone()).watch(limits.max_kept, move |why| {
        let _ = full.send_event(Event::TooFull(why));
    });
    hear_the_app(to_loop.clone());
    let mut shown = Shown {
        limits,
        name: play.name,
        web_views: play.web_views,
        store,
        package: Arc::new(package),
        to_loop,
        opens,
        page: None,
        ended: false,
    };
    if let Err(e) = events.run_app(&mut shown) {
        shown.end(End::Failed, &e.to_string());
    }
}

/// The game has a window of its own: for the app, and why for the log.
fn not_inside(why: &str) {
    eprintln!("yapp-game: in a window of its own: {why}");
    say(Tell::OwnWindow);
}

/// Delete what the game with this store kept, and say so.
pub fn forget(store: StoreId, stores: &Path) {
    let limits = Limits {
        quiet: true,
        ..Limits::ours()
    };
    let events = locks::event_loop(limits, false);
    let to_loop = events.create_proxy();
    locks::forget(store, stores, move |result| {
        match result {
            Ok(()) => say(Tell::Forgotten),
            Err(why) => ended(End::Failed, &why),
        }
        let _ = to_loop.send_event(Event::AppGone);
    });
    struct Wait;
    impl ApplicationHandler<Event> for Wait {
        fn resumed(&mut self, _: &ActiveEventLoop) {}
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        fn user_event(&mut self, events: &ActiveEventLoop, _: Event) {
            events.exit();
        }
    }
    if let Err(e) = events.run_app(&mut Wait) {
        eprintln!("yapp-game: {e}");
    }
}

fn hear_the_app(to_loop: EventLoopProxy<Event>) {
    std::thread::spawn(move || {
        let mut from = std::io::stdin().lock();
        while let Some(line) = next_line(&mut from) {
            if to_loop.send_event(Event::Asked(line)).is_err() {
                return;
            }
        }
        let _ = to_loop.send_event(Event::AppGone);
        // Nobody is left to end a window that hangs.
        std::thread::sleep(TO_LEAVE);
        std::process::exit(1);
    });
}

/// The next thing asked, or `None` at the end. Something longer than the app ever says is the
/// end too: what comes after it could be taken for anything.
fn next_line(from: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    from.take(LONGEST_LINE).read_line(&mut line).ok()?;
    line.strip_suffix('\n').map(str::to_owned)
}

/// The trial sends whole scripts.
const LONGEST_LINE: u64 = if cfg!(feature = "trial") {
    1 << 20
} else {
    LONGEST_ASK as u64
};

struct Page {
    window: Window,
    view: Rc<WebView>,
    locks: Locks,
    /// Since when the game is waited for: to load, then to draw. Nobody waits for one that's put
    /// away, so it counts anew once that is over. `None` before the page may load.
    waits: Option<Instant>,
    loaded: bool,
    /// The app heard that the game is there.
    opened: bool,
    /// Looks since the page was asked something it hasn't answered.
    unanswered: Rc<Cell<Option<u32>>>,
    silence: Silence,
    next_look: Instant,
    /// What the page says goes through it.
    door: Rc<RefCell<Door>>,
    /// What the page hears, on its way to it.
    road: Road,
    /// Its window is on the screen: not inside the app, and not still hidden as it opens there.
    on_screen: bool,
    /// While the game is inside the app.
    inside: Option<Inside>,
    hands: Hands,
    /// The picture the app shows.
    picture: Option<PictureId>,
    /// On its way out of the full screen, to go into the app: since when, and what the app says
    /// meanwhile.
    shrinks: Option<(Instant, Later)>,
    // Windows: must outlive the web view.
    _context: Option<Box<WebContext>>,
}

impl Page {
    /// Something for the page of a game inside the app.
    fn hear(&mut self, said: ToPage) {
        let Some(inside) = &self.inside else { return };
        let was_shown = self.hands.shown();
        for give in self.hands.take(said.clone()) {
            inside.give(&give);
        }
        match said {
            ToPage::Place(place) => inside.place(place),
            ToPage::Shown(shown) => {
                inside.shown(shown);
                if shown && !was_shown && self.waits.is_some() {
                    self.waits = Some(Instant::now());
                }
                self.sound();
            }
            ToPage::Keys(has) => inside.keys(has),
            ToPage::Key(_) | ToPage::Mouse(_) | ToPage::Scroll(_) => {}
        }
    }

    /// A game inside the app is silent while nobody can see it: put away, or not drawn yet.
    fn sound(&self) {
        let seen = self.opened && self.hands.shown();
        self.locks.mute(self.inside.is_some() && !seen);
    }

    /// Somebody asked for its window. The trial only says so: somebody else may be typing.
    fn to_the_front(&self, quiet: bool) {
        if !quiet {
            self.window.focus_window();
        }
        #[cfg(feature = "trial")]
        crate::trial::line("trial to-the-front");
    }

    fn put_away(&self) -> bool {
        self.inside.is_some() && !self.hands.shown()
    }

    /// Hand the page these lines of what it hears. It says when it has taken each.
    fn hand(&self, lines: Vec<String>, to_loop: &EventLoopProxy<Event>) {
        for line in lines {
            let (size, to_loop) = (line.len(), to_loop.clone());
            let taken = move |_| drop(to_loop.send_event(Event::Taken(size)));
            self.locks.run(&talk::hand(&line), taken);
        }
    }

    /// The keys go to the game, not to the frame round it; or to the question about it.
    fn give_keys(&self) {
        if !self.locks.keys_to_the_question() {
            let _ = self.view.focus();
        }
    }

    fn fill(&self, window: PhysicalSize<u32>) {
        let size = window.to_logical::<u32>(self.window.scale_factor());
        // Only fails for a view that is already gone.
        let _ = self.view.set_bounds(Rect {
            position: LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(size.width, size.height).into(),
        });
        self.locks.resized();
    }
}

/// How the game's window opens.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Opens {
    /// In front, with the keys: somebody asked for it.
    Window,
    /// In this place in the app.
    Inside(Place),
    /// It can't be inside the app, where it was asked to be. Whoever asked may be busy there:
    /// the window leaves them the keys, and the app may bring it to the front.
    Unasked,
}

struct Shown {
    limits: Limits,
    name: String,
    /// The web views the walls have held in, where that's asked.
    web_views: Vec<u32>,
    store: Store,
    package: Arc<Package>,
    to_loop: EventLoopProxy<Event>,
    opens: Opens,
    page: Option<Page>,
    ended: bool,
}

impl Shown {
    fn open(&mut self, events: &ActiveEventLoop) -> Result<(), String> {
        let quiet = self.limits.quiet;
        let mut look = Window::default_attributes()
            .with_title(&self.name)
            .with_inner_size(LogicalSize::new(OWN_SIZE.0, OWN_SIZE.1))
            .with_min_inner_size(LogicalSize::new(320, 240))
            .with_active(!quiet && self.opens == Opens::Window)
            // Of one inside the app nothing ever shows on the screen.
            .with_visible(!matches!(self.opens, Opens::Inside(_)));
        if quiet {
            look = look.with_window_level(WindowLevel::AlwaysOnBottom);
        }
        // The trial's windows go to the display it was given, or nowhere: somebody may be
        // working on another. macOS opens a window on the main one whatever it's told, so it's
        // moved before it shows.
        #[cfg(all(feature = "trial", target_os = "macos"))]
        let home = match crate::trial::display()? {
            Some(number) => {
                let home = events.available_monitors().nth(number);
                look = look.with_visible(false);
                Some(home.ok_or("the display the trial was given isn't there")?)
            }
            None => None,
        };
        let window = events.create_window(look).map_err(|e| e.to_string())?;
        #[cfg(all(feature = "trial", target_os = "macos"))]
        if let Some(home) = &home {
            use winit::platform::macos::MonitorHandleExtMacOS as _;
            let scale = home.scale_factor();
            let (at, room) = (
                home.position().to_logical::<f64>(scale),
                home.size().to_logical::<f64>(scale),
            );
            let x = at.x + ((room.width - OWN_SIZE.0) / 2.0).max(0.0);
            let y = at.y + ((room.height - OWN_SIZE.1) / 2.0).max(0.0);
            window.set_outer_position(LogicalPosition::new(x, y));
            locks::windows_trial::stay_on(home.native_id());
        }
        let nowhere = match self.limits.walls {
            true => Some(nowhere::open().map_err(|e| format!("no proxy: {e}"))?),
            false => None,
        };
        // Closed and opened again at once, its last browser may still have the folder.
        let (view, context) = locks::patiently(locks::CLOSING, || self.view(&window, nowhere))?;
        let view = Rc::new(view);
        let to_loop = self.to_loop.clone();
        let tell: locks::TellWindow = Rc::new(move |event| drop(to_loop.send_event(event)));
        let door = Rc::new(RefCell::new(Door::of_the_window()));
        let posted = posted_through(door.clone(), tell.clone());
        let locks = Locks::new(&view, self.limits, &self.web_views, tell, posted)?;
        let page = Page {
            window,
            view,
            locks,
            waits: None,
            loaded: false,
            opened: false,
            unanswered: Rc::default(),
            silence: Silence::default(),
            next_look: Instant::now(),
            door,
            road: Road::default(),
            on_screen: !matches!(self.opens, Opens::Inside(_)),
            inside: None,
            hands: Hands::default(),
            picture: None,
            shrinks: None,
            _context: context,
        };
        page.fill(page.window.inner_size());
        #[cfg(all(feature = "trial", target_os = "macos"))]
        if home.is_some() && page.on_screen {
            page.locks.show_unasked();
        }
        self.page = Some(page);
        match self.opens {
            Opens::Inside(place) => self.go_in(place),
            Opens::Unasked if !quiet => locks::in_dock(true),
            Opens::Unasked | Opens::Window => {}
        }
        Ok(())
    }

    fn view(
        &self,
        window: &Window,
        nowhere: Option<SocketAddr>,
    ) -> Result<(WebView, Option<Box<WebContext>>), String> {
        // A Mac takes the store itself, elsewhere it's the folder.
        let folder = self.store.folder.path.clone();
        let mut context =
            (!cfg!(target_os = "macos")).then(|| Box::new(WebContext::new(Some(folder))));
        let builder = match &mut context {
            Some(context) => WebViewBuilder::new_with_web_context(context),
            None => WebViewBuilder::new(),
        };
        let builder = self.common(builder);
        let mut builder = locks::dress(builder, &self.store, nowhere, self.limits)?;
        if let Some(nowhere) = nowhere {
            builder = builder.with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
                host: nowhere.ip().to_string(),
                port: nowhere.port().to_string(),
            }));
        }
        let view = builder.build_as_child(window).map_err(|e| e.to_string())?;
        Ok((view, context))
    }

    /// What wry can lock by itself, the same on both systems.
    fn common<'a>(&self, builder: WebViewBuilder<'a>) -> WebViewBuilder<'a> {
        let refuse = |what: &'static str| {
            let to_loop = self.to_loop.clone();
            move |detail: String| drop(to_loop.send_event(Event::Refused(what, detail)))
        };
        let (window, download) = (refuse("new-window"), refuse("download"));
        let (permission, leaving) = (refuse("permission"), refuse("leaving"));
        let loaded = self.to_loop.clone();
        let package = self.package.clone();
        let limits = self.limits;
        let policy = limits.walls && limits.policy;
        let open = !limits.has(Wall::Settings);
        builder
            // Else it would bring its whole program to the front.
            .with_focused(!self.limits.quiet && self.opens == Opens::Window)
            .with_devtools(open)
            .with_general_autofill_enabled(open)
            .with_new_window_req_handler(move |url, _| {
                if !limits.has(Wall::NewWindow) {
                    return NewWindowResponse::Allow;
                }
                window(url);
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url, _| {
                if !limits.has(Wall::Download) {
                    return true;
                }
                download(url);
                false
            })
            .with_permission_handler(move |kind| {
                if !limits.has(Wall::Permission) {
                    return PermissionResponse::Default;
                }
                permission(kind.to_string());
                PermissionResponse::Deny
            })
            // On a Mac our own delegate decides this instead, knowing about frames.
            .with_navigation_handler(move |url| {
                let may = page::may_go(&url, true).is_ok() || !limits.has(Wall::Leaving);
                if !may {
                    leaving(url);
                }
                may
            })
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, wry::PageLoadEvent::Finished) {
                    let _ = loaded.send_event(Event::Loaded);
                }
            })
            .with_custom_protocol(page::SCHEME.into(), move |_, request| {
                #[cfg(all(feature = "trial", windows))]
                if let Some(elsewhere) = crate::trial::sent_on(&request) {
                    return elsewhere;
                }
                page::answer(&package, &request, policy)
            })
    }

    /// End with `end`; only the first counts. Said once the page is gone and, if somebody
    /// closed it, all it saved is written: the app may open the game again right then.
    fn end(&mut self, end: End, why: &str) {
        if let Some(page) = self.page.take() {
            // How much, never what: a game's words are in no log.
            let said = page.door.borrow().counts();
            let (_, _, let_go) = page.road.counts();
            if said.refused() > 0 || let_go > 0 {
                eprintln!(
                    "yapp-game: of what the page said, {} went on; refused: {} too long, {} too many, {} not a word of ours; of what it was to hear, {let_go} were let go",
                    said.passed, said.too_long, said.too_many, said.unknown
                );
            }
            if end == End::Closed {
                self.let_it_save(&page);
            }
        }
        if !std::mem::replace(&mut self.ended, true) {
            ended(end, why);
        }
    }

    /// Take the window away at once, but keep the page until what it saved is written. This
    /// waits right here, as when the system quits the program there's no later.
    fn let_it_save(&self, page: &Page) {
        if !page.loaded && !page.opened {
            return;
        }
        // The trial's window is never in front. One that is loses the keys as it hides, and winit
        // holds its word of that back until this is over. A new size does the same.
        #[cfg(feature = "trial")]
        let _ = page.window.request_inner_size(LogicalSize::new(400, 300));
        page.window.set_visible(false);
        let _ = page.view.set_visible(false);
        page.locks.mute(true);
        let saved = Rc::new(Cell::new(false));
        let done = saved.clone();
        page.locks.save(move || done.set(true));
        let latest = Instant::now() + TO_SAVE;
        while !saved.get()
            && Instant::now() < latest
            && locks::size(&page.locks) <= self.limits.max_memory
        {
            locks::turn();
        }
    }

    fn close(&mut self, events: &ActiveEventLoop, end: End, why: &str) {
        self.end(end, why);
        events.exit();
    }

    fn asked(&mut self, events: &ActiveEventLoop, text: &str) {
        match (text.parse(), &mut self.page) {
            (Ok(Ask::Leave), _) => self.close(events, End::Closed, "asked"),
            (Ok(ask), _) => self.go(ask),
            #[cfg(feature = "trial")]
            (Err(()), Some(page)) if text == "talked" => {
                crate::trial::talked(page.door.borrow().counts(), page.road.counts());
            }
            #[cfg(feature = "trial")]
            (Err(()), Some(page)) => crate::trial::asked(text, &page.locks),
            (Err(()), _) => eprintln!("yapp-game: the app asked something unknown"),
        }
    }

    fn go(&mut self, ask: Ask) {
        let Some(page) = &mut self.page else { return };
        // What the page hears waits for nothing of the window's.
        let ask = match ask {
            Ask::Hear(heard) => {
                let lines = page.road.hear(heard);
                return page.hand(lines, &self.to_loop);
            }
            ask => ask,
        };
        if let Some((_, later)) = &mut page.shrinks {
            return later.keep(ask);
        }
        match ask {
            // Inside the app there's no window to show.
            Ask::Show if page.inside.is_none() => {
                page.window.set_minimized(false);
                page.to_the_front(self.limits.quiet);
            }
            Ask::Out => self.go_out(None),
            Ask::In(place) => self.go_in(place),
            Ask::Page(said) => {
                let was_away = page.put_away();
                page.hear(said);
                if was_away && !page.put_away() && page.loaded && !page.opened {
                    self.wait_for_it_to_draw();
                }
            }
            Ask::Show | Ask::Leave | Ask::Hear(_) => {}
        }
    }

    /// Into the app's window, or only to another place in it. The app hears the picture's number
    /// once there's something to see, or that the game is in a window of its own.
    fn go_in(&mut self, place: Place) {
        let limits = self.limits;
        let Some(page) = &mut self.page else { return };
        if page.inside.is_some() {
            page.hear(ToPage::Place(place));
            page.picture = None;
            return self.look_at_the_picture();
        }
        // Not guessed from how far its page has come: one asked out and in again before it
        // may load was on the screen, with the keys.
        let seen = page.on_screen;
        if let Err(why) = locks::fits_inside(limits) {
            return not_inside(&why);
        }
        if page.locks.fills_the_screen() {
            page.window.set_fullscreen(None);
            let mut later = Later::default();
            later.keep(Ask::In(place));
            page.shrinks = Some((Instant::now(), later));
            return;
        }
        page.window.set_minimized(false);
        match Inside::enter(&page.locks, &page.window, place, seen, limits) {
            Ok(inside) => {
                #[cfg(feature = "trial")]
                crate::trial::line(&format!("trial went-in {seen}"));
                page.inside = Some(inside);
                page.on_screen = false;
                // Inside, the app asks about a page that doesn't answer.
                page.locks.ask_busy(false);
                page.picture = None;
                page.waits = page.waits.map(|_| Instant::now());
                page.sound();
                self.look_at_the_picture();
            }
            Err(why) if seen => not_inside(&why),
            Err(why) => self.go_out(Some(&why)),
        }
    }

    /// The window is as large as before again: now it can go where the app wants it.
    fn shrunk(&mut self) {
        let later = self.page.as_mut().and_then(|page| page.shrinks.take());
        for ask in later.into_iter().flat_map(|(_, later)| later) {
            self.go(ask);
        }
    }

    /// Into a window of its own, with the page as it is; `why` if nobody asked for that. Then
    /// it leaves the keys and the front to whatever has them.
    fn go_out(&mut self, why: Option<&str>) {
        let quiet = self.limits.quiet;
        let Some(page) = &mut self.page else { return };
        if let Some(inside) = page.inside.take() {
            page.hands.leave().iter().for_each(|give| inside.give(give));
            inside.leave(&page.window);
        }
        page.sound();
        page.picture = None;
        if !quiet {
            locks::in_dock(true);
        }
        page.locks.show_unasked();
        page.on_screen = true;
        // Somebody was asked about it in the app, and nobody has answered: here it's ours to ask.
        page.locks.ask_busy(page.silence.is_busy());
        match why {
            Some(why) => not_inside(why),
            None => {
                page.to_the_front(quiet);
                say(Tell::OwnWindow);
            }
        }
    }

    /// Tell the app the number of the game's picture, now and when it changes; and give up on
    /// one that doesn't come. One that's put away has time: it's looked at once it's shown.
    fn look_at_the_picture(&mut self) {
        let Some(page) = &mut self.page else { return };
        if (page.shrinks.as_ref()).is_some_and(|(since, _)| since.elapsed() > TO_SHRINK) {
            // Nobody waits for the system's word any more. The window itself is still asked:
            // one that fills the screen yet is never hidden as it is.
            page.shrinks = None;
            page.locks.forget_the_screen();
            return not_inside("its window stays as large as the screen");
        }
        if page.put_away() {
            return;
        }
        if !page.opened {
            return self.look_at_the_wait();
        }
        let Some(inside) = &page.inside else { return };
        match inside.picture() {
            None => self.go_out(Some("its picture has no number")),
            now if now == page.picture => {}
            Some(now) => {
                page.picture = Some(now);
                say(Tell::Picture(now));
            }
        }
    }

    /// Give up on a page that doesn't load, or inside the app doesn't draw.
    fn look_at_the_wait(&mut self) {
        let Some(page) = &self.page else { return };
        let (most, why) = match page.loaded {
            // The system draws no window that's covered, so that says nothing there.
            true if page.inside.is_none() => return,
            true => (TO_DRAW, "the page drew no picture"),
            false => (self.limits.to_load, "the page doesn't finish loading"),
        };
        if page.waits.is_none_or(|since| since.elapsed() <= most) {
            return;
        }
        if page.inside.is_some() {
            self.go_out(Some(why));
        }
        self.opened();
    }

    /// Have the page say when it can be seen.
    fn wait_for_it_to_draw(&self) {
        let Some(page) = &self.page else { return };
        let to_loop = self.to_loop.clone();
        if self.limits.fault != Some(Fault::Drawn) {
            page.locks
                .when_drawn(move || drop(to_loop.send_event(Event::Drawn)));
        }
    }

    /// The page can be seen.
    fn opened(&mut self) {
        let Some(page) = &mut self.page else { return };
        if !std::mem::replace(&mut page.opened, true) {
            page.sound();
            self.look_at_the_picture();
            say(Tell::Opened);
        }
    }

    /// Somebody is asked about a page that doesn't answer, or isn't any more: the app hears
    /// it, and a game with a window of its own asks there. Inside the app it's the app's to ask.
    fn busy(&mut self, busy: bool) {
        let Some(page) = &self.page else { return };
        say(Tell::Busy(busy));
        if page.inside.is_none() {
            page.locks.ask_busy(busy);
            page.give_keys();
        }
    }

    /// Wait, said in this window: the question goes, and the page has until it's given up on.
    fn wait(&self) {
        let Some(page) = &self.page else { return };
        page.locks.ask_busy(false);
        page.give_keys();
    }

    /// The page said something through `yapp`.
    fn posted(&mut self, posted: Posted) {
        let Some(page) = &mut self.page else { return };
        let lines = match posted {
            Posted::Begins => {
                page.road.begins();
                return;
            }
            Posted::Listens => page.road.listens(),
            Posted::Said(said) => return say(Tell::Talk(said)),
        };
        page.hand(lines, &self.to_loop);
    }

    /// Ask about a page that doesn't answer, and end one that never does or grows too big. It
    /// has a process of its own, so this window and the app never wait for it.
    fn look(&mut self, events: &ActiveEventLoop) {
        let limits = self.limits;
        let Some(page) = &mut self.page else { return };
        if page.waits.is_none() || Instant::now() < page.next_look {
            return;
        }
        page.next_look = Instant::now() + LOOK;
        let size = locks::size(&page.locks);
        let looks = page.unanswered.get();
        let patience = match page.loaded {
            true => limits.patience,
            false => limits.patience * LOADS_FOR,
        };
        let verdict = page.silence.look(looks, patience, limits.gives_up);
        let end = if size > limits.max_memory {
            End::TooBig
        } else if verdict == Verdict::Stuck {
            End::Stuck
        } else {
            page.unanswered
                .set(Some(looks.map_or(0, |looks| looks + 1)));
            if looks.is_none() {
                let answered = Answered(page.unanswered.clone());
                page.locks.run("'here'", move |_| answered.now());
            }
            match verdict {
                Verdict::Busy => self.busy(true),
                Verdict::Answers => self.busy(false),
                Verdict::AsBefore | Verdict::Stuck => {}
            }
            return;
        };
        for id in page.locks.pages() {
            locks::end(id);
        }
        self.close(events, end, &format!("{} MB", size >> 20));
    }
}

/// What the web view calls with what a page posted through `yapp`: text, or why it's none.
/// Read at the door right here, so a page that floods fills no queue of ours: only what
/// passed goes on, and that is no more than a page may say.
fn posted_through(door: Rc<RefCell<Door>>, tell: locks::TellWindow) -> locks::Posts {
    Rc::new(move |text: Result<String, Refused>| {
        let mut door = door.borrow_mut();
        match text {
            Ok(text) => {
                if let Some(posted) = door.posted(&text, Instant::now()) {
                    tell(Event::Posted(posted));
                }
            }
            Err(why) => door.refuse(why),
        }
    })
}

/// wry wants callbacks that could move to another thread, though it calls them on this one.
struct Answered(Rc<Cell<Option<u32>>>);
// Safety: made, called and dropped on the main thread only: every web view calls back there.
#[allow(unsafe_code)]
unsafe impl Send for Answered {}

impl Answered {
    fn now(&self) {
        self.0.set(None);
    }
}

impl ApplicationHandler<Event> for Shown {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.page.is_none()
            && !self.ended
            && let Err(why) = self.open(events)
        {
            self.close(events, End::Failed, &why);
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Locked => {
                #[cfg(feature = "trial")]
                if crate::trial::locks_later(&self.to_loop) {
                    return;
                }
                let Some(page) = &mut self.page else { return };
                page.waits = Some(Instant::now());
                if let Err(e) = page.view.load_url(page::START) {
                    self.close(events, End::Failed, &e.to_string());
                }
            }
            Event::Failed(why) => self.close(events, End::Failed, &why),
            Event::Loaded => {
                if let Some(page) = &mut self.page
                    && !std::mem::replace(&mut page.loaded, true)
                {
                    page.unanswered.set(None);
                    page.waits = Some(Instant::now());
                    self.wait_for_it_to_draw();
                }
            }
            Event::Drawn => {
                // One that was put away meanwhile says so again once it's shown.
                if self.page.as_ref().is_some_and(|page| !page.put_away()) {
                    self.opened();
                }
            }
            Event::WindowAgain => self.shrunk(),
            Event::Refused(what, detail) => {
                let plain = detail.chars().filter(|c| !c.is_control());
                let _detail: String = plain.take(200).collect();
                #[cfg(feature = "trial")]
                crate::trial::line(&format!("trial refused {what} {_detail}"));
                // A page can ask as often as it likes: what it asked for isn't logged.
                #[cfg(not(feature = "trial"))]
                let _ = what;
            }
            Event::TooFull(why) => self.close(events, End::TooFull, &why),
            Event::PageEnded => self.close(events, End::Crashed, "the page's process is gone"),
            Event::Leave => self.close(events, End::Closed, "keys"),
            Event::Wait => self.wait(),
            Event::FullScreen(fills) => {
                if let Some(page) = &self.page {
                    let screen = fills.then_some(Fullscreen::Borderless(None));
                    page.window.set_fullscreen(screen);
                    page.locks.filled(fills);
                }
            }
            Event::Posted(posted) => self.posted(posted),
            Event::Taken(bytes) => {
                if let Some(page) = &mut self.page {
                    let lines = page.road.taken(bytes);
                    page.hand(lines, &self.to_loop);
                }
            }
            Event::Asked(text) => self.asked(events, &text),
            Event::AppGone => self.close(events, End::Closed, "the app is gone"),
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.close(events, End::Closed, "closed"),
            WindowEvent::Resized(size) => {
                // Inside the app the place counts, to the part of a point.
                if let Some(page) = &self.page
                    && page.inside.is_none()
                {
                    page.fill(size);
                }
            }
            WindowEvent::Focused(true) => {
                if let Some(page) = &self.page {
                    page.give_keys();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        self.look_at_the_picture();
        self.look(events);
        events.set_control_flow(ControlFlow::WaitUntil(Instant::now() + LOOK));
    }

    /// Also when the system's menu quits the program.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.end(End::Closed, "quit");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_app_asks_is_read_line_by_line_up_to_its_end() {
        let mut from: &[u8] = b"show\n\nleave\nhalf a li";
        let lines: Vec<_> = std::iter::from_fn(|| next_line(&mut from)).collect();
        assert_eq!(lines, ["show", "", "leave"]);
    }

    #[test]
    fn a_line_longer_than_any_the_app_says_is_the_end() {
        let long = "x".repeat(LONGEST_LINE as usize);
        let asked = format!("{long}\nleave\n");
        let mut from = asked.as_bytes();
        assert_eq!(next_line(&mut from), None);
        // One that just fits is a line.
        assert_eq!(
            next_line(&mut &asked.as_bytes()[1..]).as_deref(),
            Some(&long[1..])
        );
    }
}
