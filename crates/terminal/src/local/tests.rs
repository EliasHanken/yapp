#![allow(clippy::unwrap_used)]
use super::*;
use crate::wire::{Look, Row, Run, Update};
use crate::{State, Took, View};

#[test]
fn what_the_app_answers_is_heard_though_it_hung_up_right_after() {
    let data = tempfile::tempdir().unwrap();
    let listener = Listener::bind(data.path()).unwrap();
    let app = App::connect(data.path()).unwrap();
    let terminal = listener.accept().unwrap();
    let why = Tell::Refused { why: Why::NoCall };
    terminal.tell(why).unwrap();
    drop(terminal);
    assert_eq!(app.answer().unwrap(), why);
}

#[test]
fn of_two_running_copies_the_one_in_a_call_gets_the_terminal() {
    let no_call = Tell::Refused { why: Why::NoCall };
    let full = Tell::Refused {
        why: Why::AlreadySharing,
    };
    for (answers, gets) in [
        ([no_call, Tell::Welcome], Tell::Welcome),
        ([Tell::Welcome, no_call], Tell::Welcome),
        ([no_call, full], full),
        ([full, no_call], full),
        ([no_call, no_call], no_call),
    ] {
        let data = tempfile::tempdir().unwrap();
        let ours = Listener::bind(data.path()).unwrap();
        // Another copy, by a process that surely runs.
        let theirs = Listener::bind_as(data.path(), 1).unwrap();
        for (copy, answer) in [ours, theirs].into_iter().zip(answers) {
            std::thread::spawn(move || {
                let terminal = copy.accept().unwrap();
                terminal.tell(answer).unwrap();
                // As long as it's asked.
                let _ = terminal.next();
            });
        }
        let (_app, answer) = App::ask(data.path()).unwrap();
        assert_eq!(answer, gets, "{answers:?}");
    }
}

#[test]
fn no_running_copy_is_told_apart_from_one_that_doesnt_answer() {
    let data = tempfile::tempdir().unwrap();
    let kind = || App::ask(data.path()).unwrap_err().kind();
    assert_eq!(kind(), io::ErrorKind::NotFound, "never opened");
    let _silent = Listener::bind(data.path()).unwrap();
    assert_eq!(kind(), io::ErrorKind::TimedOut);
    assert_eq!(kind(), io::ErrorKind::TimedOut, "behind the first");
}

#[test]
fn messages_go_both_ways() {
    let data = tempfile::tempdir().unwrap();
    let listener = Listener::bind(data.path()).unwrap();
    let app = App::connect(data.path()).unwrap();
    let terminal = listener.accept().unwrap();
    assert_eq!(terminal.hello().version, VERSION);
    terminal.tell(Tell::Refused { why: Why::NoCall }).unwrap();
    assert_eq!(app.answer().unwrap(), Tell::Refused { why: Why::NoCall });
    let packets = [
        Told::Update(b"{}".to_vec()),
        Told::Fresh(vec![b' '; PACKET]),
    ];
    // The longest packet doesn't fit a socket's buffer: it takes a reader.
    std::thread::scope(|s| {
        s.spawn(|| packets.iter().for_each(|told| app.send(told).unwrap()));
        for told in &packets {
            assert_eq!(terminal.next().unwrap().as_ref(), Some(told));
        }
    });
    // From a newer app and a newer helper.
    write(&terminal.stream, TELL, br#"{"t":"sing"}"#).unwrap();
    assert_eq!(app.next().unwrap(), Some(Tell::Unknown));
    write(&app.stream, b'?', b"anything").unwrap();
    app.send(&Told::Update(b"after".to_vec())).unwrap();
    assert_eq!(
        terminal.next().unwrap(),
        Some(Told::Update(b"after".to_vec()))
    );
    drop(app);
    assert_eq!(terminal.next().unwrap(), None);
}

/// An update of the helper's.
fn rows(n: u64) -> Told {
    Told::Update(
        Update::Rows {
            epoch: 7,
            n,
            part: [1, 1],
            cursor: None,
            shift: 1,
            skipped: 0,
            scrolled: Vec::new(),
            lines: vec![(0, line("secret"))],
        }
        .packets()
        .remove(0),
    )
}

fn line(text: &str) -> Row {
    let run = Run {
        text: text.into(),
        look: Look::default(),
    };
    Row {
        runs: vec![run],
        wraps: false,
    }
}

fn screen(n: u64) -> Told {
    Told::Update(
        Update::Screen {
            epoch: 7,
            n,
            part: [1, 1],
            size: [20, 4],
            cursor: Some([1, 2]),
            lines: vec![(0, line("secret"))],
            past: Vec::new(),
        }
        .packets()
        .remove(0),
    )
}

/// Passes on what the terminal says, as the app does, until it says nothing for a while.
fn passes(terminal: &Terminal, view: &mut View) {
    let (to, packets) = std::sync::mpsc::channel();
    let (terminal, wakes) = (terminal.handle().unwrap(), terminal.handle().unwrap());
    let reads = std::thread::spawn(move || {
        while let Ok(Some(told)) = terminal.next() {
            if to.send(told).is_err() {
                return;
            }
        }
    });
    while let Ok(told) = packets.recv_timeout(Duration::from_millis(300)) {
        if let Told::Update(packet) = told {
            assert_ne!(view.take(&packet), Took::Bad);
        }
    }
    drop(packets);
    // Whoever still waits hears this.
    wakes.hang_up();
    reads.join().unwrap();
}

fn shows(view: &View) -> bool {
    !view.past().is_empty() || view.screen().iter().any(|row| !row.runs.is_empty())
}

#[test]
fn viewers_are_left_with_a_blank_screen_whether_or_not_the_helper_answers() {
    let hide = Tell::Hide { lines: 20 };
    for (tells, state) in [
        (&[Tell::Pause][..], State::Paused),
        (&[hide], State::Live),
        (&[Tell::Pause, hide], State::Paused),
        (&[Tell::Pause, Tell::Resume, hide], State::Live),
        (&[Tell::Stop], State::Ended),
    ] {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = App::connect(data.path()).unwrap();
        let terminal = listener.accept().unwrap();
        let mut view = View::default();
        app.send(&screen(1)).unwrap();
        app.send(&rows(2)).unwrap();
        terminal.tell(Tell::Share).unwrap();
        for _ in 0..2 {
            let Some(Told::Update(packet)) = terminal.next().unwrap() else {
                panic!("an update")
            };
            assert_eq!(view.take(&packet), Took::Current);
        }
        assert!(shows(&view));
        // More is on its way, and half a message.
        app.send(&rows(3)).unwrap();
        app.stream.write(&[UPDATE, 0, 0, 1, 0, b'{']).unwrap();
        for tell in tells {
            terminal.tell(*tell).unwrap();
        }
        passes(&terminal, &mut view);
        assert_eq!(view.state(), state, "{tells:?}");
        assert_eq!(view.size(), [20, 4]);
        assert!(!shows(&view), "{tells:?}: {view:?}");
    }
}

#[test]
fn viewers_are_left_with_a_blank_screen_when_the_helper_dies() {
    for says_so in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let listener = Listener::bind(data.path()).unwrap();
        let app = App::connect(data.path()).unwrap();
        let terminal = listener.accept().unwrap();
        terminal.tell(Tell::Share).unwrap();
        app.send(&screen(1)).unwrap();
        if says_so {
            app.send(&Told::Update(Update::Ended.packets().remove(0)))
                .unwrap();
        }
        drop(app);
        let mut view = View::default();
        while let Some(told) = terminal.next().unwrap() {
            let Told::Update(packet) = told else { continue };
            assert_ne!(view.take(&packet), Took::Bad);
        }
        assert_eq!(view.state(), State::Ended);
        // A shell that ended by itself leaves its last words, until the person hides them.
        assert_eq!(shows(&view), says_so);
        let _ = terminal.tell(Tell::Hide { lines: 20 });
        while let Some(Told::Update(packet)) = terminal.next().unwrap() {
            assert_ne!(view.take(&packet), Took::Bad);
        }
        assert_eq!((view.state(), shows(&view)), (State::Ended, false));
    }
}

#[test]
fn after_a_stop_or_a_pause_the_app_gets_nothing_that_was_sent_before_it_was_heard() {
    let data = tempfile::tempdir().unwrap();
    let listener = Listener::bind(data.path()).unwrap();
    let app = App::connect(data.path()).unwrap();
    let terminal = listener.accept().unwrap();
    let update = |text: &str| Told::Update(text.into());
    app.send(&update("early")).unwrap();
    // All on another handle, before the first is heard.
    let hide = Tell::Hide { lines: 20 };
    let tells = [Tell::Stop, hide, Tell::Pause, Tell::Resume, Tell::Pause];
    let other = terminal.handle().unwrap();
    tells.iter().for_each(|tell| other.tell(*tell).unwrap());
    app.send(&Told::Fresh(b"early".to_vec())).unwrap();
    for tell in tells {
        assert_eq!(app.next().unwrap(), Some(tell));
        if tell == Tell::Resume {
            app.send(&update("between")).unwrap();
        } else {
            app.quiet().unwrap();
        }
    }
    app.send(&update("paused")).unwrap();
    assert_eq!(terminal.next().unwrap(), Some(update("paused")));
    // One answer too many doesn't count for the next.
    app.quiet().unwrap();
    app.send(&update("on")).unwrap();
    assert_eq!(terminal.next().unwrap(), Some(update("on")));
    terminal.tell(Tell::Stop).unwrap();
    app.send(&update("late")).unwrap();
    app.quiet().unwrap();
    app.send(&update("ended")).unwrap();
    assert_eq!(terminal.next().unwrap(), Some(update("ended")));
}

#[test]
fn a_length_no_message_has_is_refused_before_it_is_read() {
    for (kind, len) in [(UPDATE, PACKET as u32 + 1), (TELL, 1_025), (b'?', u32::MAX)] {
        let mut frame = vec![kind];
        frame.extend(len.to_be_bytes());
        let e = read(&mut &frame[..]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{kind}");
    }
    let data = tempfile::tempdir().unwrap();
    let _listener = Listener::bind(data.path()).unwrap();
    let app = App::connect(data.path()).unwrap();
    assert!(app.send(&Told::Update(vec![0; PACKET + 1])).is_err());
}

#[test]
fn whoever_says_nothing_or_drips_holds_up_the_next_only_briefly() {
    let data = tempfile::tempdir().unwrap();
    let listener = Listener::bind(data.path()).unwrap();
    let own = std::process::id().to_string();
    let path = data.path().join(FOLDER).join(own);
    let drips = system::connect(&path).unwrap();
    let dripping = std::thread::spawn(move || {
        for _ in 0..30 {
            if drips.write(&[HELLO]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    std::thread::sleep(Duration::from_millis(50));
    let began = Instant::now();
    // The app takes one after the other all the time. On Windows nobody else gets in before
    // it has taken the first.
    let next = std::thread::spawn(move || listener.accept().unwrap());
    let honest = App::connect(data.path()).unwrap();
    next.join().unwrap().tell(Tell::Welcome).unwrap();
    assert_eq!(honest.answer().unwrap(), Tell::Welcome);
    assert!(began.elapsed() < ANSWER * 2, "{:?}", began.elapsed());
    dripping.join().unwrap();
}
