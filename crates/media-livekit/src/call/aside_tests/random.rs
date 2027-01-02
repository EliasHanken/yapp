//! Nobody overhears anything, whatever happens and in whatever order: those you chose
//! change, come and go, the connection drops, the server forgets, the key goes down and up,
//! and the media server hears of it all now and then late.
//!
//! `YAPP_ASIDE_SEED` runs one seed again, `YAPP_ASIDE_STEPS` as many steps as it says.

use std::collections::VecDeque;
use std::fmt;

use super::*;

/// How many things happen in a run.
const STEPS: usize = 60;

/// One message to the media server in so many comes 0.3 s late.
const ONE_LATE_IN: u64 = 4;

#[derive(Debug, Clone, Copy)]
enum Step {
    /// You choose others, or nobody.
    Choose,
    Key,
    /// The server forgot whom you chose, and is asked again.
    Forgets,
    /// It's still true.
    Agrees,
    /// Someone turns it off, say: they're off the list.
    OneGoes,
    /// Someone who may have been chosen is deafened, or isn't any more.
    Deafen,
    Joins,
    Leaves,
    Reconnect,
    ReconnectInFull,
    /// Once more before the first is over, or just after, as on a bad connection.
    ReconnectTwice,
    /// A window goes to all with its sound, or not any more.
    Share,
    Mute,
    /// Your ordinary microphone is lost, and brought back.
    LoseMicrophone,
}

const ALL: [(Step, usize); 14] = [
    (Step::Choose, 12),
    (Step::Key, 14),
    (Step::Forgets, 2),
    (Step::Agrees, 4),
    (Step::OneGoes, 6),
    (Step::Deafen, 2),
    (Step::Joins, 2),
    (Step::Leaves, 2),
    (Step::Reconnect, 2),
    (Step::ReconnectInFull, 2),
    (Step::ReconnectTwice, 1),
    (Step::Share, 2),
    (Step::Mute, 2),
    (Step::LoseMicrophone, 1),
];

fn any(rng: &mut fastrand::Rng) -> Step {
    let all: usize = ALL.iter().map(|(_, often)| often).sum();
    let mut n = rng.usize(..all);
    for (step, often) in ALL {
        if n < often {
            return step;
        }
        n -= often;
    }
    unreachable!("within their sum")
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

struct Run {
    scene: Scene,
    relay: Relay,
    shares: bool,
    rng: fastrand::Rng,
    muted: bool,
    deaf: Vec<&'static str>,
    /// Those who left, and what they heard.
    gone: Vec<Listener>,
    /// The last the call said of itself, and of talking aside.
    told: VecDeque<CallEvent>,
    way: AsideWay,
}

impl fmt::Display for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let to = self.chosen();
        let wish = &self.scene.wish;
        write!(f, "to {to:?}, held {}, may {}", wish.held, wish.may_talk)
    }
}

impl Run {
    /// Usually someone.
    fn some_of_them(&mut self) -> Vec<&'static str> {
        let all: Vec<_> = self.scene.names().into_iter().map(|(who, _)| who).collect();
        let mut some: Vec<_> = (all.iter().copied()).filter(|_| self.rng.bool()).collect();
        if some.is_empty() && self.rng.u32(..4) > 0 {
            some.extend(self.rng.choice(all));
        }
        some
    }

    fn chosen(&self) -> Vec<&'static str> {
        let names = self.scene.names().into_iter();
        let to = names.filter(|(_, name)| self.scene.wish.to.contains(name));
        to.map(|(who, _)| who).collect()
    }

    fn mute(&mut self, muted: bool) {
        self.muted = muted;
        self.scene.you.call.apply(CallControls {
            send: !muted,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        });
    }

    async fn does(&mut self, step: Step) {
        match step {
            Step::Choose => {
                let to = self.some_of_them();
                self.scene.choose(&to).await;
            }
            Step::Key if self.scene.wish.held => {
                self.scene.let_go().await;
            }
            Step::Key => {
                self.scene.hold().await;
            }
            Step::Forgets => {
                self.scene.wish.may_talk = false;
                self.scene.tell();
            }
            Step::Agrees => {
                let to = self.chosen();
                self.scene.choose(&to).await;
            }
            Step::OneGoes => {
                let mut left = self.chosen();
                if !left.is_empty() {
                    left.remove(self.rng.usize(..left.len()));
                }
                self.scene.choose(&left).await;
            }
            Step::Deafen => {
                let one = self.rng.usize(..self.scene.listeners.len());
                let who = self.scene.listeners[one].who;
                match self.deaf.iter().position(|deaf| *deaf == who) {
                    Some(deaf) => drop(self.deaf.remove(deaf)),
                    None => self.deaf.push(who),
                }
                self.scene.listeners[one].deafen(self.deaf.contains(&who));
            }
            Step::Joins if self.scene.listeners.len() < 4 => {
                let there = |who: &&str| !self.scene.listeners.iter().any(|one| one.who == *who);
                let who = ["Bo", "Cem", "Dan", "Fay"].into_iter().find(there).unwrap();
                let one = Listener::joins(self.scene.channel, who).await.unwrap();
                self.scene.listeners.push(one);
                self.scene.follow_seats();
                self.scene.tell();
            }
            Step::Leaves if self.scene.listeners.len() > 1 => {
                let one = self.rng.usize(..self.scene.listeners.len());
                let one = self.scene.listeners.remove(one);
                self.deaf.retain(|deaf| *deaf != one.who);
                let left = self.chosen();
                self.scene.choose(&left).await;
                self.gone.push(one);
            }
            Step::Joins | Step::Leaves => {}
            Step::Reconnect | Step::ReconnectInFull => {
                let how = match step {
                    Step::Reconnect => SimulateScenario::SignalReconnect,
                    _ => SimulateScenario::FullReconnect,
                };
                // One may be under way.
                let _ = self.scene.you.call.room.simulate_scenario(how).await;
            }
            Step::ReconnectTwice => {
                let room = self.scene.you.call.room.clone();
                let in_full = || room.simulate_scenario(SimulateScenario::FullReconnect);
                let _ = in_full().await;
                let pause = self.rng.u64(..500);
                tokio::time::sleep(Duration::from_millis(pause)).await;
                if in_full().await.is_err() {
                    self.relay.cut();
                }
            }
            Step::Share => {
                let you = &self.scene.you.call;
                self.shares = !self.shares;
                if self.shares {
                    // Not while it reconnects.
                    self.shares = you.share(ShareSlot::First, WINDOW, true).await.is_ok();
                    you.share_sound(true, 0);
                } else {
                    you.stop_sharing(ShareSlot::First).await;
                }
            }
            Step::Mute => self.mute(!self.muted),
            Step::LoseMicrophone => {
                self.scene.lose_the_microphone().await;
            }
        }
    }

    fn listen_to_the_call(&mut self) {
        while let Ok(event) = self.scene.you.heard.try_recv() {
            if let CallEvent::Aside(way) = event {
                self.way = way;
            }
            if !matches!(event, CallEvent::Speakers(_) | CallEvent::YouSpeaking(_)) {
                self.told.push_back(event);
            }
        }
        self.told.drain(..self.told.len().saturating_sub(15));
    }

    /// Until those chosen can hear you, and do if you talk, unless that takes too long.
    async fn comes_to_rest(&mut self) {
        let wanted = match self.scene.wish.held {
            true => AsideWay::Open,
            false => AsideWay::Ready,
        };
        let until = Instant::now() + Duration::from_secs(6);
        while !self.scene.wish.to.is_empty() && Instant::now() < until {
            self.listen_to_the_call();
            if self.way == wanted {
                tokio::time::sleep(ON_ITS_WAY).await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// After all of it, talking aside still works, and the room hears you after.
    async fn still_works(&mut self) {
        if self.scene.wish.held {
            self.scene.let_go().await;
        }
        self.mute(false);
        for one in &self.scene.listeners {
            one.deafen(false);
        }
        self.scene.choose(&["Bo", "Cem", "Dan", "Fay", "Eve"]).await;
        self.scene.you.call.bring_microphone_back();
        let down = self.scene.hold().await;
        let mut deaf = Vec::new();
        for one in &self.scene.listeners {
            if one.heard.comes(down, true).await.is_none() {
                deaf.push((one.who, one.gets().await));
            }
        }
        self.listen_to_the_call();
        assert!(deaf.is_empty(), "{deaf:?} at last: {:?}", self.told);
        let up = self.scene.let_go().await;
        let mut late = Vec::new();
        for (who, heard) in self.scene.all() {
            if heard.comes(up + AGAIN, false).await.is_none() {
                late.push(who);
            }
        }
        if !late.is_empty() {
            self.says_how_late(&late, up).await;
        }
    }

    /// Fails, and says whether those who are `late` to hear you again since `up` ever do.
    async fn says_how_late(&mut self, late: &[&str], up: Instant) -> ! {
        self.listen_to_the_call();
        eprintln!("the call said: {:?}", self.told);
        for one in &self.scene.listeners {
            eprintln!("{} has {:?}", one.who, one.gets().await);
        }
        let mut after = Vec::new();
        for who in late {
            let heard = self.scene.heard(who);
            // Five times as long as the test waits.
            for _ in 0..4 {
                if heard.comes(up + AGAIN, false).await.is_some() {
                    break;
                }
            }
            let at = heard.first(up + AGAIN, |tone| tone == TO_ALL);
            after.push((*who, at.map(|at| at - up)));
        }
        for one in &self.scene.listeners {
            eprintln!("{} has {:?} by then", one.who, one.gets().await);
        }
        panic!("who heard you again, and how long after you let go: {after:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_nobody_overhears_you() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let seed = number("YAPP_ASIDE_SEED").unwrap_or_else(|| fastrand::u64(..));
    let steps = number("YAPP_ASIDE_STEPS").map_or(STEPS, |n| n as usize);
    eprintln!("YAPP_ASIDE_SEED={seed} for {steps} steps");
    let mut run = Run {
        scene: Scene::begins(Some(&relay.url)).await.unwrap(),
        relay,
        shares: false,
        rng: fastrand::Rng::with_seed(seed),
        muted: false,
        deaf: Vec::new(),
        gone: Vec::new(),
        told: VecDeque::new(),
        way: AsideWay::Off,
    };
    run.relay.slow_down(ONE_LATE_IN);
    let began = Instant::now();
    for n in 0..steps {
        let step = any(&mut run.rng);
        run.does(step).await;
        let at = began.elapsed().as_millis();
        eprintln!("{n} at {at} ms: {step:?}: {run}, {:?} before", run.way);
        // Otherwise the next thing would come before anyone could hear you, nearly always.
        if run.rng.u32(..3) == 0 {
            run.comes_to_rest().await;
        }
        let pause = run.rng.u64(..400);
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
    run.relay.slow_down(0);
    run.still_works().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    run.scene.no_leaks();
    for one in &run.gone {
        run.scene.not_overheard(one.who, &one.name, &one.heard);
    }
    let words = run.scene.said.words.lock().unwrap().len();
    let heard = run.scene.words_heard().len();
    eprintln!("{words} words were said to a few, who heard {heard}, and nobody else heard one");
    // Those who left stayed in the room, to hear what wasn't for them.
    for one in run.gone {
        one.hangs_up().await;
    }
    run.scene.ends().await;
}
