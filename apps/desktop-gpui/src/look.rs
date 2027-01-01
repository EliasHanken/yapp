//! The app without a window: the real client against a real server, driven by a file of
//! steps and photographed (docs/testing-on-screen.md, "Without a window").
//!
//! [`Hands`] stands in for the system, and nothing is started here that would reach past the
//! window: no icon by the clock, no shortcuts that work in other apps, no updates, no
//! capture of the screen, no games or terminals, which are programs of their own (who plays
//! what can be pretended, and `YAPP_LOOK_GAMES` names a program to stand in for the window). Calls have no devices ([`crate::HAS_DEVICES`]).

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Pixels, Point, px, size};
use yapp_client_core::TokenStore;

use crate::bridge::Source;
use crate::root::Root;
use crate::shell::Shell;
use hands::{FRAME, Hands};
use steps::{At, Step};

mod call;
mod desktop;
mod games;
mod hands;
mod steps;
#[cfg(test)]
mod tests;

/// After each step: what it set off has begun, and short moves are over.
const SETTLE: Duration = Duration::from_millis(400);
/// The picture of where a step failed.
const STOPPED: &str = "stopped.png";

thread_local! {
    /// How long taking frames one by one has taken beyond the time that passed for the app.
    static HELD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// The time by which the app tells what just moved: it stands still while a frame is
/// photographed, which takes longer than a movement.
pub(crate) fn time() -> Instant {
    Instant::now() - HELD.get()
}

/// Does what the file at `steps` says, with its pictures in the folder `out`.
pub fn run(steps: &Path, out: &Path) -> Result<(), String> {
    // Nobody calls here, and of calls there's most to say.
    crate::logs::start("warn,libwebrtc=off,http_client=off");
    let text = std::fs::read_to_string(steps).map_err(|e| format!("{}: {e}", steps.display()))?;
    let steps = steps::read(&text)?;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let source = source()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let jobs = crate::job::Jobs::on(rt.handle());
    let (_, links) = tokio::sync::mpsc::unbounded_channel();
    let text = gpui_platform::current_platform(true).text_system();
    let hands = Hands::on(text, size(px(1200.0), px(800.0)), |window, cx| {
        if std::env::var_os("YAPP_LOOK_NO_POP_OUT").is_none() {
            desktop::install(cx);
        }
        if let Source::Live { servers } = &source {
            crate::panel_helper::install(servers.data_dir().to_owned(), cx);
            cx.set_global(crate::call_question::kept::Kept::in_dir(servers.data_dir()));
            if let Some(program) = std::env::var_os("YAPP_LOOK_GAMES") {
                crate::games::stand_in(program.into(), servers.data_dir().to_owned(), cx);
            }
        }
        cx.new(|cx| Root::new(jobs, source, None, links, window, cx).without_codes())
    })?;
    let mut looking = Looking { hands, out };
    for (line, step) in steps {
        if let Err(e) = looking.step(&step) {
            let left = match looking.picture(STOPPED) {
                Ok(()) => format!("{STOPPED} shows how it was then"),
                Err(e) => e,
            };
            return Err(format!("line {line}: {e} ({left})"));
        }
    }
    Ok(())
}

/// The server and the account to look with, both a throwaway's: neither has a default.
fn source() -> Result<Source, String> {
    let told = |name: &str| std::env::var(name).map_err(|_| format!("{name} isn't set"));
    let server = yapp_client_core::server_address::read(&told("YAPP_SERVER")?);
    let server = server.map_err(|e| format!("YAPP_SERVER: {e}"))?;
    let engine = crate::bridge::silent_engine().with_share_ear(crate::dev_screen::meter());
    // Drawn ones and made-up programs, never this computer's.
    let drawn = std::env::var(crate::dev_screen::VAR).ok();
    let engine = match crate::dev_screen::mode(drawn.as_deref())? {
        Some(crate::dev_screen::Mode::Real) => {
            return Err(format!("{}=real isn't for looking", crate::dev_screen::VAR));
        }
        Some(mode) => engine.with_screens(mode.screens()),
        None => engine,
    };
    // The drawn camera, which is there anyway, as it's asked to behave.
    let camera = std::env::var(crate::dev_camera::VAR).ok();
    let engine = match crate::dev_camera::mode(camera.as_deref())? {
        Some(mode) => engine.with_cameras(Arc::new(crate::dev_camera::DevCamera::new(mode))),
        None => engine,
    };
    let servers = crate::servers::Servers::new(Some(server), told("YAPP_DATA_DIR")?.into())
        .keeping_sessions_in(TokenStore::File)
        .calling_with(Arc::new(engine));
    let servers = crate::bridge::as_tried(servers, |name| std::env::var(name).ok())?;
    Ok(Source::Live {
        servers: Box::new(servers),
    })
}

struct Looking<'a> {
    hands: Hands<Root>,
    out: &'a Path,
}

impl Looking<'_> {
    fn step(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Wait(time) => {
                self.hands.live(*time);
                return Ok(());
            }
            Step::Names => {
                self.names();
                return Ok(());
            }
            Step::Picture(name) => return self.picture(name),
            Step::Desktop(name) => return self.desktop(name),
            Step::Frames(name, count, step) => {
                self.act(step)?;
                let digits = count.to_string().len();
                let mut last = Instant::now();
                for n in 1..=*count {
                    self.picture(&format!("{name}-{n:0digits$}.png"))?;
                    let took = last.elapsed();
                    last += took;
                    HELD.set(HELD.get() + took.saturating_sub(FRAME));
                    self.hands.frame();
                }
            }
            step => self.act(step)?,
        }
        self.hands.live(SETTLE);
        Ok(())
    }

    /// Does `step` to the app, and leaves it as it is right then.
    fn act(&mut self, step: &Step) -> Result<(), String> {
        let hands = &mut self.hands;
        match step {
            Step::Size(size) => hands.resize(*size),
            Step::Appearance(choice) => {
                hands.update(|_, _, cx| crate::appearance::choose(*choice, cx))?
            }
            Step::Open(channel) => self.open(channel)?,
            Step::Call(call) => call::make_up(hands, *call)?,
            Step::Click(press, at) => {
                let at = self.place(at)?;
                self.hands.click(*press, at);
            }
            Step::Move(at) => {
                let at = self.place(at)?;
                self.hands.point_at(at);
            }
            Step::Hold(at) => {
                let at = self.place(at)?;
                self.hands.hold(at);
            }
            Step::LetGo => hands.let_go()?,
            Step::Scroll(at, by) => {
                hands.inside(*at)?;
                hands.scroll(*at, *by);
            }
            Step::Keys(keys) => hands.keys(keys),
            Step::Type(words) => hands.type_out(words),
            Step::Press(name) => hands.press(name)?,
            Step::Until(words) => {
                let there = hands.wait_for(|hands| hands.says(words).then_some(()));
                there.ok_or_else(|| format!("{words:?} never came"))?;
            }
            Step::Playing(tables) => self.in_chat(|shell, cx| games::seat(shell, tables, cx))?,
            Step::Cards(cards) => self.in_chat(|shell, cx| games::cards(shell, cards, cx))?,
            Step::Yours(game, how) => {
                self.in_chat(|shell, cx| games::yours(shell, game, *how, cx))?
            }
            Step::GamesInside => self.in_chat(|_, cx| {
                crate::games::pretend_inside(cx);
                Ok(())
            })?,
            Step::NoGames => self.in_chat(|_, cx| {
                crate::games::pretend_none(cx);
                Ok(())
            })?,
            Step::PicturesCome => self.in_chat(|shell, cx| {
                call::pictures_come(shell, cx);
                Ok(())
            })?,
            Step::CallOver => call::over(hands)?,
            Step::Wait(_)
            | Step::Names
            | Step::Picture(_)
            | Step::Desktop(_)
            | Step::Frames(..) => {
                unreachable!("nothing done to the app")
            }
        }
        Ok(())
    }

    /// Prints what a screen reader finds.
    fn names(&mut self) {
        let names = self.hands.names();
        for node in names.nodes {
            let keys = match names.focus.as_ref() == Some(&node.key) {
                true => " (has the keys)",
                false => "",
            };
            let said = [node.label, node.value, node.description];
            let said: Vec<_> = said.into_iter().flatten().collect();
            if !said.is_empty() {
                println!("{}: {}{keys}", node.role, said.join(" | "));
            }
        }
    }

    /// Opens the channel called `name`, once the chat is there and has it.
    fn open(&mut self, name: &str) -> Result<(), String> {
        let opened = self.hands.wait_for(|hands| {
            let open = |root: &mut Root, _: &mut _, cx: &mut gpui::Context<Root>| {
                let shell = root.chat()?.clone();
                let workspaces = shell.read(cx).client.workspaces().ok()?;
                let mut channels = workspaces.into_iter().flat_map(|w| w.channels);
                let channel = channels.find(|c| c.name == name)?.id;
                shell.update(cx, |shell, cx| shell.select_channel(channel, cx));
                Some(())
            };
            hands.update(open).ok().flatten()
        });
        opened.ok_or_else(|| format!("there's no #{name}"))
    }

    /// Do `f` in the open chat.
    fn in_chat(
        &mut self,
        f: impl FnOnce(&mut Shell, &mut gpui::Context<Shell>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.hands.update(|root, _, cx| {
            let shell = root.chat().ok_or("the chat isn't open yet")?.clone();
            shell.update(cx, |shell, cx| {
                f(shell, cx)?;
                cx.notify();
                Ok(())
            })
        })?
    }

    fn place(&mut self, at: &At) -> Result<Point<Pixels>, String> {
        match at {
            At::Point(at) => self.hands.inside(*at).map(|()| *at),
            At::Selector(name) => self.hands.middle_of(name),
        }
    }

    /// The made-up display with the popped-out tiles where they stand on it.
    fn desktop(&mut self, name: &str) -> Result<(), String> {
        let mut screen = desktop::empty();
        for (window, at) in self.hands.update(|_, _, cx| desktop::tiles(cx))? {
            desktop::put(&mut screen, &self.hands.picture_of(window)?, at);
        }
        let saved = screen.save(self.out.join(name));
        saved.map_err(|e| format!("{name}: {e}"))
    }

    fn picture(&mut self, name: &str) -> Result<(), String> {
        call::keep_up(&mut self.hands);
        let saved = self.hands.picture()?.save(self.out.join(name));
        saved.map_err(|e| format!("{name}: {e}"))
    }
}
