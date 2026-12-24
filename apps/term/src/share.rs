//! Reads the output into the grid and tells the app what changed: nothing before the
//! person says yes, and then the newest state at a bounded pace, never a backlog.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use yapp_terminal::local::{App, Tell, Told};
use yapp_terminal::wire::Update;

use crate::grid::{Grid, HOLD, Size};
use crate::queue::{End, Event, Next, Queue, hushes};

/// Between two updates.
const PACE: Duration = Duration::from_millis(50);
/// After a change, so that a screen isn't told half drawn.
const SETTLE: Duration = Duration::from_millis(3);
/// After the last change of size, while a window is being dragged.
const RESIZED: Duration = Duration::from_millis(100);
/// Bytes a second, over time.
const RATE: f64 = 64_000.0;

/// Whether anyone may see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Nobody: before the yes, and after a stop.
    Private,
    Live,
    Paused,
}

/// Bytes that may be sent: [`RATE`] a second, saved up for at most one second. More can go
/// out at once than there is; the next then waits until that is made up for.
struct Allowance {
    bytes: f64,
    at: Instant,
}

impl Allowance {
    fn new(now: Instant) -> Allowance {
        Allowance {
            bytes: RATE,
            at: now,
        }
    }

    /// When something may be sent again.
    fn ready(&self) -> Instant {
        self.at + Duration::from_secs_f64((-self.bytes / RATE).max(0.0))
    }

    fn spend(&mut self, bytes: usize, now: Instant) {
        let earned = now.saturating_duration_since(self.at).as_secs_f64() * RATE;
        self.bytes = (self.bytes + earned).min(RATE) - bytes as f64;
        self.at = now;
    }
}

/// Hands packets to the app on a thread of its own, so an app that is slow to read holds
/// up neither the grid nor the shell.
struct Outbox {
    to: mpsc::Sender<Packet>,
    /// Packets not yet taken.
    waiting: Arc<AtomicUsize>,
    thread: std::thread::JoinHandle<()>,
}

enum Packet {
    /// Something of the screen, as of so many hushes. One more, and it stays here.
    Shows(Told, u64),
    /// That the share is paused or over.
    Says(Told),
    /// See [`App::quiet`].
    Quiet,
}

impl Outbox {
    fn start(app: App, queue: Arc<Queue>) -> Outbox {
        let (to, packets) = mpsc::channel::<Packet>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let thread = std::thread::spawn(move || {
            for packet in packets {
                let sent = match packet {
                    Packet::Shows(_, hushes) if hushes != queue.hushes() => Ok(()),
                    Packet::Shows(told, _) | Packet::Says(told) => app.send(&told),
                    Packet::Quiet => app.quiet(),
                };
                if sent.is_err() {
                    queue.close(End::AppGone);
                    return;
                }
                left.fetch_sub(1, Ordering::Release);
            }
        });
        Outbox {
            to,
            waiting,
            thread,
        }
    }

    /// The app has everything so far, but for what a stop or a pause held back.
    fn idle(&self) -> bool {
        self.waiting.load(Ordering::Acquire) == 0
    }

    /// Something of the screen, as of `hushes` hushes. Returns how many bytes that
    /// took.
    fn show(&self, update: Update, told: fn(Vec<u8>) -> Told, hushes: u64) -> usize {
        let packets = update.packets();
        let bytes = packets.iter().map(Vec::len).sum();
        for packet in packets {
            self.put(Packet::Shows(told(packet), hushes));
        }
        bytes
    }

    /// That the share is paused or over.
    fn say(&self, update: Update, told: fn(Vec<u8>) -> Told) {
        for packet in update.packets() {
            self.put(Packet::Says(told(packet)));
        }
    }

    fn put(&self, packet: Packet) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        // Fails only when the app is gone, which the queue says too.
        let _ = self.to.send(packet);
    }

    fn finish(self) {
        drop(self.to);
        let _ = self.thread.join();
    }
}

struct Share {
    queue: Arc<Queue>,
    /// Hushes heard ([`Tell::hushes`]). While the queue counts more, one is on its way.
    hushes: u64,
    grid: Grid,
    outbox: Outbox,
    stage: Stage,
    allowance: Allowance,
    /// Since when something may have changed.
    changed: Option<Instant>,
    /// The size may still be changing until then.
    resizing: Instant,
    last: Instant,
    /// Someone waits for a full screen.
    fresh: bool,
    /// The person hid something once. An app that is told to pause or stop right after
    /// that may have dropped the screen without it, so from then on viewers are left with
    /// a blank one.
    hid: bool,
}

/// Shares until the shell ends, or the queue says the sharing has.
pub fn run(queue: &Arc<Queue>, app: App, size: Size) {
    let now = Instant::now();
    let mut share = Share {
        queue: queue.clone(),
        hushes: 0,
        grid: Grid::new(size),
        outbox: Outbox::start(app, queue.clone()),
        stage: Stage::Private,
        allowance: Allowance::new(now),
        changed: None,
        resizing: now,
        last: now,
        fresh: false,
        hid: false,
    };
    let mut due = None;
    loop {
        match queue.next(due) {
            Next::Event(event) => share.hear(event, Instant::now()),
            Next::Due => {}
            Next::Finished => {
                share.last_words();
                share.outbox.finish();
                return;
            }
            Next::Closed => return,
        }
        due = share.tell(Instant::now());
    }
}

impl Share {
    fn hear(&mut self, event: Event, now: Instant) {
        if hushes(&event) {
            self.hushes += 1;
            self.outbox.put(Packet::Quiet);
        }
        match event {
            Event::Output(bytes) => self.grid.feed(&bytes),
            Event::Resize(size) => {
                self.grid.resize(size);
                self.resizing = now + RESIZED;
            }
            Event::Tell(tell) => match (tell, self.stage) {
                (Tell::Share, Stage::Private) | (Tell::Resume, Stage::Paused) => {
                    self.grid.forget_past();
                    self.stage = Stage::Live;
                }
                (Tell::Pause, Stage::Live) => {
                    // The last screen may not have come further than the app.
                    self.grid.forget_all();
                    self.stage = Stage::Paused;
                    self.leave_screen();
                }
                (Tell::Hide { lines }, stage) => {
                    self.grid.hide_last(lines.into());
                    if stage != Stage::Private {
                        self.hid = true;
                        self.leave_screen();
                    }
                }
                (Tell::Stop, Stage::Live | Stage::Paused) => self.stop(),
                (Tell::Fresh, Stage::Live | Stage::Paused) => self.fresh = true,
                _ => return,
            },
        }
        self.changed.get_or_insert(now);
    }

    /// What viewers are left with, now that the grid forgot all they had.
    fn leave_screen(&mut self) {
        if self.hid {
            self.outbox.say(self.grid.whole(), Told::Update);
        }
        if self.stage == Stage::Paused {
            self.outbox.say(Update::Paused, Told::Update);
        }
    }

    /// Tells the app what is due, and returns when to look again.
    fn tell(&mut self, now: Instant) -> Option<Instant> {
        if self.stage != Stage::Live {
            self.changed = None;
        }
        if self.hushes != self.queue.hushes() {
            return None;
        }
        let update = self.changed.map(|at| {
            (at + SETTLE)
                .max(self.last + PACE)
                .max(self.resizing)
                // One drawing after the other can't hold it back for ever.
                .max(self.grid.held_until().unwrap_or(now).min(at + HOLD))
        });
        let due = match update {
            Some(at) => at,
            None if self.fresh => now,
            None => return None,
        }
        .max(self.allowance.ready());
        if now < due {
            return Some(due);
        }
        if !self.outbox.idle() {
            return Some(now + PACE);
        }
        let mut bytes = 0;
        if self.changed.take().is_some()
            && let Some(update) = self.grid.update()
        {
            bytes += self.outbox.show(update, Told::Update, self.hushes);
            self.last = now;
        }
        if std::mem::take(&mut self.fresh) {
            bytes += self
                .outbox
                .show(self.grid.whole(), Told::Fresh, self.hushes);
            if self.stage == Stage::Paused {
                self.outbox.say(Update::Paused, Told::Fresh);
            }
        }
        self.allowance.spend(bytes, now);
        None
    }

    /// The shell ended by itself: what it said last, and that it's over.
    fn last_words(&mut self) {
        if self.stage == Stage::Live
            && let Some(update) = self.grid.update()
        {
            self.outbox.show(update, Told::Update, self.hushes);
        }
        if self.stage != Stage::Private {
            self.outbox.say(Update::Ended, Told::Update);
        }
    }

    /// The person stopped it. Nobody sees anything from here on, also of what they missed,
    /// and the next share knows nothing of this one.
    fn stop(&mut self) {
        self.grid.forget_all();
        self.stage = Stage::Private;
        self.leave_screen();
        self.outbox.say(Update::Ended, Told::Update);
        self.fresh = false;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use yapp_terminal::local::{Listener, Terminal};
    use yapp_terminal::{State, View};

    /// The sharing, and the app's end of it.
    struct Sharing {
        queue: Arc<Queue>,
        app: Terminal,
        view: View,
        _data: tempfile::TempDir,
    }

    impl Sharing {
        fn start(size: Size) -> Sharing {
            let data = tempfile::tempdir().unwrap();
            let listener = Listener::bind(data.path()).unwrap();
            let helper = App::connect(data.path()).unwrap();
            // Less than a packet, as Linux would take a whole update otherwise.
            #[cfg(unix)]
            rustix::net::sockopt::set_socket_send_buffer_size(&helper, 4_096).unwrap();
            let app = listener.accept().unwrap();
            let queue = Arc::new(Queue::default());
            let shared = queue.clone();
            std::thread::spawn(move || {
                let ends = helper.handle().unwrap();
                run(&shared, helper, size);
                ends.hang_up();
            });
            Sharing {
                queue,
                app,
                view: View::default(),
                _data: data,
            }
        }

        fn print(&self, output: &str) {
            self.queue.push(Event::Output(output.into()));
        }

        fn tell(&self, tell: Tell) {
            self.queue.push(Event::Tell(tell));
        }

        /// The next packet, seen by the viewer if it's for everyone.
        fn next(&mut self) -> (bool, String) {
            let (fresh, packet) = match self.app.next().unwrap().unwrap() {
                Told::Update(p) => (false, p),
                Told::Fresh(p) => (true, p),
            };
            if !fresh {
                self.view.take(&packet);
            }
            (fresh, String::from_utf8(packet).unwrap())
        }

        fn watch_for(&mut self, text: &str) {
            while !self.view.screen().iter().any(|r| r.text().contains(text)) {
                self.next();
            }
        }

        /// Everything that still comes until the share is in `state`.
        fn until(&mut self, state: State) -> Vec<String> {
            let mut all = Vec::new();
            while self.view.state() != state {
                all.push(self.next().1);
            }
            all
        }

        /// What someone gets who comes late to a paused share.
        fn late(&mut self) -> String {
            self.tell(Tell::Fresh);
            let mut all = String::new();
            loop {
                let (fresh, packet) = self.next();
                all += &packet;
                if fresh && packet.contains("paused") {
                    return all;
                }
            }
        }
    }

    const SIZE: Size = Size { cols: 80, rows: 24 };
    const WIPE: &str = "\x1b[H\x1b[2J\x1b[3J";

    #[test]
    fn after_a_stop_or_a_pause_nothing_more_leaves() {
        for (tell, state) in [(Tell::Stop, State::Ended), (Tell::Pause, State::Paused)] {
            for lines in [1, 100_000] {
                let mut s = Sharing::start(SIZE);
                s.tell(Tell::Share);
                s.print("$ ");
                s.watch_for("$");
                // Printed before the key was pressed, but not yet told.
                s.print(&"secret\r\n".repeat(lines));
                s.tell(tell);
                let left = s.until(state).concat();
                assert!(
                    !left.contains("secret"),
                    "{tell:?} after {lines}: {left:.200}"
                );
            }
        }
    }

    #[test]
    fn a_pause_also_holds_what_waits_for_a_slow_app() {
        let mut s = Sharing::start(Size {
            cols: 500,
            rows: 200,
        });
        s.tell(Tell::Share);
        s.print("$ ");
        s.watch_for("$");
        // Many packets, and the socket takes a few KB while nobody reads.
        s.print(&format!("{WIPE}{}", "secret ".repeat(14_000)));
        std::thread::sleep(Duration::from_millis(500));
        s.tell(Tell::Pause);
        std::thread::sleep(Duration::from_millis(100));
        let left = s.until(State::Paused);
        // At most what the socket took and what was being written, and that it's paused.
        assert!(left.len() <= 3, "{} packets", left.len());
        // Late viewers get none of that screen.
        assert!(!s.late().contains("secret"));
        // And after the pause it all goes on.
        s.print(&format!("{WIPE}after"));
        s.tell(Tell::Resume);
        s.watch_for("after");
        assert_eq!(s.view.state(), State::Live);
    }

    #[test]
    fn hiding_reaches_every_viewer_whatever_comes_next() {
        let hide = Tell::Hide { lines: 20 };
        for (tells, state) in [
            (&[hide][..], State::Live),
            (&[hide, Tell::Pause], State::Paused),
            (&[Tell::Pause, hide], State::Paused),
            (&[hide, hide, Tell::Stop], State::Ended),
        ] {
            let mut s = Sharing::start(SIZE);
            s.tell(Tell::Share);
            s.print("secret");
            s.watch_for("secret");
            s.print("\r\nsecret");
            // As the app does it, which then drops what was on its way.
            for tell in tells {
                s.app.tell(*tell).unwrap();
                s.tell(*tell);
            }
            let mut left = String::new();
            let shows = |view: &View| view.screen().iter().any(|r| r.text() == "secret");
            while s.view.state() != state || (state == State::Live && shows(&s.view)) {
                left += &s.next().1;
            }
            assert!(!left.contains("secret"), "{tells:?}: {left}");
            assert!(!shows(&s.view), "{tells:?}");
        }
    }

    #[test]
    fn a_late_viewer_of_the_next_share_gets_nothing_of_the_last() {
        let mut s = Sharing::start(SIZE);
        s.tell(Tell::Share);
        s.print("secret");
        s.watch_for("secret");
        s.tell(Tell::Stop);
        s.until(State::Ended);
        s.print(WIPE);
        s.tell(Tell::Share);
        s.tell(Tell::Pause);
        assert!(!s.late().contains("secret"));
    }

    #[test]
    fn one_unfinished_drawing_after_another_doesnt_hold_the_picture_back() {
        let mut s = Sharing::start(SIZE);
        s.tell(Tell::Share);
        s.print("$ ");
        s.watch_for("$");
        let queue = s.queue.clone();
        let printing = std::thread::spawn(move || {
            for _ in 0..40 {
                queue.push(Event::Output(b"\x1b[?2026hdrawing".to_vec()));
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let began = Instant::now();
        s.watch_for("drawing");
        assert!(
            began.elapsed() < Duration::from_millis(600),
            "{:?}",
            began.elapsed()
        );
        printing.join().unwrap();
    }

    #[test]
    fn a_drawing_is_shown_when_it_is_finished() {
        let mut s = Sharing::start(SIZE);
        s.tell(Tell::Share);
        s.print("$ ");
        s.watch_for("$");
        s.print("\x1b[?2026h\x1b[Hhalf");
        std::thread::sleep(Duration::from_millis(60));
        s.print("\x1b[Hdone\x1b[?2026l");
        s.next();
        assert_eq!(s.view.screen()[0].text(), "done");
    }

    #[test]
    fn the_last_words_before_the_shell_ends_still_arrive() {
        let mut s = Sharing::start(SIZE);
        s.tell(Tell::Share);
        s.print("goodbye");
        s.queue.finish();
        s.until(State::Ended);
        assert_eq!(s.view.screen()[0].text(), "goodbye");
    }

    #[test]
    fn a_big_update_is_made_up_for_before_the_next() {
        let start = Instant::now();
        let mut allowance = Allowance::new(start);
        allowance.spend(3 * RATE as usize, start);
        let wait = allowance.ready() - start;
        assert!((1.9..2.1).contains(&wait.as_secs_f64()), "{wait:?}");
        // An hour of nothing saves up one second's worth, not an hour's.
        let later = start + Duration::from_secs(3_600);
        allowance.spend(2 * RATE as usize, later);
        assert!((0.9..1.1).contains(&(allowance.ready() - later).as_secs_f64()));
    }
}
