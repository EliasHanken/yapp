//! Where `yapp-term` finds the app. It listens as long as the app runs, also outside a
//! call and before anyone signed in, so that whoever runs `yapp-term` then is told what to
//! do and not that YAPP isn't open.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{App, Global};
use yapp_client_core::ClientHandle;
use yapp_terminal::local::{self, Listener, Tell, Terminal, Why};

/// Until listening is tried again after it failed.
const AGAIN: Duration = Duration::from_secs(10);

/// Who is asked about a terminal: the account signed in now.
#[derive(Clone, Default)]
struct Door(Arc<Mutex<Option<ClientHandle>>>);

impl Global for Door {}

impl Door {
    fn take_in(&self, terminal: Terminal) {
        let client = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match client {
            Some(client) => client.offer_terminal(terminal),
            None => {
                let _ = terminal.tell(Tell::Refused { why: Why::NoCall });
            }
        }
    }
}

/// Listens in `data`, the app's data folder, until the app ends.
pub(crate) fn open(data: PathBuf, cx: &mut App) {
    let door = Door::default();
    cx.set_global(door.clone());
    let listens_in = data.clone();
    cx.on_app_quit(move |_| {
        local::leave(&listens_in);
        async {}
    })
    .detach();
    let started = std::thread::Builder::new()
        .name("yapp-terminal-door".into())
        .spawn(move || {
            loop {
                let ended = Listener::bind(&data).and_then(|listener| {
                    loop {
                        door.take_in(listener.accept()?);
                    }
                });
                // Never comes back otherwise.
                if let Err::<(), _>(e) = ended {
                    log::warn!("terminals can't be shared for now: {e}");
                }
                std::thread::sleep(AGAIN);
            }
        });
    if let Err(e) = started {
        log::warn!("terminals can't be shared: {e}");
    }
}

/// Terminals ask `client` from now on; without one they are turned away.
pub(crate) fn leads_to(client: Option<ClientHandle>, cx: &App) {
    // None in tests, and with a fixture.
    if let Some(door) = cx.try_global::<Door>() {
        *door.0.lock().unwrap_or_else(PoisonError::into_inner) = client;
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_terminal::local::App as Helper;

    use super::*;
    use crate::form::testing::offline_client;

    #[gpui::test]
    fn who_isnt_signed_in_or_in_a_call_is_told_to_join_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| open(dir.path().to_owned(), cx));
        let asks = || {
            let began = std::time::Instant::now();
            loop {
                match Helper::connect(dir.path()) {
                    Ok(helper) => return helper.answer().unwrap(),
                    Err(e) if began.elapsed().as_secs() > 5 => panic!("nobody listens: {e}"),
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        };
        assert_eq!(asks(), Tell::Refused { why: Why::NoCall });
        let (_rt, client, _data) = offline_client();
        cx.update(|cx| leads_to(Some(client), cx));
        assert_eq!(asks(), Tell::Refused { why: Why::NoCall });

        let doors = || {
            std::fs::read_dir(dir.path().join("terminal"))
                .unwrap()
                .count()
        };
        assert_eq!(doors(), 1);
        cx.quit();
        assert_eq!(doors(), 0, "nothing leads to an app that was quit");
    }
}
