//! Reads the output into the grid and tells the app what changed: nothing before the
//! person says yes, and then the newest state at a bounded pace, never a backlog.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use yapp_terminal::local::{App, Tell, Told};
use yapp_terminal::wire::Update;

use crate::grid::{Grid, Size};
use crate::queue::{End, Event, Next, Queue};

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
    to: mpsc::Sender<Told>,
    /// Packets not yet taken.
    waiting: Arc<AtomicUsize>,
    thread: std::thread::JoinHandle<()>,
}

impl Outbox {
    fn start(app: App, queue: Arc<Queue>) -> Outbox {
        let (to, packets) = mpsc::channel::<Told>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let thread = std::thread::spawn(move || {
            for told in packets {
                if app.send(&told).is_err() {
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

    /// The app has everything so far.
    fn idle(&self) -> bool {
        self.waiting.load(Ordering::Acquire) == 0
    }

    /// Returns how many bytes that took.
    fn put(&self, update: Update, told: fn(Vec<u8>) -> Told) -> usize {
        let packets = update.packets();
        let bytes = packets.iter().map(Vec::len).sum();
        self.waiting.fetch_add(packets.len(), Ordering::AcqRel);
        for packet in packets {
            // Fails only when the app is gone, which the queue says too.
            let _ = self.to.send(told(packet));
        }
        bytes
    }

    fn finish(self) {
        drop(self.to);
        let _ = self.thread.join();
    }
}

struct Share {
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
}

/// Shares until the shell ends, or the queue says the sharing has.
pub fn run(queue: &Arc<Queue>, app: App, size: Size) {
    let now = Instant::now();
    let mut share = Share {
        grid: Grid::new(size),
        outbox: Outbox::start(app, queue.clone()),
        stage: Stage::Private,
        allowance: Allowance::new(now),
        changed: None,
        resizing: now,
        last: now,
        fresh: false,
    };
    let mut due = None;
    loop {
        match queue.next(due) {
            Next::Event(event) => share.hear(event, Instant::now()),
            Next::Due => {}
            Next::Finished => {
                share.end();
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
                    self.outbox.put(Update::Paused, Told::Update);
                    self.stage = Stage::Paused;
                }
                (Tell::Stop, Stage::Live | Stage::Paused) => self.end(),
                (Tell::Fresh, Stage::Live | Stage::Paused) => self.fresh = true,
                _ => return,
            },
        }
        self.changed.get_or_insert(now);
    }

    /// Tells the app what is due, and returns when to look again.
    fn tell(&mut self, now: Instant) -> Option<Instant> {
        if self.stage != Stage::Live {
            self.changed = None;
        }
        let update = self.changed.map(|at| {
            (at + SETTLE)
                .max(self.last + PACE)
                .max(self.resizing)
                .max(self.grid.held_until().unwrap_or(now))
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
            bytes += self.outbox.put(update, Told::Update);
            self.last = now;
        }
        if std::mem::take(&mut self.fresh) {
            bytes += self.outbox.put(self.grid.whole(), Told::Fresh);
            if self.stage == Stage::Paused {
                self.outbox.put(Update::Paused, Told::Fresh);
            }
        }
        self.allowance.spend(bytes, now);
        None
    }

    /// The last of it, and that it's over.
    fn end(&mut self) {
        if self.stage == Stage::Live
            && let Some(update) = self.grid.update()
        {
            self.outbox.put(update, Told::Update);
        }
        if self.stage != Stage::Private {
            self.outbox.put(Update::Ended, Told::Update);
        }
        self.stage = Stage::Private;
        self.fresh = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
