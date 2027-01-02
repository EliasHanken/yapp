//! One tab of a player, for as long as it's there: what its page says and hears, and when.

use std::collections::VecDeque;
use std::future::pending;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use yapp_domain::GameScore;
use yapp_web_game::link::talk::{Door, Heard, Posted, Said, Who};

use super::table::{Goes, Tab};
use super::wrong::{self, Wrong};
use super::{Held, Stand};

/// What may wait for one tab, in bytes, as in YAPP. After that its line is a new one.
pub(super) const MOST_WAITS: usize = 512 * 1024;
/// What each one takes besides its text, about.
const EACH: usize = 64;

/// What one tab is to hear.
pub(super) struct Hears {
    /// `None`: too much waited, and its line is a new one from here.
    to: mpsc::UnboundedSender<Option<Heard>>,
    pub(super) waits: usize,
    /// It hears nothing more until it's there anew.
    over: bool,
}

impl Stand {
    /// One tab, for as long as it's there.
    pub(super) async fn plays(&self, mut line: WebSocketStream<TcpStream>) {
        let (to, mut hears) = mpsc::unbounded_channel();
        let tab = {
            let mut held = self.held();
            held.next_tab += 1;
            let tab = held.next_tab;
            let hears = Hears {
                to,
                waits: 0,
                over: false,
            };
            held.tabs.insert(tab, hears);
            tab
        };
        let mut door = Door::of_the_window();
        // What's on its way, each until it's due: what the page said, and what it's to hear.
        let (mut said, mut heard) = (VecDeque::new(), VecDeque::new());
        let mut nows = 0u32;
        loop {
            tokio::select! {
                frame = line.next() => match frame {
                    Some(Ok(Frame::Text(text))) => {
                        if let Some(posted) = self.posted(&mut door, &text) {
                            said.push_back((self.in_a_while(), posted));
                        }
                    }
                    Some(Ok(Frame::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                Some(one) = hears.recv() => match one {
                    Some(one) => {
                        if let Some(from) = one.now_from() {
                            nows += 1;
                            if is_lost(nows) && self.held().lose {
                                self.held().heard(tab, &one);
                                continue;
                            }
                            self.only_newest(tab, &mut heard, from);
                        }
                        heard.push_back((self.in_a_while(), one));
                    }
                    // What waited is gone. The line is there anew, as after one that dropped.
                    None => {
                        heard.clear();
                        self.held().is_anew(tab);
                    }
                },
                () = due(&said) => if let Some((_, posted)) = said.pop_front() {
                    self.held().says(tab, posted);
                },
                () = due(&heard) => if let Some((_, next)) = heard.pop_front() {
                    if line.send(Frame::text(next.to_line())).await.is_err() {
                        break;
                    }
                    self.held().heard(tab, &next);
                }
            }
        }
        let mut held = self.held();
        held.tabs.remove(&tab);
        let goes = held.table.leaves(tab);
        held.pass(goes);
    }

    /// Of `now` from one only the newest counts: one that could have gone already, as the tab
    /// doesn't keep up, is let go.
    pub(super) fn only_newest(&self, tab: Tab, heard: &mut VecDeque<(Instant, Heard)>, from: Who) {
        let now = Instant::now();
        let old = |(at, one): &(Instant, Heard)| *at <= now && one.now_from() == Some(from);
        if let Some((_, old)) = heard.iter().position(old).and_then(|i| heard.remove(i)) {
            self.held().heard(tab, &old);
        }
    }

    /// Half of how slow the line is: a word goes to the table, and from there.
    pub(super) fn in_a_while(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.held().slow) / 2
    }

    /// What a page posted, through the same door as in YAPP. What's wrong with it is told.
    pub(super) fn posted(&self, door: &mut Door, text: &str) -> Option<Posted> {
        if let Some(wrong) = Wrong::read(text) {
            self.tell_for_game(wrong.words(self.ports.game));
            return None;
        }
        let before = door.counts();
        let posted = door.posted(text, std::time::Instant::now());
        if posted.is_none() {
            self.tell(wrong::refused(before, door.counts()).to_owned());
        }
        if let Some(Posted::Said(Said::Score { text })) = &posted {
            let text = text.text();
            if !text.is_empty() && GameScore::parse(text).is_err() {
                self.tell(wrong::NO_SCORE.to_owned());
                return None;
            }
        }
        posted
    }
}

impl Held {
    fn says(&mut self, tab: Tab, posted: Posted) {
        let (Posted::Listens | Posted::Said(_)) = posted else {
            return;
        };
        // That goes to their line in the channel, and opens none to the table.
        if let Posted::Said(Said::Score { text }) = posted {
            return self.table.goes_so(tab, text.text().trim());
        }
        // In YAPP too the page's line to the table opens with the first of these.
        let mut goes = self.table.sits(tab);
        if let Posted::Said(said) = posted {
            goes.extend(self.table.says(tab, said));
        }
        self.pass(goes);
    }
    /// What it comes to at the table goes to whom it's for.
    pub(super) fn pass(&mut self, goes: Vec<Goes>) {
        for one in goes {
            match one {
                Goes::To(tab, heard) => {
                    let Some(to) = self.tabs.get_mut(&tab).filter(|to| !to.over) else {
                        continue;
                    };
                    to.waits += size(&heard);
                    to.over = to.waits > MOST_WAITS;
                    let _ = to.to.send((!to.over).then_some(heard));
                }
                // One that doesn't read what it's told misses it.
                Goes::Program(happens) => {
                    if let Some(to) = &self.program {
                        let _ = to.try_send(happens);
                    }
                }
            }
        }
    }

    /// `one` doesn't wait for `tab` any more.
    fn heard(&mut self, tab: Tab, one: &Heard) {
        if let Some(to) = self.tabs.get_mut(&tab) {
            to.waits = to.waits.saturating_sub(size(one));
        }
    }

    /// Too much waited for `tab`: it begins anew.
    fn is_anew(&mut self, tab: Tab) {
        if let Some(to) = self.tabs.get_mut(&tab) {
            (to.waits, to.over) = (0, false);
        }
        let goes = self.table.line_drops(tab);
        self.pass(goes);
    }
}

/// What `heard` counts for while it waits.
fn size(heard: &Heard) -> usize {
    heard.to_line().len() + EACH
}

/// One in five of `now`, if some are to be lost.
fn is_lost(nth: u32) -> bool {
    nth.is_multiple_of(5)
}

/// When the first of them is due. Never, if there's none.
async fn due<T>(waits: &VecDeque<(Instant, T)>) {
    match waits.front() {
        Some((at, _)) => sleep_until(*at).await,
        None => pending().await,
    }
}
