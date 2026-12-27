//! A trial for a real Mac, of what no test may do: the sound of one program (`capture`'s
//! `mac_programs`), as a call would get it. It measures how loud that is, and keeps, sends and
//! plays nothing. Three to four minutes, one thing to do at a time.
//!
//! macOS lets a program record sound only if it says what for, so this runs from a bundle of its
//! own: `scripts/program-sound-trial.sh` makes that, with a small window to talk through
//! (`scripts/program-sound-trial/`), and says how to start it.
//!
//! What it finds goes to `result.txt` beside that bundle: levels, answers, and the name of the
//! player that was picked. Of the other programs only how many play.
//!
//! `rehearse` as an argument goes through the same steps with drawn programs and a tone nobody
//! hears, and touches nothing of the Mac's sound.
#![allow(clippy::print_stdout)]

#[cfg(target_os = "macos")]
fn main() {
    trial::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("This is for a Mac.");
}

#[cfg(target_os = "macos")]
mod trial {
    use std::fs::OpenOptions;
    use std::io::{Write as _, stdin, stdout};
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::mpsc::{self, Receiver};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use objc2_foundation::{NSDate, NSProcessInfo, NSRunLoop};
    use yapp_client_core::call::{CaptureEnd, OnlySoundSupport, ProgramSound, Unheard};
    use yapp_media_livekit::capture::{HeldTap, ScreenSource, SoundOut, TestScreens, platform};

    /// How long each level is measured.
    const MEASURED: Duration = Duration::from_secs(3);

    /// What changed has to be noticed first, and the tap made anew for another output.
    const SETTLES: Duration = Duration::from_millis(1_500);

    /// The device that carries the sound. Only this program may see it.
    const DEVICE: &str = "YAPP: the sound of a program";

    /// Quieter than this counts as nothing to hear.
    const NOTHING: f64 = -80.0;

    pub(super) fn main() {
        // macOS tells which apps are open only to a program whose main thread runs a loop, as an
        // app's does.
        std::thread::spawn(|| {
            let has = |word: &str| std::env::args().any(|arg| arg == word);
            let person = Person {
                window: has("window"),
            };
            let mut results = Results::new();
            let went = trial(&person, &mut results, has("rehearse"));
            if let Err(why) = &went {
                results.note(format!("Stopped: {why}"));
            }
            // What is let go of is let go of on a thread of its own.
            sleep(Duration::from_secs(1));
            person.over(&match &went {
                Ok(()) => format!("That's all, thank you. {}", results.place()),
                Err(why) => format!("It stopped: {why} {}", results.place()),
            });
            std::process::exit(i32::from(went.is_err()));
        });
        loop {
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.2));
            sleep(Duration::from_millis(20));
        }
    }

    fn trial(person: &Person, results: &mut Results, rehearse: bool) -> Result<(), String> {
        let screens: Arc<dyn ScreenSource> = match rehearse {
            true => Arc::new(TestScreens::default()),
            false => platform(),
        };
        if let OnlySoundSupport::NotHere(why) = screens.programs_support() {
            return Err(why);
        }
        let began = Instant::now();
        let system = NSProcessInfo::processInfo().operatingSystemVersionString();
        results.note(format!("Sound trial 4, macOS {system}"));

        person.ask(
            "Play music in a player, at your usual volume.",
            &["It plays"],
        )?;
        let program = pick(person, &*screens)?;
        let name = program.name.as_deref().unwrap_or("?");
        results.note(format!("Player: {name}"));

        let mut capture = start(person, results, &*screens, &program)?;
        let asked = person.ask("Did the Mac ask you just now?", &["Yes", "No"])?;
        results.note(format!("The Mac asked: {}", ["yes", "no"][asked]));
        let device = (!rehearse).then(|| std::thread::spawn(seen_by_others));
        let usual = capture.measure(person, results, "The player as usual");
        if let Some(seen) = device.and_then(|looking| looking.join().ok()) {
            results.note(format!("Its device, looked for by another program: {seen}"));
        }

        // Another program, told from the player by the player's being paused.
        person.ask("Pause the player.", &["It's paused"])?;
        person.ask(
            "Play something in another program, such as a video in a browser.",
            &["I hear it"],
        )?;
        let others = playing_now(&*screens);
        let level = capture.measure(person, results, "ANOTHER PROGRAM, the player paused");
        let good = level.is_none_or(|level| level < NOTHING);
        let of_the_player = others.iter().any(|one| one.id == program.id);
        results.note(format!(
            "   {}. Seen playing: {} other(s), and the player {}",
            if good { "Good" } else { "NOT GOOD" },
            others.iter().filter(|one| one.id != program.id).count(),
            if of_the_player { "too" } else { "not" },
        ));
        person.ask("Play the music again too.", &["Both play"])?;
        capture.measure(person, results, "Both");
        person.ask("Stop the other program.", &["Only the music plays"])?;

        person.ask(
            "Turn the Mac's volume down to about a quarter.",
            &["It's down"],
        )?;
        let down = capture.measure(person, results, "Volume down");
        person.ask("Mute the Mac.", &["It's muted"])?;
        capture.measure(person, results, "Muted");
        person.ask(
            "Turn the sound on again, as loud as before.",
            &["It's on again"],
        )?;
        let again = capture.measure(person, results, "As before");
        if let (Some(usual), Some(down), Some(again)) = (usual, down, again) {
            let quieter = (usual + again) / 2.0 - down;
            results.note(format!(
                "   Turned down, others get it {quieter:.0} dB quieter"
            ));
        }
        let other = person.ask(
            "If you have headphones or another speaker, switch the Mac's sound to it.",
            &["Switched", "I have none"],
        )?;
        match other {
            0 => _ = capture.measure(person, results, "Another output"),
            _ => results.note("Another output: none there".into()),
        }

        quit_and_start_again(person, results, &*screens, &program, capture, rehearse)?;
        let took = began.elapsed().as_secs();
        results.note(format!("The trial took {}:{:02}", took / 60, took % 60));
        Ok(())
    }

    /// The person says which is the player.
    fn pick(person: &Person, screens: &dyn ScreenSource) -> Result<ProgramSound, String> {
        loop {
            let programs = screens.programs().map_err(|e| e.to_string())?;
            let names = programs
                .iter()
                .map(|one| one.name.as_deref().unwrap_or("?"));
            let answers: Vec<_> = names.chain(["It isn't here: look again"]).collect();
            let picked = person.ask("Which of these is the player?", &answers)?;
            if let Some(program) = programs.into_iter().nth(picked) {
                return Ok(program);
            }
        }
    }

    fn start(
        person: &Person,
        results: &mut Results,
        screens: &dyn ScreenSource,
        program: &ProgramSound,
    ) -> Result<Capturing, String> {
        person.tell("If the Mac asks whether it may record sound, press Allow.");
        let (say, said) = mpsc::channel();
        let ended = say.clone();
        let (out, sound) = SoundOut::channel(move |why| _ = ended.send(Said::Ended(why)));
        let out = out.with_unheard(move |why| _ = say.send(Said::Unheard(why)));
        let source = screens.program_sound(program.id);
        let source = source.ok_or("it can't be shared.")?;
        let began = Instant::now();
        let capture = source.start(out).map_err(|e| e.to_string())?;
        // A call waits 15 s for this, and the person may take longer over macOS's question.
        let ran = began.elapsed().as_secs_f64();
        let mut capturing = Capturing {
            _capture: Box::new(capture),
            sound,
            said,
        };
        while level(&capturing.take()).is_none() {
            if began.elapsed() > Duration::from_secs(60) {
                results.note(format!(
                    "Starting took {ran:.1} s, and no sound came in a minute{}",
                    capturing.words()
                ));
                return Err("no sound came.".into());
            }
            sleep(Duration::from_millis(20));
        }
        let heard = began.elapsed().as_secs_f64();
        results.note(format!(
            "Starting took {ran:.1} s, the first sound {heard:.1} s{}",
            capturing.words()
        ));
        Ok(capturing)
    }

    /// Quitting ends what a call has. Beside that a tap is held that nobody looks after: what
    /// starts with the same bundle ID mustn't get into it.
    fn quit_and_start_again(
        person: &Person,
        results: &mut Results,
        screens: &dyn ScreenSource,
        program: &ProgramSound,
        mut capture: Capturing,
        rehearse: bool,
    ) -> Result<(), String> {
        person.tell("Measuring…");
        let held = match rehearse {
            true => None,
            false => Some(HeldTap::of(program.id).map_err(|e| e.to_string())?),
        };
        sleep(MEASURED);
        let heard = || held.as_ref().map_or(0, HeldTap::heard);
        let before = heard();
        capture.words();
        person.ask("Quit the player (Cmd-Q).", &["It's closed"])?;
        sleep(SETTLES);
        let ended = capture.words();
        results.note(format!("Player quit{ended}"));
        let closed = heard();
        capture.take();
        person.ask("Open the player again, and play music.", &["It plays"])?;
        person.tell("Measuring…");
        sleep(MEASURED);
        let plays = playing_now(screens).iter().any(|one| one.id == program.id);
        let shared = level(&capture.take());
        results.note(format!(
            "Player STARTED AGAIN, seen playing: {}. What was shared: {}",
            if plays { "yes" } else { "no" },
            in_words(shared),
        ));
        let after = heard();
        results.note(match (before, after - closed) {
            (0, _) => "   The held tap never heard it: this says nothing".into(),
            (_, 0) => "   Good: the tap from before heard nothing of it".into(),
            (_, pieces) => format!("   NOT GOOD: the tap from before heard it ({pieces} pieces)"),
        });
        Ok(())
    }

    /// Only how many there are, and whether the player is one, is kept of it.
    fn playing_now(screens: &dyn ScreenSource) -> Vec<ProgramSound> {
        screens.programs().unwrap_or_default()
    }

    /// Asks a program of the system's, which lists the devices it sees.
    fn seen_by_others() -> &'static str {
        let listed = Command::new("/usr/sbin/system_profiler")
            .args(["-json", "SPAudioDataType"])
            .output();
        match listed.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()) {
            Ok(all) if all.contains(DEVICE) => "SEEN, not good",
            Ok(all) if all.contains("coreaudio_") => "not seen, good",
            _ => "couldn't be looked for",
        }
    }

    /// What the capture says of itself.
    enum Said {
        Unheard(Option<Unheard>),
        Ended(CaptureEnd),
    }

    struct Capturing {
        _capture: Box<dyn std::any::Any>,
        sound: tokio::sync::mpsc::Receiver<Vec<i16>>,
        said: Receiver<Said>,
    }

    impl Capturing {
        /// All that came since this was last asked.
        fn take(&mut self) -> Vec<i16> {
            let mut all = Vec::new();
            while let Ok(piece) = self.sound.try_recv() {
                all.extend(piece);
            }
            all
        }

        /// What it said since this was last asked.
        fn words(&self) -> String {
            let in_words = |said| match said {
                Said::Unheard(Some(Unheard::OutputOff)) => "; says the Mac's sound is off".into(),
                Said::Unheard(Some(Unheard::OnlyByYou)) => {
                    "; says the Mac's sound is off, and it's heard".into()
                }
                Said::Unheard(Some(Unheard::NothingComes)) => {
                    "; says macOS may not allow it".into()
                }
                Said::Unheard(None) => "; says it's to be heard again".into(),
                Said::Ended(CaptureEnd::SourceClosed) => "; ended by itself".into(),
                Said::Ended(why) => format!("; ended: {why:?}"),
            };
            self.said.try_iter().map(in_words).collect()
        }

        fn measure(&mut self, person: &Person, results: &mut Results, what: &str) -> Option<f64> {
            person.tell("Measuring…");
            sleep(SETTLES);
            self.take();
            let mut heard = Vec::new();
            let until = Instant::now() + MEASURED;
            while Instant::now() < until {
                heard.append(&mut self.take());
                sleep(Duration::from_millis(10));
            }
            let level = level(&heard);
            results.note(format!("{what}: {}{}", in_words(level), self.words()));
            level
        }
    }

    /// How loud it is on the whole, in dB against the loudest there can be.
    fn level(samples: &[i16]) -> Option<f64> {
        let squares: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
        let loudest = 20.0 * 32_768f64.log10();
        (squares > 0.0).then(|| 10.0 * (squares / samples.len() as f64).log10() - loudest)
    }

    fn in_words(level: Option<f64>) -> String {
        level.map_or("silent".into(), |level| format!("{level:.0} dB"))
    }

    /// What was found, line by line, in `result.txt`.
    struct Results(PathBuf);

    impl Results {
        fn new() -> Self {
            // Beside the bundle: result.txt, Trial.app/Contents/MacOS/trial.
            let program = std::env::current_exe().unwrap_or_default();
            let bundle = program.ancestors().nth(3);
            let bundle = bundle.filter(|path| path.extension().is_some_and(|end| end == "app"));
            let folder = bundle.and_then(|path| path.parent());
            Results(folder.map_or("result.txt".into(), |folder| folder.join("result.txt")))
        }

        /// At once, so that what was found stays if it's stopped half-way.
        fn note(&mut self, line: String) {
            let file = OpenOptions::new().create(true).append(true).open(&self.0);
            if file.and_then(|mut file| writeln!(file, "{line}")).is_err() {
                // Then it's to be read where this was started.
                eprintln!("{line}");
            }
        }

        fn place(&self) -> String {
            format!("The result is in {}", self.0.display())
        }
    }

    /// Whoever does the trial, in the Terminal or at the window. The window reads lines of a
    /// word and what goes with it, tabs between, and answers with the number of a button.
    struct Person {
        window: bool,
    }

    impl Person {
        fn say(&self, line: &str) {
            // With nobody to read it any more the next question ends it.
            let _ = writeln!(stdout(), "{line}").and_then(|()| stdout().flush());
        }

        fn tell(&self, words: &str) {
            match self.window {
                true => self.say(&format!("tell\t{words}")),
                false => self.say(&format!("\n{words}")),
            }
        }

        fn over(&self, words: &str) {
            match self.window {
                true => self.say(&format!("over\t{words}")),
                false => self.say(&format!("\n{words}")),
            }
        }

        /// Which of `answers` it was.
        fn ask(&self, words: &str, answers: &[&str]) -> Result<usize, String> {
            loop {
                if self.window {
                    self.say(&format!("ask\t{words}\t{}", answers.join("\t")));
                } else {
                    self.say(&format!("\n{words}"));
                    match answers {
                        [only] => self.say(&format!("   Press Return: {only}")),
                        _ => (answers.iter().enumerate())
                            .for_each(|(n, answer)| self.say(&format!("   {n}  {answer}"))),
                    }
                }
                let mut line = String::new();
                if !stdin().read_line(&mut line).is_ok_and(|read| read > 0) {
                    return Err("there is nobody to answer.".into());
                }
                match line.trim().parse::<usize>() {
                    Ok(n) if n < answers.len() => return Ok(n),
                    Err(_) if answers.len() == 1 => return Ok(0),
                    _ => {}
                }
            }
        }
    }
}
