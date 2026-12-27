//! Whose sound can be shared: that of a window's program ([`heard_apart`]), and of which
//! programs without a picture ([`Now`]).

use std::cmp::Reverse;
use std::hash::{DefaultHasher, Hash, Hasher};

use yapp_client_core::call::ProgramSound;

/// A program that runs, as Windows lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Program {
    pub id: u32,
    /// The program that started it, which may be gone.
    pub started_by: u32,
    /// The name of its file, such as `chrome.exe`.
    pub file: String,
}

/// The program `us` and those it came from, as far back as they're among those `running`.
pub(super) fn line_of(us: u32, running: &[Program]) -> Vec<Program> {
    let find = |id| running.iter().find(|p| p.id == id);
    // No further than there are programs: numbers are used again, so this could go round.
    let line = std::iter::successors(find(us), |p| find(p.started_by)).take(running.len());
    line.cloned().collect()
}

/// The name of `program` among those `running`, if its sound can be shared without ours.
///
/// Its sound comes with that of everything it started. So it can't be if it's `us`, nor if
/// we came from it: a terminal YAPP was started in, or a launcher. One in between may be
/// gone by now (an installer), so what we came from is also known from when we started
/// (`at_start`, [`line_of`] then). The desktop (`shell`, Explorer) starts nearly everything,
/// so it never can.
pub(super) fn heard_apart(
    program: u32,
    us: u32,
    shell: Option<u32>,
    at_start: &[Program],
    running: &[Program],
) -> Option<String> {
    let found = running.iter().find(|p| p.id == program)?;
    let now = line_of(us, running);
    // By its file too: the number of one that is gone may be another's by now.
    let ours = program == us
        || now.iter().any(|p| p.id == program)
        || (at_start.iter()).any(|p| p.id == program && p.file == found.file);
    (!ours && shell != Some(program)).then(|| name(&found.file))
}

/// Part of Windows, which apps show web pages with: it plays for the one that started it.
const WEB_VIEW: &str = "msedgewebview2.exe";
/// Windows' services. It starts apps from the Store and plays for a phone: nobody's program.
const SERVICES: &str = "svchost.exe";

/// A process that has opened a sound, as Windows lists them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Session {
    pub process: u32,
    /// It plays now, and isn't paused.
    pub plays: bool,
}

/// What runs now, to tell which programs may be shared without a picture.
pub(super) struct Now<'a> {
    pub us: u32,
    /// As for [`heard_apart`], like the next.
    pub shell: Option<u32>,
    pub at_start: &'a [Program],
    pub running: Vec<Program>,
}

/// Why a program's sound can't be captured, or not any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Not {
    Gone,
    /// A YAPP's would come along, or it's the desktop.
    Apart,
}

impl Now<'_> {
    /// The programs that opened these `sessions`, each once, those that play now first.
    pub(super) fn listed(&self, sessions: &[Session]) -> Vec<ProgramSound> {
        let mut found: Vec<(ProgramSound, bool)> = Vec::new();
        for session in sessions {
            let Some(program) = self.whose(session.process) else {
                continue;
            };
            let id = id(&program);
            if let Some((_, plays)) = found.iter_mut().find(|(known, _)| known.id == id) {
                *plays |= session.plays;
            } else if let Some(name) = self.apart(&program) {
                found.push((ProgramSound::new(id, &name), session.plays));
            }
        }
        found.retain(|(program, _)| program.name.is_some());
        found.sort_by_cached_key(|(program, plays)| {
            let name = program.name.as_ref().map(|name| name.to_lowercase());
            (Reverse(*plays), name, program.id)
        });
        found.into_iter().map(|(program, _)| program).collect()
    }

    /// Whether the program that goes by `id` plays now, by any of these `sessions`.
    pub(super) fn plays(&self, id: u64, sessions: &[Session]) -> bool {
        let mut playing = sessions.iter().filter(|session| session.plays);
        playing.any(|session| (self.whose(session.process)).is_some_and(|p| self::id(&p) == id))
    }

    /// Windows' number for the program that [`Self::listed`] gave this `id`, if it may still be
    /// shared.
    pub(super) fn find(&self, id: u64) -> Result<u32, Not> {
        let found = self.running.iter().find(|p| self::id(p) == id);
        let program = found.ok_or(Not::Gone)?;
        self.apart(program).map(|_| program.id).ok_or(Not::Apart)
    }

    /// The program a process belongs to: a browser plays from a helper, so it's the topmost of
    /// the same file. No further up: what started it is another program.
    fn whose(&self, process: u32) -> Option<Program> {
        let line = line_of(process, &self.running).into_iter();
        let mut line = line.skip_while(|p| p.file.eq_ignore_ascii_case(WEB_VIEW));
        let nearest = line.next()?;
        let same = line.take_while(|p| p.file.eq_ignore_ascii_case(&nearest.file));
        Some(same.last().unwrap_or(nearest))
    }

    /// Its name, if its sound comes without any YAPP's: what another copy plays is a call too.
    fn apart(&self, program: &Program) -> Option<String> {
        let within = |p: &Program| line_of(p.id, &self.running).contains(program);
        let with_a_call = (self.running.iter()).any(|p| self.is_yapp(p) && within(p));
        if with_a_call || program.file.eq_ignore_ascii_case(SERVICES) {
            return None;
        }
        let (us, shell) = (self.us, self.shell);
        heard_apart(program.id, us, shell, self.at_start, &self.running)
    }

    /// Whether it's a YAPP or a helper of one, all of which have it in their file's name, or
    /// runs the same file as we do, whatever that is called.
    fn is_yapp(&self, program: &Program) -> bool {
        let same = |p: &Program| p.file.eq_ignore_ascii_case(&program.file);
        program.file.to_lowercase().contains("yapp")
            || self.running.iter().any(|p| p.id == self.us && same(p))
    }
}

/// The number a program goes by outside. By its file too: Windows gives the number of one that
/// is gone to another, which nobody picked.
pub(super) fn id(program: &Program) -> u64 {
    let mut hasher = DefaultHasher::new();
    (program.id, &program.file).hash(&mut hasher);
    hasher.finish()
}

/// `chrome.exe` as `Chrome`.
fn name(file: &str) -> String {
    let stem = match file.rsplit_once('.') {
        Some((stem, end)) if end.eq_ignore_ascii_case("exe") => stem,
        _ => file,
    };
    let mut letters = stem.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: u32 = 10;
    const BROWSER: u32 = 20;
    const TERMINAL: u32 = 30;
    const US: u32 = 40;
    const OUR_HELPER: u32 = 50;

    /// Everything from the desktop, and us from a terminal.
    fn running() -> Vec<Program> {
        let program = |id, started_by, file: &str| Program {
            id,
            started_by,
            file: file.into(),
        };
        vec![
            program(DESKTOP, 1, "explorer.exe"),
            program(BROWSER, DESKTOP, "chrome.exe"),
            program(TERMINAL, DESKTOP, "WindowsTerminal.exe"),
            program(US, TERMINAL, "yapp.exe"),
            program(OUR_HELPER, US, "helper.exe"),
        ]
    }

    fn heard(program: u32, running: &[Program]) -> Option<String> {
        heard_apart(program, US, Some(DESKTOP), &[], running)
    }

    #[test]
    fn another_programs_sound_can_be_shared_under_its_name() {
        assert_eq!(heard(BROWSER, &running()).as_deref(), Some("Chrome"));
    }

    #[test]
    fn neither_we_nor_a_program_we_came_from_can_be_shared_with_sound() {
        assert_eq!(heard(US, &running()), None, "that's the call");
        assert_eq!(
            heard(TERMINAL, &running()),
            None,
            "the call would come along"
        );
        let from_the_desktop = heard_apart(DESKTOP, US, None, &[], &running());
        assert_eq!(from_the_desktop, None, "nor one further up");
    }

    #[test]
    fn the_desktop_never_can_even_when_what_started_us_is_gone() {
        let mut running = running();
        running.retain(|p| p.id != TERMINAL);
        assert_eq!(heard(DESKTOP, &running), None);
        assert_eq!(heard(BROWSER, &running).as_deref(), Some("Chrome"));
    }

    #[test]
    fn what_we_came_from_is_still_known_when_one_in_between_is_gone() {
        // A browser started the installer, which started us and went.
        let mut then = running();
        then[2].started_by = BROWSER;
        let at_start = line_of(US, &then);
        let mut now = then;
        now.retain(|p| p.id != TERMINAL);
        let heard = |now: &[Program]| heard_apart(BROWSER, US, Some(DESKTOP), &at_start, now);
        assert_eq!(heard(&now), None, "the call might come along");
        // Its number is a game's now.
        now[1].file = "hades.exe".into();
        assert_eq!(heard(&now).as_deref(), Some("Hades"));
    }

    #[test]
    fn a_program_that_isnt_there_has_no_sound() {
        assert_eq!(heard(99, &running()), None);
        assert_eq!(heard(BROWSER, &[]), None);
    }

    #[test]
    fn numbers_used_again_dont_send_it_round_for_ever() {
        let mut running = running();
        running[0].started_by = US;
        assert_eq!(heard(BROWSER, &running).as_deref(), Some("Chrome"));
        assert_eq!(heard(TERMINAL, &running), None);
    }

    #[test]
    fn a_program_is_named_after_its_file() {
        for (file, called) in [
            ("spotify.EXE", "Spotify"),
            ("Hades.exe", "Hades"),
            ("vlc", "Vlc"),
            ("game.x64.exe", "Game.x64"),
            ("", ""),
        ] {
            assert_eq!(name(file), called, "{file}");
        }
    }

    /// These run, and have opened a sound: a number, what started it, its file, and whether it
    /// plays now, if it has any.
    fn listed(also: &[(u32, u32, &str, Option<bool>)]) -> Vec<String> {
        let (now, sessions) = now(also);
        let programs = now.listed(&sessions).into_iter();
        programs.map(|p| p.name.unwrap()).collect()
    }

    fn now(also: &[(u32, u32, &str, Option<bool>)]) -> (Now<'static>, Vec<Session>) {
        let mut running = running();
        running.extend(also.iter().map(|&(id, started_by, file, _)| Program {
            id,
            started_by,
            file: file.into(),
        }));
        let now = Now {
            us: US,
            shell: Some(DESKTOP),
            at_start: &[],
            running,
        };
        let opened = |&(process, .., plays): &(u32, u32, &str, Option<bool>)| {
            plays.map(|plays| Session { process, plays })
        };
        (now, also.iter().filter_map(opened).collect())
    }

    #[test]
    fn what_plays_comes_first_then_what_only_opened_a_sound_each_by_name() {
        let programs = [
            (60, DESKTOP, "vlc.exe", Some(false)),
            (61, DESKTOP, "albums.exe", Some(false)),
            (62, DESKTOP, "spotify.exe", Some(true)),
            (63, DESKTOP, "Films.exe", Some(true)),
            (64, DESKTOP, "notes.exe", None),
        ];
        assert_eq!(listed(&programs), ["Films", "Spotify", "Albums", "Vlc"]);
    }

    #[test]
    fn a_browser_is_one_row_and_plays_if_any_of_its_helpers_does() {
        let programs = [
            (60, DESKTOP, "albums.exe", Some(false)),
            (70, BROWSER, "chrome.exe", Some(false)),
            (71, BROWSER, "Chrome.exe", Some(true)),
            (72, 71, "chrome.exe", Some(false)),
        ];
        assert_eq!(listed(&programs), ["Chrome", "Albums"]);
        let (now, sessions) = now(&programs);
        let programs = now.listed(&sessions);
        let [browser, albums] = [0, 1].map(|i| programs[i].id);
        assert_eq!(now.find(browser), Ok(BROWSER), "with all it started");
        assert!(now.plays(browser, &sessions) && !now.plays(albums, &sessions));
    }

    #[test]
    fn a_program_isnt_taken_for_the_one_that_started_it() {
        let programs = [
            (60, DESKTOP, "store.exe", None),
            (61, 60, "game.exe", Some(true)),
        ];
        assert_eq!(listed(&programs), ["Game"]);
    }

    #[test]
    fn a_web_view_goes_by_the_app_it_plays_for_and_by_none_if_that_cant_be_told() {
        let view = "msedgewebview2.exe";
        let programs = [
            (60, DESKTOP, "chat.exe", None),
            (61, 60, view, None),
            (62, 61, view, Some(true)),
            (63, 999, view, Some(true)),
            (64, DESKTOP, "svchost.exe", Some(true)),
            (65, 64, view, Some(true)),
        ];
        assert_eq!(listed(&programs), ["Chat"]);
    }

    #[test]
    fn no_yapp_is_listed_nor_a_helper_of_one_nor_what_one_was_started_from() {
        let programs = [
            (US, TERMINAL, "yapp.exe", Some(true)),
            (60, DESKTOP, "YAPP.exe", Some(true)),
            (61, 60, "yapp-game.exe", Some(true)),
            (62, 60, "YAPP.exe", Some(true)),
            (63, DESKTOP, "shell.exe", Some(true)),
            (64, 63, "tool.exe", Some(true)),
            (65, 64, "yapp-gpui.exe", Some(true)),
            // Opened by a link in a YAPP, it's a program like any other.
            (66, 60, "player.exe", Some(true)),
        ];
        assert_eq!(listed(&programs), ["Player"]);
        let desktop = Session {
            process: DESKTOP,
            plays: true,
        };
        assert!(now(&[]).0.listed(&[desktop]).is_empty());
    }

    #[test]
    fn a_yapp_under_another_name_is_known_by_running_the_same_file_as_we_do() {
        let (mut now, sessions) = now(&[(60, DESKTOP, "chat.exe", Some(true))]);
        assert_eq!(now.listed(&sessions).len(), 1);
        now.running[3].file = "Chat.exe".into();
        assert!(now.listed(&sessions).is_empty());
    }

    #[test]
    fn a_program_that_closed_isnt_found_again_nor_is_another_under_its_number() {
        let (mut now, sessions) = now(&[(60, DESKTOP, "vlc.exe", Some(true))]);
        let player = now.listed(&sessions)[0].id;
        assert_eq!(now.find(player), Ok(60));
        now.running.last_mut().unwrap().file = "bank.exe".into();
        assert_eq!(now.find(player), Err(Not::Gone));
        now.running.pop();
        assert_eq!(now.find(player), Err(Not::Gone));
    }

    #[test]
    fn a_program_that_starts_a_yapp_meanwhile_may_no_longer_be_shared() {
        let (mut now, sessions) = now(&[(60, DESKTOP, "vlc.exe", Some(true))]);
        let player = now.listed(&sessions)[0].id;
        now.running.push(Program {
            id: 61,
            started_by: 60,
            file: "yapp-gpui.exe".into(),
        });
        assert_eq!(now.find(player), Err(Not::Apart));
    }

    #[test]
    fn a_program_whose_file_has_no_name_to_show_isnt_listed() {
        assert_eq!(listed(&[(60, DESKTOP, ".exe", Some(true))]), [""; 0]);
    }
}
