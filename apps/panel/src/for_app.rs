//! `yapp-panel` as YAPP itself starts it, for somebody who pressed Start there
//! ([`yapp_helper_program::talk`]). There's no terminal: nobody can be asked here, so YAPP asks
//! before, and what it says on the input is all that's done.

use std::io::{BufRead as _, BufReader, Read as _, Write as _, stdin, stdout};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};
use yapp_helper_program::talk::{Found, FoundLink, Go, LONGEST, Looked, Over, Tell};
use yapp_server_address::read_with_path;

use crate::computer::{self, Computer};
use crate::contract::Kind;
use crate::folder::{self, Panel};
use crate::link::{self, Busy, Folder, Link};
use crate::process::Interrupts;
use crate::program::Stop;
use crate::run::{Ended, Tells, Token, Way, Window, keep_going};
use crate::terminal_safe;
use crate::tokens::Tokens;

/// YAPP was started again right after it closed: the helper from before still ends its program.
const FOR_THE_LAST_ONE: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// What's in `folder`. Nothing of it is started.
pub fn look(folder: &Path) -> ExitCode {
    let looked: Looked = found(folder, &Here::this()).map_err(|e| terminal_safe(&format!("{e:#}")));
    say(&looked);
    ExitCode::SUCCESS
}

/// This computer, and the helper's own folder on it.
struct Here {
    computer: Computer,
    own: Option<PathBuf>,
}

impl Here {
    fn this() -> Here {
        Here {
            computer: Computer::this(),
            own: computer::own_folder(),
        }
    }

    fn has_linked(&self, folder: &Path, link: &Link) -> bool {
        let tokens = self.own.as_deref().map(Tokens::in_own);
        link::is_from_here(folder, link, &self.computer, tokens.as_ref())
    }
}

/// How it ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// YAPP said so, or is gone.
    Stopped,
    /// It may work the next time.
    Broke,
    /// It wouldn't.
    Over(Over),
}

fn found(folder: &Path, here: &Here) -> Result<Found> {
    let panel = panel_in(folder)?;
    // One that can't be read is linked anew.
    let link = link::of(folder).ok().flatten();
    Ok(Found {
        is_bot: panel.kind == Kind::Bot,
        run: panel.run,
        link: link.map(|link| FoundLink {
            here: here.has_linked(folder, &link),
            server: link.server.to_string(),
            installation: link.installation_id.to_string(),
        }),
        computer: here.computer.name.clone(),
    })
}

fn panel_in(folder: &Path) -> Result<Panel> {
    if !folder.is_dir() {
        bail!("The folder {} isn't there any more.", folder.display());
    }
    match folder::missing_in(folder) {
        Some(why) => bail!(why),
        None => {
            let panel = Panel::in_folder(folder)?;
            // YAPP asks before it starts a program, and doesn't know yet that there may be two.
            if panel.game.is_some() {
                bail!(
                    "There's a game beside the panel in this folder, and YAPP can't start that yet. \
                     Start it in a terminal, with the line from YAPP."
                );
            }
            Ok(panel)
        }
    }
}

/// Keep what's in `folder` going, as the input says, until that closes.
pub async fn run(folder: &Path) -> ExitCode {
    let tell: Tells = Arc::new(|tell| say(&tell));
    let hears = Arc::clone(&tell);
    let window = Window {
        out: Arc::new(move |text| {
            for line in text.lines() {
                hears(Tell::Says(terminal_safe(line)));
            }
        }),
        app: Some(Arc::clone(&tell)),
    };
    let (go, closed) = told();
    let kept = async {
        let go = go.await.context("YAPP didn't say what to start")??;
        keep(folder, go, closed, Here::this(), window.clone()).await
    };
    let end = kept.await.unwrap_or_else(|e| {
        (window.out)(format!("{e:#}"));
        End::Over(Over::Said)
    });
    match end {
        End::Stopped => return ExitCode::SUCCESS,
        // The app starts it again.
        End::Broke => {}
        End::Over(over) => tell(Tell::Over(over)),
    }
    ExitCode::FAILURE
}

/// Do what `go` says until it's `closed`, or it can't go on.
async fn keep(
    folder: &Path,
    go: Go,
    closed: oneshot::Receiver<()>,
    here: Here,
    window: Window,
) -> Result<End> {
    let panel = panel_in(folder)?;
    if panel.run != go.run || (panel.kind == Kind::Bot) != go.is_bot {
        return Ok(End::Over(Over::Changed));
    }
    let waits = Instant::now();
    let held = loop {
        match Folder::hold(folder, here.computer.clone()) {
            Err(e) if e.is::<Busy>() && waits.elapsed() < FOR_THE_LAST_ONE => {
                sleep(LOOK_AGAIN).await;
            }
            Err(e) if e.is::<Busy>() => return Ok(End::Over(Over::Busy)),
            held => break held?.with_token_in(here.own.as_deref()),
        }
    };
    let server = read_with_path(&go.server).map_err(|e| anyhow!("{e}"))?;
    let link = held.link().unwrap_or_default();
    let is_its = |link: &Link| link.installation_id.to_string() == go.installation;
    let way = match (&go.code, link) {
        (Some(_), Some(other)) if !is_its(&other) && held.may_still_work(&other).await => bail!(
            "This folder keeps \"{}\" going already. Choose the folder that your AI made for \
             this one.",
            other.name
        ),
        (Some(code), _) => Way::Anew(&server, code),
        (None, Some(link))
            if is_its(&link) && link.server == server && here.has_linked(folder, &link) =>
        {
            Way::On(link, Token::Moves)
        }
        (None, _) => bail!("This folder isn't linked to it any more. Press Start to link it."),
    };
    let mut interrupts = Interrupts::new()?;
    let stop = Stop::of_all();
    let going = keep_going(folder, &panel, &held, way, window, &stop);
    let mut closed = Some(closed);
    let told_to_stop = async || match closed.take() {
        Some(closed) => tokio::select! {
            _ = closed => {}
            () = interrupts.next() => {}
        },
        // The program has its moment, unless somebody is in a hurry.
        None => interrupts.next().await,
    };
    Ok(match stop.or(going, told_to_stop).await.transpose()? {
        Some(Ended::NotLinked(_) | Ended::ForGood) => End::Over(Over::Said),
        Some(Ended::Broke) => End::Broke,
        None => End::Stopped,
    })
}

/// What the input says to start, and when it closes. On a thread of its own, which nothing waits
/// for: a read can't be given up.
fn told() -> (oneshot::Receiver<Result<Go>>, oneshot::Receiver<()>) {
    let (go, told) = oneshot::channel();
    let (closes, closed) = oneshot::channel();
    std::thread::spawn(move || {
        let mut input = BufReader::new(stdin());
        let mut line = Vec::new();
        let read = (&mut input)
            .take(LONGEST as u64)
            .read_until(b'\n', &mut line);
        // Without the line itself: it holds the code.
        let read = read.map_err(anyhow::Error::from).and_then(|_| {
            serde_json::from_slice(&line).map_err(|_| anyhow!("YAPP said something else"))
        });
        let _ = go.send(read);
        // Nothing more is said.
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        let _ = closes.send(());
    });
    (told, closed)
}

/// To the app, as a line. It may be gone: then the input closes too.
fn say(what: &impl serde::Serialize) {
    let mut out = stdout().lock();
    if let Ok(line) = serde_json::to_string(what) {
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
