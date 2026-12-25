//! The app without a window: the real client against a real server, driven by a file of
//! steps and photographed (docs/testing-on-screen.md, "Without a window").
//!
//! [`Hands`] stands in for the system, and nothing is started here that would reach past the
//! window: no icon by the clock, no shortcuts that work in other apps, no updates, no
//! capture of the screen, no games or terminals, which are programs of their own. Calls have
//! no devices ([`crate::HAS_DEVICES`]).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Pixels, Point, px, size};
use yapp_client_core::TokenStore;

use crate::bridge::Source;
use crate::root::Root;
use hands::Hands;
use steps::{At, Step};

mod hands;
mod steps;
#[cfg(test)]
mod tests;

/// After each step: what it set off has begun, and short moves are over.
const SETTLE: Duration = Duration::from_millis(400);
/// The picture of where a step failed.
const STOPPED: &str = "stopped.png";

/// Does what the file at `steps` says, with its pictures in the folder `out`.
pub fn run(steps: &Path, out: &Path) -> Result<(), String> {
    // Nobody calls here, and of calls there's most to say.
    crate::log_to_stderr("warn,libwebrtc=off,http_client=off");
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
    let servers = crate::servers::Servers::new(Some(server), told("YAPP_DATA_DIR")?.into())
        .keeping_sessions_in(TokenStore::File)
        .calling_with(Arc::new(engine));
    Ok(Source::Live { servers })
}

struct Looking<'a> {
    hands: Hands<Root>,
    out: &'a Path,
}

impl Looking<'_> {
    fn step(&mut self, step: &Step) -> Result<(), String> {
        let hands = &mut self.hands;
        match step {
            Step::Size(size) => hands.resize(*size),
            Step::Appearance(choice) => {
                hands.update(|_, _, cx| crate::appearance::choose(*choice, cx))?
            }
            Step::Open(channel) => self.open(channel)?,
            Step::Click(press, at) => {
                let at = self.place(at)?;
                self.hands.click(*press, at);
            }
            Step::Move(at) => {
                let at = self.place(at)?;
                self.hands.point_at(at);
            }
            Step::Scroll(at, by) => hands.scroll(*at, *by),
            Step::Keys(keys) => keys.iter().for_each(|key| hands.key(key.clone())),
            Step::Type(words) => hands.type_out(words),
            Step::Press(name) => hands.press(name)?,
            Step::Wait(time) => {
                hands.live(*time);
                return Ok(());
            }
            Step::Until(words) => {
                let there = hands.wait_for(|hands| hands.says(words).then_some(()));
                there.ok_or_else(|| format!("{words:?} never came"))?;
            }
            Step::Names => {
                let names = hands.names();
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
                return Ok(());
            }
            Step::Picture(name) => return self.picture(name),
        }
        self.hands.live(SETTLE);
        Ok(())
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

    fn place(&mut self, at: &At) -> Result<Point<Pixels>, String> {
        match at {
            At::Point(at) => Ok(*at),
            At::Selector(name) => {
                let middle = self.hands.middle_of(name);
                middle.ok_or_else(|| format!("there's no @{name}"))
            }
        }
    }

    fn picture(&mut self, name: &str) -> Result<(), String> {
        let saved = self.hands.picture()?.save(self.out.join(name));
        saved.map_err(|e| format!("{name}: {e}"))
    }
}
