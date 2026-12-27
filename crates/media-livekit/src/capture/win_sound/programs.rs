//! Whose sound can be shared.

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
}
