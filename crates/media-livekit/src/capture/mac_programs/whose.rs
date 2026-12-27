//! Which programs play, and whose a process is.
//!
//! Apps play from processes of their own making: a browser from a helper, deep inside its
//! bundle. People know the app, so that is what is listed, named and captured, with all the
//! processes it has. A process whose app can't be told from where it lies is left out: Safari's
//! pages are played by a part of macOS that every app may use, and only a private call of
//! Apple's says for whom.

use std::hash::{DefaultHasher, Hash, Hasher};

use yapp_client_core::call::ProgramSound;

use super::{About, Mac, Process};

/// The apps that are us, installed or as a development build: what one plays is a call.
const US: &str = "dev.yapp.desktop";

/// An app, as the person knows it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum App {
    /// The path of its bundle, such as `/Applications/Music.app`.
    Bundle(String),
    /// It has none: the process alone.
    Alone(i32),
}

impl App {
    /// Whose the process `pid` is, if that can be told.
    pub(super) fn of(pid: i32, about: &About) -> Option<App> {
        let mut bundles = about.file.as_deref().into_iter().flat_map(bundles_around);
        match about.is_app {
            // One inside another's bundle is still an app of its own.
            true => Some(bundles.next_back().map_or(App::Alone(pid), App::Bundle)),
            false => bundles.next().map(App::Bundle),
        }
    }

    /// Whether the process `pid` is none of its own for sure, whatever else is said of it later:
    /// it lies elsewhere.
    pub(super) fn cant_have(&self, pid: i32, about: &About) -> bool {
        match self {
            App::Bundle(path) => (about.file.as_deref())
                .is_some_and(|file| !bundles_around(file).any(|around| around == *path)),
            App::Alone(alone) => pid != *alone,
        }
    }

    /// The number it goes by outside, the same for as long as we run.
    pub(super) fn id(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }

    /// The name of its bundle, without the end.
    fn file_name(&self) -> Option<&str> {
        let App::Bundle(path) = self else {
            return None;
        };
        let name = path.rsplit('/').next()?;
        Some(&name[..name.len() - END.len()])
    }
}

const END: &str = ".app";

/// The bundles of apps that `file` lies in, the outermost first.
fn bundles_around(file: &str) -> impl DoubleEndedIterator<Item = String> + '_ {
    let ends = file.match_indices('/').map(|(at, _)| at);
    ends.map(|end| &file[..end])
        .filter(|path| {
            let start = path.len().saturating_sub(END.len());
            path.get(start..)
                .is_some_and(|end| end.eq_ignore_ascii_case(END))
        })
        .map(str::to_owned)
}

/// Whether two paths are of one place, though each is spelled its own way.
#[cfg(unix)] // For the Mac, and tested wherever there are links.
pub(super) fn same_place(one: &str, other: &str) -> bool {
    let place = |path| std::fs::canonicalize(path).ok();
    one == other || place(one).is_some_and(|one| place(other) == Some(one))
}

/// Who we are, to tell us from the programs that may be shared.
pub(super) struct Us {
    pid: i32,
    app: Option<App>,
    /// The bundle ID of our app, if it has one.
    bundle: Option<String>,
}

impl Us {
    pub(super) fn of(mac: &impl Mac) -> Us {
        let pid = mac.us();
        let about = mac.about(pid);
        let app = App::of(pid, &about);
        let bundle = app.as_ref().and_then(|app| bundle_of(mac, app, &about));
        Us { pid, app, bundle }
    }

    /// Whose the process `pid` is, if that can be told and it's sure not to be us. What another
    /// copy of us plays is a call too, so an app that says no bundle ID may not be shared: it
    /// could be one, as a build without a bundle is.
    pub(super) fn whose_else(&self, mac: &impl Mac, pid: i32, about: &About) -> Option<App> {
        let app = App::of(pid, about)?;
        if pid == self.pid || self.app.as_ref() == Some(&app) {
            return None;
        }
        // What it says of itself, and every bundle it lies in.
        let around = about.file.as_deref().into_iter().flat_map(bundles_around);
        let mut known = around.filter_map(|path| mac.bundle_at(&path));
        let ours = about.bundle.as_deref().is_some_and(|id| self.is_ours(id))
            || known.any(|id| self.is_ours(&id));
        (!ours && bundle_of(mac, &app, about).is_some()).then_some(app)
    }

    fn is_ours(&self, bundle: &str) -> bool {
        // Bundle IDs are the same in capitals.
        let begins = bundle.get(..US.len());
        begins.is_some_and(|begins| begins.eq_ignore_ascii_case(US))
            || (self.bundle.as_ref()).is_some_and(|ours| ours.eq_ignore_ascii_case(bundle))
    }
}

/// The bundle ID of `app`, whose process is that one: what lies at its place says it, whether or
/// not the system finds the app among those that are open.
fn bundle_of(mac: &impl Mac, app: &App, about: &About) -> Option<String> {
    match app {
        App::Bundle(path) => mac.bundle_at(path),
        App::Alone(_) => about.bundle.clone(),
    }
}

/// The programs that have a sound on now, by name, but never us.
pub(super) fn playing(mac: &impl Mac) -> Vec<ProgramSound> {
    let us = Us::of(mac);
    let mut apps = Vec::new();
    for process in mac.processes() {
        if !mac.plays(process.object) {
            continue;
        }
        let app = us.whose_else(mac, process.pid, &mac.about(process.pid));
        if let Some(app) = app.filter(|app| !apps.contains(app)) {
            apps.push(app);
        }
    }
    let named = |app: &App| {
        let name = mac.open(app).and_then(|open| open.name);
        let name = name.or_else(|| app.file_name().map(str::to_owned))?;
        Some(ProgramSound::new(app.id(), &name)).filter(|program| program.name.is_some())
    };
    let mut programs: Vec<_> = apps.iter().filter_map(named).collect();
    programs.sort_by_cached_key(|program| program.name.as_ref().map(|name| name.to_lowercase()));
    programs
}

/// The app that goes by `id`, if it has to do with sound now and isn't us.
pub(super) fn find(mac: &impl Mac, us: &Us, id: u64) -> Option<App> {
    let of = |process: Process| us.whose_else(mac, process.pid, &mac.about(process.pid));
    (mac.processes().into_iter()).find_map(|p| of(p).filter(|app| app.id() == id))
}

#[cfg(test)]
mod tests {
    use super::super::pretend::PretendMac;
    use super::*;

    const HELPER: &str = "/Applications/Browser.app/Contents/Frameworks/Browser Framework\
                          .framework/Versions/1/Helpers/Browser Helper.app/Contents/MacOS/Helper";

    fn listed(mac: &PretendMac) -> Vec<String> {
        let programs = playing(mac);
        programs.into_iter().map(|p| p.name.unwrap()).collect()
    }

    #[test]
    fn only_what_plays_is_listed_by_name() {
        let mac = PretendMac::default();
        mac.app(10, "/Applications/Music.app", "Musik");
        mac.app(11, "/Applications/Chess.app", "chess");
        mac.app(12, "/Applications/Notes.app", "Notes");
        for pid in [10, 11] {
            mac.plays_now(pid, true);
        }
        assert_eq!(listed(&mac), ["chess", "Musik"]);
        mac.plays_now(10, false);
        assert_eq!(listed(&mac), ["chess"]);
    }

    #[test]
    fn a_helper_goes_by_its_app_and_once() {
        let mac = PretendMac::default();
        mac.app(10, "/Applications/Browser.app", "The Browser");
        mac.runs(20, HELPER, false);
        mac.runs(21, HELPER, false);
        for pid in [10, 20, 21] {
            mac.plays_now(pid, true);
        }
        assert_eq!(listed(&mac), ["The Browser"]);
        // The browser itself plays nothing, and the system has no name for it.
        mac.plays_now(10, false);
        mac.quit(10);
        assert_eq!(listed(&mac), ["Browser"], "by its bundle");
    }

    #[test]
    fn whose_it_is_cant_be_told_so_its_left_out() {
        let mac = PretendMac::default();
        let of_the_system = "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/\
                             com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU";
        mac.runs(20, of_the_system, false);
        mac.runs(21, "/usr/bin/afplay", false);
        mac.plays_now(20, true);
        mac.plays_now(21, true);
        assert!(listed(&mac).is_empty());
    }

    #[test]
    fn an_app_inside_another_and_one_without_a_bundle_are_their_own() {
        let mac = PretendMac::default();
        mac.app(10, "/Applications/Tools.app/Contents/Phone.app", "Phone");
        // Without a bundle it can say one's ID all the same.
        let player = About {
            file: Some("/opt/homebrew/bin/player".into()),
            is_app: true,
            bundle: Some("org.example.player".into()),
        };
        mac.runs_as(11, player);
        mac.opened(App::Alone(11), "player");
        mac.plays_now(10, true);
        mac.plays_now(11, true);
        assert_eq!(listed(&mac), ["Phone", "player"]);
    }

    /// We run, installed, and make a sound.
    fn us_installed() -> PretendMac {
        let mac = PretendMac::default();
        mac.app(mac.us(), OURS, "YAPP");
        mac.lies_at(OURS, Some("dev.yapp.desktop"));
        mac.now_said(mac.us(), |us| us.bundle = Some("dev.yapp.desktop".into()));
        mac.plays_now(mac.us(), true);
        mac
    }

    const OURS: &str = "/Applications/YAPP.app";

    /// Neither listed nor to be had by its number, whatever that was learned from.
    fn stays_out(mac: &PretendMac, app: App) {
        assert_eq!(listed(mac), [""; 0]);
        assert!(find(mac, &Us::of(mac), app.id()).is_none());
    }

    /// Its sound is the call: others would hear themselves.
    #[test]
    fn this_app_never_is_nor_another_copy_nor_a_helper_of_ours() {
        let mac = us_installed();
        mac.runs(20, &format!("{OURS}/Contents/MacOS/helper"), false);
        let dev = "/Users/ada/YAPP Dev.app";
        mac.app(30, dev, "YAPP Dev");
        mac.lies_at(dev, Some("dev.yapp.desktop.dev"));
        for pid in [20, 30] {
            mac.plays_now(pid, true);
        }
        stays_out(&mac, App::Bundle(OURS.into()));
        stays_out(&mac, App::Bundle(dev.into()));

        // Built by hand it has no bundle.
        let mac = PretendMac::default();
        mac.runs(mac.us(), "/Users/ada/target/debug/yapp-gpui", true);
        mac.opened(App::Alone(mac.us()), "yapp-gpui");
        mac.plays_now(mac.us(), true);
        stays_out(&mac, App::Alone(mac.us()));
    }

    /// With two of them open, and a place spelled another way, the system finds neither.
    #[test]
    fn another_copy_of_ours_stays_out_though_the_system_doesnt_find_it() {
        let mac = us_installed();
        let copy = App::Bundle("/Volumes/Disk/yapp.app".into());
        mac.app(30, "/Volumes/Disk/yapp.app", "YAPP");
        mac.lies_at("/Volumes/Disk/yapp.app", Some("dev.YAPP.desktop"));
        mac.plays_now(30, true);
        mac.isnt_found(&copy);
        stays_out(&mac, copy);
    }

    #[test]
    fn a_copy_whose_bundle_is_gone_stays_out_and_so_does_any_that_isnt_known() {
        let mac = us_installed();
        let moved = App::Bundle("/Users/ada/Old.app".into());
        mac.app(30, "/Users/ada/Old.app", "Old");
        mac.lies_at("/Users/ada/Old.app", None);
        mac.plays_now(30, true);
        // What the system remembers of the process tells it's ours.
        mac.now_said(30, |old| old.bundle = Some("dev.yapp.desktop".into()));
        stays_out(&mac, moved.clone());
        // It remembers nothing.
        mac.now_said(30, |old| old.bundle = None);
        mac.isnt_found(&moved);
        stays_out(&mac, moved);
        // Nor where it was.
        mac.now_said(30, |old| old.file = None);
        stays_out(&mac, App::Alone(30));
    }

    /// Built by hand, a second one says nothing of what it is but its file's name, and that can
    /// be any.
    #[test]
    fn a_second_build_without_a_bundle_stays_out() {
        let mac = us_installed();
        mac.runs(30, "/Users/ada/other/target/debug/yapp-gpui", true);
        mac.opened(App::Alone(30), "yapp-gpui");
        mac.plays_now(30, true);
        stays_out(&mac, App::Alone(30));
    }

    /// Somebody's own YAPP, under an ID of theirs.
    #[test]
    fn a_copy_with_our_own_id_stays_out_whatever_that_is() {
        let mac = PretendMac::default();
        let theirs = "org.example.chat";
        for (pid, path) in [
            (mac.us(), "/Applications/Chat.app"),
            (30, "/tmp/Chat 2.app"),
        ] {
            mac.app(pid, path, "Chat");
            mac.lies_at(path, Some(theirs));
            mac.plays_now(pid, true);
        }
        stays_out(&mac, App::Bundle("/tmp/Chat 2.app".into()));
    }

    #[test]
    fn ours_inside_another_app_stays_out() {
        let mac = us_installed();
        let inside = "/Applications/Tools.app/Contents/YAPP.app";
        // The system doesn't call it an app of its own yet.
        mac.runs(30, &format!("{inside}/Contents/MacOS/yapp-gpui"), false);
        mac.lies_at(inside, Some("dev.yapp.desktop"));
        mac.plays_now(30, true);
        stays_out(&mac, App::Bundle("/Applications/Tools.app".into()));
    }

    #[cfg(unix)]
    #[test]
    fn a_place_is_the_same_however_its_spelled() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        std::fs::create_dir(path("One.app")).unwrap();
        std::fs::create_dir(path("Two.app")).unwrap();
        std::os::unix::fs::symlink(path("One.app"), path("Link.app")).unwrap();
        assert!(same_place(&path("One.app"), &path("Link.app")));
        assert!(!same_place(&path("One.app"), &path("Two.app")));
        assert!(!same_place(&path("Gone.app"), &path("Gone too.app")));
    }

    #[test]
    fn what_is_listed_is_found_again_by_its_number_paused_or_not() {
        let mac = PretendMac::default();
        mac.app(10, "/Applications/Music.app", "Music");
        mac.plays_now(10, true);
        let id = playing(&mac)[0].id;
        let music = App::Bundle("/Applications/Music.app".into());
        assert!(find(&mac, &Us::of(&mac), id) == Some(music.clone()));
        mac.plays_now(10, false);
        assert!(find(&mac, &Us::of(&mac), id) == Some(music));
        mac.quit(10);
        assert!(find(&mac, &Us::of(&mac), id).is_none());
    }
}
