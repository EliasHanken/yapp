//! The window itself, and what ends it.

use std::cell::Cell;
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
use winit::window::{Window, WindowId, WindowLevel};
use wry::{
    NewWindowResponse, PermissionResponse, ProxyConfig, ProxyEndpoint, Rect, WebContext, WebView,
    WebViewBuilder,
};
use yapp_web_game::link::inside::{PictureId, Place, ToPage};
use yapp_web_game::link::{Ask, End, LONGEST_ASK, Play, StoreId, TO_LEAVE, Tell};
use yapp_web_game::package::{Error, Package};
use yapp_web_game::page::RULES;

use crate::hands::Hands;
use crate::locks::{self, Inside, Locks, Store};
use crate::{ended, kept, nowhere, page, say};

/// How often the window looks at its page: does it answer, and how big is it?
const LOOK: Duration = Duration::from_millis(250);
/// How many looks in a row the page may leave without an answer: 5 seconds. Looks and not a
/// clock, as a clock may go on while the computer sleeps.
const PATIENCE: u32 = 20;
/// How much memory the game may take: the page, what the web view keeps for it in processes of
/// its own (a page's Blobs aren't in the page's), and this window.
const MAX_MEMORY: u64 = 1024 * 1024 * 1024;

/// How long a page may stay, unseen, until what it saved is written. WebKit writes by itself
/// half a second after a save, so this is enough even where asking it to fails. A page that
/// hangs, or never stops saving, gets no longer.
const TO_SAVE: Duration = Duration::from_secs(2);
const _: () = assert!(TO_SAVE.as_millis() < TO_LEAVE.as_millis());

/// How long after it has loaded a page may take to draw its first picture for the app. Then
/// the game gets a window of its own.
const TO_DRAW: Duration = Duration::from_secs(2);

/// The size of a window of its own, in points.
pub const OWN_SIZE: (f64, f64) = (900.0, 700.0);

/// The walls and limits as this window has them. A release has only [`Limits::ours`].
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub walls: bool,
    /// The page's policy, which is one of the walls.
    pub policy: bool,
    pub patience: u32,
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
    pub const fn ours() -> Limits {
        Limits {
            walls: true,
            policy: true,
            patience: PATIENCE,
            max_memory: MAX_MEMORY,
            max_kept: kept::MOST_ON_DISK,
            quiet: false,
            any_system: false,
            fault: None,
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
    /// Something the page wanted and didn't get: what, and a detail.
    Refused(&'static str, String),
    /// The page's process is gone.
    PageEnded,
    /// The game kept too much: what of.
    TooFull(String),
    /// The keys that close a window were pressed.
    Leave,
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
    if let Err((end, why)) = locks::fits_here() {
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
    let inside = play.inside.filter(|_| match locks::fits_inside(limits) {
        Ok(()) => true,
        Err(why) => {
            not_inside(&why);
            false
        }
    });
    let events = locks::event_loop(limits, inside.is_some());
    let to_loop = events.create_proxy();
    let full = to_loop.clone();
    (store.folder.clone()).watch(limits.max_kept, move |why| {
        let _ = full.send_event(Event::TooFull(why));
    });
    hear_the_app(to_loop.clone());
    let mut shown = Shown {
        limits,
        name: play.name,
        store,
        package: Arc::new(package),
        to_loop,
        starts_inside: inside,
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
    loaded: bool,
    /// Looks since the page was asked something it hasn't answered.
    unanswered: Rc<Cell<Option<u32>>>,
    next_look: Instant,
    /// While the game is inside the app.
    inside: Option<Inside>,
    hands: Hands,
    /// The picture the app shows.
    picture: Option<PictureId>,
    /// Since when the page is waited for to draw. `None` once the app heard it's there.
    draws_since: Option<Instant>,
    opened: bool,
    /// Where it goes as soon as its window isn't the whole screen any more.
    goes_in: Option<Place>,
    // Windows: must outlive the web view.
    _context: Option<Box<WebContext>>,
}

impl Page {
    /// Something for the page of a game inside the app.
    fn hear(&mut self, said: ToPage, quiet: bool) {
        let Some(inside) = &self.inside else { return };
        for give in self.hands.take(said.clone()) {
            inside.give(&give);
        }
        match said {
            ToPage::Place(place) => inside.place(place),
            ToPage::Shown(shown) => {
                inside.shown(shown);
                self.locks.mute(quiet || !shown);
            }
            ToPage::Keys(has) => inside.keys(has),
            ToPage::Key(_) | ToPage::Mouse(_) | ToPage::Scroll(_) => {}
        }
    }

    fn fill(&self, window: PhysicalSize<u32>) {
        let size = window.to_logical::<u32>(self.window.scale_factor());
        // Only fails for a view that is already gone.
        let _ = self.view.set_bounds(Rect {
            position: LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(size.width, size.height).into(),
        });
    }
}

struct Shown {
    limits: Limits,
    name: String,
    store: Store,
    package: Arc<Package>,
    to_loop: EventLoopProxy<Event>,
    /// The place in the app it opens in, if it does.
    starts_inside: Option<Place>,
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
            .with_active(!quiet);
        if self.starts_inside.is_some() {
            // Nothing of it ever shows on the screen.
            look = look.with_visible(false).with_active(false);
        }
        if quiet {
            look = look.with_window_level(WindowLevel::AlwaysOnBottom);
        }
        let window = events.create_window(look).map_err(|e| e.to_string())?;
        let nowhere = match self.limits.walls {
            true => Some(nowhere::open().map_err(|e| format!("no proxy: {e}"))?),
            false => None,
        };
        // Closed and opened again at once, its last browser may still have the folder.
        let (view, context) = locks::patiently(locks::CLOSING, || self.view(&window, nowhere))?;
        let view = Rc::new(view);
        let to_loop = self.to_loop.clone();
        let tell = Rc::new(move |event| drop(to_loop.send_event(event)));
        let locks = Locks::new(&view, self.limits, tell)?;
        let page = Page {
            window,
            view,
            locks,
            loaded: false,
            unanswered: Rc::default(),
            next_look: Instant::now(),
            inside: None,
            hands: Hands::default(),
            picture: None,
            draws_since: None,
            opened: false,
            goes_in: None,
            _context: context,
        };
        page.fill(page.window.inner_size());
        self.page = Some(page);
        if let Some(place) = self.starts_inside {
            self.go_in(place);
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
        let policy = self.limits.walls && self.limits.policy;
        builder
            // Else it would bring its whole program to the front.
            .with_focused(!self.limits.quiet && self.starts_inside.is_none())
            .with_devtools(false)
            .with_general_autofill_enabled(false)
            .with_new_window_req_handler(move |url, _| {
                window(url);
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url, _| {
                download(url);
                false
            })
            .with_permission_handler(move |kind| {
                permission(kind.to_string());
                PermissionResponse::Deny
            })
            // On a Mac our own delegate decides this instead, knowing about frames.
            .with_navigation_handler(move |url| {
                let may = page::may_go(&url, true).is_ok();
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
                page::answer(&package, &request, policy)
            })
    }

    /// End with `end`; only the first counts. Said once the page is gone and, if somebody
    /// closed it, all it saved is written: the app may open the game again right then.
    fn end(&mut self, end: End, why: &str) {
        if let Some(page) = self.page.take()
            && end == End::Closed
        {
            self.let_it_save(&page);
        }
        if !std::mem::replace(&mut self.ended, true) {
            ended(end, why);
        }
    }

    /// Take the window away at once, but keep the page until what it saved is written. This
    /// waits right here, as when the system quits the program there's no later.
    fn let_it_save(&self, page: &Page) {
        if !page.loaded {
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
            // Inside the app there's no window to show.
            (Ok(Ask::Show), Some(page)) if page.inside.is_none() => {
                page.window.set_minimized(false);
                page.window.focus_window();
            }
            (Ok(Ask::Out), _) => self.go_out(None),
            (Ok(Ask::In(place)), _) => self.go_in(place),
            (Ok(Ask::Page(said)), Some(page)) => page.hear(said, self.limits.quiet),
            (Ok(Ask::Show | Ask::Page(_)), _) => {}
            #[cfg(feature = "trial")]
            (Err(()), Some(page)) => crate::trial::asked(text, &page.locks),
            (Err(()), _) => eprintln!("yapp-game: the app asked something unknown"),
        }
    }

    /// Into the app's window, or only to another place in it. The app hears the picture's number
    /// once there's something to see, or that the game is in a window of its own.
    fn go_in(&mut self, place: Place) {
        let limits = self.limits;
        let Some(page) = &mut self.page else { return };
        page.goes_in = None;
        if page.inside.is_some() {
            page.hear(ToPage::Place(place), limits.quiet);
            page.picture = None;
            return self.look_at_the_picture();
        }
        if page.window.fullscreen().is_some() {
            page.window.set_fullscreen(None);
            page.goes_in = Some(place);
            return;
        }
        page.window.set_minimized(false);
        let seen = self.starts_inside.take().is_none();
        let entered = locks::fits_inside(limits)
            .and_then(|()| Inside::enter(&page.locks, &page.window, place, seen, limits));
        match entered {
            Ok(inside) => {
                page.inside = Some(inside);
                page.picture = None;
                self.look_at_the_picture();
            }
            Err(why) if seen => not_inside(&why),
            Err(why) => self.go_out(Some(&why)),
        }
    }

    /// Into a window of its own, with the page as it is; `why` if nobody asked for that.
    fn go_out(&mut self, why: Option<&str>) {
        let quiet = self.limits.quiet;
        let Some(page) = &mut self.page else { return };
        page.goes_in = None;
        if let Some(inside) = page.inside.take() {
            page.hands
                .let_go()
                .iter()
                .for_each(|give| inside.give(give));
            inside.leave(&page.window);
        }
        page.window.set_visible(true);
        if !quiet {
            page.locks.mute(false);
            locks::in_dock(true);
            page.window.focus_window();
        }
        page.picture = None;
        match why {
            Some(why) => not_inside(why),
            None => say(Tell::OwnWindow),
        }
    }

    /// Tell the app the number of the game's picture, now and when it changes; and give up on
    /// one that doesn't come.
    fn look_at_the_picture(&mut self) {
        let Some(page) = &mut self.page else { return };
        if let Some(place) = page.goes_in
            && page.window.fullscreen().is_none()
        {
            return self.go_in(place);
        }
        let Some(inside) = &page.inside else { return };
        if !page.opened {
            if page
                .draws_since
                .is_some_and(|since| since.elapsed() > TO_DRAW)
            {
                self.go_out(Some("the page drew no picture"));
                self.opened();
            }
            return;
        }
        match inside.picture() {
            None => self.go_out(Some("its picture has no number")),
            now if now == page.picture => {}
            Some(now) => {
                page.picture = Some(now);
                say(Tell::Picture(now));
            }
        }
    }

    /// The page can be seen.
    fn opened(&mut self) {
        let Some(page) = &mut self.page else { return };
        if !std::mem::replace(&mut page.opened, true) {
            self.look_at_the_picture();
            say(Tell::Opened);
        }
    }

    /// End a page that hangs or grows too big. It has a process of its own, so this window and
    /// the app never wait for it.
    fn look(&mut self, events: &ActiveEventLoop) {
        let limits = self.limits;
        let Some(page) = &mut self.page else { return };
        if !page.loaded || Instant::now() < page.next_look {
            return;
        }
        page.next_look = Instant::now() + LOOK;
        let size = locks::size(&page.locks);
        let looks = page.unanswered.get();
        let end = if size > limits.max_memory {
            End::TooBig
        } else if looks.is_some_and(|looks| looks >= limits.patience) {
            End::Stuck
        } else {
            page.unanswered
                .set(Some(looks.map_or(0, |looks| looks + 1)));
            if looks.is_none() {
                let answered = Answered(page.unanswered.clone());
                page.locks.run("'here'", move |_| answered.now());
            }
            return;
        };
        for id in page.locks.pages() {
            locks::end(id);
        }
        self.close(events, end, &format!("{} MB", size >> 20));
    }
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
                let Some(page) = &self.page else { return };
                if let Err(e) = page.view.load_url(page::START) {
                    self.close(events, End::Failed, &e.to_string());
                }
            }
            Event::Failed(why) => self.close(events, End::Failed, &why),
            Event::Loaded => {
                let to_loop = self.to_loop.clone();
                if let Some(page) = &mut self.page
                    && !std::mem::replace(&mut page.loaded, true)
                {
                    page.draws_since = Some(Instant::now());
                    let drawn = move || drop(to_loop.send_event(Event::Drawn));
                    if self.limits.fault != Some(Fault::Drawn) {
                        page.locks.when_drawn(drawn);
                    }
                }
            }
            Event::Drawn => self.opened(),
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
            Event::Asked(text) => self.asked(events, &text),
            Event::AppGone => self.close(events, End::Closed, "the app is gone"),
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.close(events, End::Closed, "closed"),
            WindowEvent::Resized(size) => {
                if let Some(page) = &self.page {
                    page.fill(size);
                }
            }
            // The keys go to the game, not to the frame round it.
            WindowEvent::Focused(true) => {
                if let Some(page) = &self.page {
                    let _ = page.view.focus();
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
