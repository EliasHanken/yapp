//! logind, on the system bus, tells of locks, of sleep and of who has the screen
//! (`org.freedesktop.login1`): the session is asked to lock (`Lock`) or says that it did
//! (`LockedHint`), another session takes over (`Active`), the computer goes to sleep
//! (`PrepareForSleep`). It only knows of a lock if the desktop tells it. GNOME and KDE do;
//! elsewhere the locker is often a program of its own that doesn't, so there we listen, and
//! still say that a lock may go unnoticed ([`News::TellsOfLocks`]). A screen that merely
//! goes dark is told by nobody.

use std::collections::HashMap;

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};
use zbus::{MatchRule, Message};

use super::News;
use crate::lifecycle::PutAway;

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
/// The caller's session, or the one on its person's screen. Nothing is told under this name.
const OWN_SESSION: &str = "/org/freedesktop/login1/session/auto";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// As `XDG_CURRENT_DESKTOP` has them: the desktops that tell logind when they lock.
const TELL_OF_LOCKS: [&str; 2] = ["GNOME", "KDE"];

/// Call `tell` with what happens, on a thread of its own, while the app runs.
#[cfg(target_os = "linux")]
pub(super) fn watch(tell: impl Fn(News) + Send + 'static) {
    let started = std::thread::Builder::new()
        .name("yapp-screen-lock".into())
        .spawn(move || {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            run(Connection::system(), &desktop, &tell);
        });
    if let Err(e) = started {
        log::warn!("a locked screen goes unnoticed: {e}");
    }
}

/// Listens on `bus` for as long as that goes, and says so when it no longer does.
fn run(bus: zbus::Result<Connection>, desktop: &str, tell: &impl Fn(News)) {
    let ended = bus.and_then(|bus| listen(&bus, desktop, tell));
    tell(News::TellsOfLocks(false));
    match ended {
        Ok(()) => log::warn!("a locked screen goes unnoticed: the system bus is gone"),
        Err(e) => log::warn!("a locked screen goes unnoticed: {e}"),
    }
}

fn listen(bus: &Connection, desktop: &str, tell: &impl Fn(News)) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(LOGIND)?
        .build();
    // Before anything is asked, so that nothing falls in between.
    let signals = MessageIterator::for_match_rule(rule, bus, None)?;
    let session = own_session(bus)?;
    let tells = desktop.split(':').any(|name| TELL_OF_LOCKS.contains(&name));
    tell(News::TellsOfLocks(tells));
    for signal in signals {
        if let Some(away) = put_away(&signal?, &session) {
            tell(News::Away(away));
        }
    }
    Ok(())
}

/// Where logind tells of the session the app is in.
fn own_session(bus: &Connection) -> zbus::Result<OwnedObjectPath> {
    let ask = |property: &str| {
        let which = (SESSION, property);
        let answer = bus.call_method(Some(LOGIND), OWN_SESSION, Some(PROPERTIES), "Get", &which)?;
        let value: OwnedValue = answer.body().deserialize()?;
        Ok::<_, zbus::Error>(value.downcast_ref::<String>()?)
    };
    // One without a screen, over SSH say, never locks: the screen is in another.
    let kind = ask("Type")?;
    if !["wayland", "x11", "mir"].contains(&kind.as_str()) {
        let why = format!("the app's session has no screen ({kind})");
        return Err(zbus::Error::Failure(why));
    }
    let id = ask("Id")?;
    let answer = bus.call_method(Some(LOGIND), MANAGER_PATH, Some(MANAGER), "GetSession", &id)?;
    answer.body().deserialize()
}

/// How the app was put away, if that is what `signal` tells of `session`.
fn put_away(signal: &Message, session: &ObjectPath<'_>) -> Option<PutAway> {
    let header = signal.header();
    let ours = header.path()? == session;
    let body = signal.body();
    match (header.interface()?.as_str(), header.member()?.as_str()) {
        (MANAGER, "PrepareForSleep") => {
            // Said again with "false" on waking up.
            body.deserialize::<bool>().ok()?.then_some(PutAway::Asleep)
        }
        (SESSION, "Lock") if ours => Some(PutAway::ScreenLocked),
        (PROPERTIES, "PropertiesChanged") if ours => {
            let (of, now, _): (String, HashMap<String, OwnedValue>, Vec<String>) =
                body.deserialize().ok()?;
            let is = |name: &str, what: bool| {
                let value = now.get(name).and_then(|v| v.downcast_ref::<bool>().ok());
                of == SESSION && value == Some(what)
            };
            if is("LockedHint", true) {
                Some(PutAway::ScreenLocked)
            } else if is("Active", false) {
                Some(PutAway::SwitchedUser)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Against a logind of our own on a bus of our own, never the computer's.
#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use zbus::Guid;
    use zbus::blocking::connection::Builder;
    use zbus::zvariant::Value;

    use super::*;

    const OURS: &str = "/org/freedesktop/login1/session/_32";
    const ANOTHER: &str = "/org/freedesktop/login1/session/_33";

    struct Manager;

    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl Manager {
        fn get_session(&self, id: &str) -> zbus::fdo::Result<OwnedObjectPath> {
            match id {
                "2" => Ok(ObjectPath::from_static_str_unchecked(OURS).into()),
                _ => Err(zbus::fdo::Error::Failed("no such session".into())),
            }
        }
    }

    struct Session {
        kind: &'static str,
    }

    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl Session {
        #[zbus(property)]
        fn id(&self) -> String {
            "2".into()
        }

        #[zbus(property, name = "Type")]
        fn kind(&self) -> String {
            self.kind.into()
        }
    }

    /// The bus with logind on it, and the news from an app on `desktop` in a session of
    /// `kind`.
    fn app(desktop: &'static str, kind: &'static str) -> (Connection, Receiver<News>) {
        let (one, other) = UnixStream::pair().unwrap();
        let (tell, told) = channel();
        std::thread::spawn(move || {
            let bus = Builder::async_io_unix_stream(other).p2p().build();
            run(bus, desktop, &|news| {
                let _ = tell.send(news);
            });
        });
        let logind = Builder::async_io_unix_stream(one)
            .server(Guid::generate())
            .unwrap()
            .p2p()
            .serve_at(MANAGER_PATH, Manager)
            .unwrap()
            .serve_at(OWN_SESSION, Session { kind })
            .unwrap()
            .build()
            .unwrap();
        (logind, told)
    }

    /// The next news; none once there will be no more.
    fn next(told: &Receiver<News>) -> Option<News> {
        use std::sync::mpsc::RecvTimeoutError;
        match told.recv_timeout(Duration::from_secs(10)) {
            Ok(news) => Some(news),
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => panic!("nothing was told"),
        }
    }

    fn changes(logind: &Connection, path: &str, of: &str, now: &[(&str, bool)]) {
        let now: HashMap<&str, Value<'_>> = now.iter().map(|(n, v)| (*n, (*v).into())).collect();
        let body = (of, now, Vec::<&str>::new());
        logind
            .emit_signal(None::<&str>, path, PROPERTIES, "PropertiesChanged", &body)
            .unwrap();
    }

    fn sleeps(logind: &Connection, starts: bool) {
        logind
            .emit_signal(
                None::<&str>,
                MANAGER_PATH,
                MANAGER,
                "PrepareForSleep",
                &starts,
            )
            .unwrap();
    }

    #[test]
    fn a_lock_sleep_and_another_session_are_told_and_nothing_else_is() {
        let (logind, told) = app("ubuntu:GNOME", "wayland");
        assert_eq!(next(&told), Some(News::TellsOfLocks(true)));

        // Of someone else, or the end of it: nothing. What comes next shows that.
        changes(&logind, ANOTHER, SESSION, &[("LockedHint", true)]);
        changes(&logind, ANOTHER, SESSION, &[("Active", false)]);
        let lock = |path| logind.emit_signal(None::<&str>, path, SESSION, "Lock", &());
        lock(ANOTHER).unwrap();
        changes(&logind, OURS, SESSION, &[("LockedHint", false)]);
        changes(&logind, OURS, SESSION, &[("Active", true)]);
        changes(&logind, OURS, SESSION, &[("IdleHint", true)]);
        changes(&logind, OURS, "org.example.Else", &[("LockedHint", true)]);
        sleeps(&logind, false);

        lock(OURS).unwrap();
        assert_eq!(next(&told), Some(News::Away(PutAway::ScreenLocked)));
        sleeps(&logind, true);
        assert_eq!(next(&told), Some(News::Away(PutAway::Asleep)));
        changes(&logind, OURS, SESSION, &[("Active", false)]);
        assert_eq!(next(&told), Some(News::Away(PutAway::SwitchedUser)));
        changes(&logind, OURS, SESSION, &[("LockedHint", true)]);
        assert_eq!(next(&told), Some(News::Away(PutAway::ScreenLocked)));

        // logind or the bus goes away: from here on a lock would go unnoticed.
        logind.close().unwrap();
        assert_eq!(next(&told), Some(News::TellsOfLocks(false)));
        assert_eq!(next(&told), None);
    }

    #[test]
    fn a_desktop_that_may_lock_without_a_word_isnt_relied_on() {
        for desktop in ["sway", "", "XFCE"] {
            let (logind, told) = app(desktop, "x11");
            assert_eq!(next(&told), Some(News::TellsOfLocks(false)), "{desktop:?}");
            sleeps(&logind, true);
            assert_eq!(
                next(&told),
                Some(News::Away(PutAway::Asleep)),
                "still heard"
            );
        }
    }

    #[test]
    fn where_nobody_can_tell_that_is_what_is_said() {
        // No bus.
        let (tell, told) = channel();
        let none = Err(zbus::Error::Failure("no system bus".into()));
        run(none, "GNOME", &|news| tell.send(news).unwrap());
        assert_eq!(told.try_recv(), Ok(News::TellsOfLocks(false)));
        assert!(told.try_recv().is_err());
        // A session without a screen.
        let (_logind, told) = app("GNOME", "tty");
        assert_eq!(next(&told), Some(News::TellsOfLocks(false)));
        assert_eq!(next(&told), None);
        // No logind on the bus.
        let (one, other) = UnixStream::pair().unwrap();
        let (tell, told) = channel();
        std::thread::spawn(move || {
            let bus = Builder::async_io_unix_stream(other).p2p().build();
            run(bus, "KDE", &|news| tell.send(news).unwrap());
        });
        let server = Builder::async_io_unix_stream(one)
            .server(Guid::generate())
            .unwrap();
        // Something has to be there to answer that it isn't.
        let _bus = server
            .p2p()
            .serve_at("/", Manager)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(next(&told), Some(News::TellsOfLocks(false)));
        assert_eq!(next(&told), None);
    }
}
