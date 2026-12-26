//! Your own terminal: `yapp-term` offers it, you say yes, and what it tells goes to those
//! the server lists, until you stop, the shell ends, or the server can't say any more who
//! may see it.
//!
//! - Nothing is sent before the server said that you share ([`Share::begin`]), and nothing
//!   to nobody in particular: LiveKit would take that for everyone.
//! - What viewers get is what [`Terminal::next`] returns, in its order. One packet is on its
//!   way at a time and nothing waits behind it here, so the blank screen of a stop is next.
//! - `yapp-term` gives up on an app that doesn't read. So packets are taken all the time;
//!   those that can't be sent are dropped, and made up for by a full screen later.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;
use yapp_domain::{ChannelId, TerminalId, UserId};
use yapp_protocol::http::ErrorCode;
use yapp_terminal::View;
use yapp_terminal::local::{Tell, Terminal, Told, Why};
use yapp_terminal::wire::Update;

use super::yours::Yours;
use super::{PacketLine, TerminalStop, TerminalWatch, YourTerminal, changed, here, shared_by};
use crate::api::ApiError;
use crate::call::BoxFuture;
use crate::client::ClientEvent;
use crate::engine::Shared;

/// How long a packet may take to be on its way: less than `yapp-term` waits for the app.
const SENT_WITHIN: Duration = Duration::from_millis(1_500);
/// Between a packet that was lost and the full screen that makes up for it.
const MAKE_UP: Duration = Duration::from_secs(2);
/// How long clearing viewers' screens may take before the server is told all the same.
const CLEARED_WITHIN: Duration = Duration::from_secs(2);
/// How long the server may take to show you the share it said yes to.
const SHOWN_WITHIN: Duration = Duration::from_secs(10);
/// How often the server is told that you stopped, if it doesn't answer.
const TELL_STOP: u32 = 5;

/// A call's way to carry packets. Another one once its connection was replaced.
#[derive(Clone)]
struct Line {
    packets: Arc<dyn PacketLine>,
}

pub(super) struct Sharing {
    state: Mutex<YourTerminal>,
    line: watch::Sender<Option<Line>>,
    asks: OnceLock<mpsc::UnboundedSender<Ask>>,
    /// The last share the server heard the end of; your seat can have it a moment longer.
    over: Mutex<Option<TerminalId>>,
    /// What you see of it yourself: there exactly while it's on ([`set`]).
    yours: Mutex<Option<Yours>>,
}

impl Default for Sharing {
    fn default() -> Sharing {
        Sharing {
            state: Mutex::default(),
            line: watch::Sender::new(None),
            asks: OnceLock::new(),
            over: Mutex::default(),
            yours: Mutex::default(),
        }
    }
}

impl std::fmt::Debug for Sharing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Sharing").field(&*self.lock()).finish()
    }
}

#[derive(Debug)]
enum Ask {
    Offered(Terminal),
    Said(Said),
}

/// What the share under way hears.
#[derive(Debug)]
enum Said {
    Yes,
    Stop,
    /// You try out a role from now on: a terminal that asks is turned away, and one that's
    /// shared goes on.
    TryingOut,
    Listed {
        id: TerminalId,
        watchers: Vec<UserId>,
        fresh: Vec<UserId>,
    },
}

impl Sharing {
    fn lock(&self) -> MutexGuard<'_, YourTerminal> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn over(&self) -> MutexGuard<'_, Option<TerminalId>> {
        self.over.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn yours(&self) -> MutexGuard<'_, Option<Yours>> {
        self.yours.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How your own view of it is, while it's shared.
    pub(super) fn watch(&self) -> Option<TerminalWatch> {
        self.yours().as_ref().map(Yours::state)
    }

    pub(super) fn read<R>(&self, read: impl FnOnce(&View) -> R) -> Option<R> {
        self.yours().as_mut().map(|yours| yours.read(read))
    }

    pub(super) fn state(&self) -> YourTerminal {
        self.lock().clone()
    }

    pub(super) fn line_is(&self, line: Option<Arc<dyn PacketLine>>) {
        self.line.send_replace(line.map(|packets| Line { packets }));
    }

    pub(super) fn listed(&self, id: TerminalId, watchers: Vec<UserId>, fresh: Vec<UserId>) {
        self.ask(Ask::Said(Said::Listed {
            id,
            watchers,
            fresh,
        }));
    }

    pub(super) fn say_yes(&self) {
        self.ask(Ask::Said(Said::Yes));
    }

    pub(super) fn say_stop(&self) {
        self.ask(Ask::Said(Said::Stop));
    }

    pub(super) fn trying_out(&self) {
        self.ask(Ask::Said(Said::TryingOut));
    }

    fn ask(&self, ask: Ask) {
        if let Some(asks) = self.asks.get() {
            let _ = asks.send(ask);
        }
    }
}

pub(super) fn set(sh: &Shared, state: YourTerminal) {
    let sharing = &sh.calls.terminals.sharing;
    match state {
        YourTerminal::On { .. } => {
            sharing.yours().get_or_insert_default();
        }
        _ => *sharing.yours() = None,
    }
    let before = std::mem::replace(&mut *sharing.lock(), state.clone());
    if before != state {
        changed(sh, ClientEvent::TerminalChanged);
    }
}

/// `packet` leaves for those who watch: you see it too. Whether a full screen has to be
/// asked for, as something before it is missing.
pub(super) fn seen(sh: &Shared, packet: &[u8]) -> bool {
    let news = {
        let mut yours = sh.calls.terminals.sharing.yours();
        (yours.as_mut()).map_or_else(Default::default, |yours| yours.take(packet))
    };
    if news.tell {
        let user_id = sh.user.id;
        changed(sh, ClientEvent::TerminalScreen { user_id });
    }
    news.ask
}

/// What you answered about your terminal, for an app's tests ([`ClientHandle::pretend_answers`]).
///
/// [`ClientHandle::pretend_answers`]: crate::ClientHandle::pretend_answers
#[cfg(feature = "testing")]
#[derive(Debug)]
pub struct PretendAnswers(mpsc::UnboundedReceiver<Ask>);

#[cfg(feature = "testing")]
impl PretendAnswers {
    /// The next answer: yes, or no and stop alike.
    pub fn next_answer(&mut self) -> Option<bool> {
        loop {
            match self.0.try_recv().ok()? {
                Ask::Said(Said::Yes) => return Some(true),
                Ask::Said(Said::Stop) => return Some(false),
                Ask::Said(Said::Listed { .. } | Said::TryingOut) | Ask::Offered(_) => {}
            }
        }
    }
}

#[cfg(feature = "testing")]
pub(super) fn answers(sh: &Shared) -> PretendAnswers {
    let (asks, asked) = mpsc::unbounded_channel();
    let _ = sh.calls.terminals.sharing.asks.set(asks);
    PretendAnswers(asked)
}

pub(super) fn offer(sh: &Shared, terminal: Terminal) {
    match sh.calls.terminals.sharing.asks.get() {
        Some(asks) => {
            let _ = asks.send(Ask::Offered(terminal));
        }
        // An app without calls.
        None => refuse(terminal, Why::NoCall),
    }
}

/// Tells `yapp-term` why not, on a thread of its own as that may block.
fn refuse(terminal: Terminal, why: Why) {
    std::thread::spawn(move || terminal.tell(Tell::Refused { why }));
}

/// Takes the terminals offered, one at a time.
pub(super) async fn run(sh: Arc<Shared>) {
    let (asks, mut asked) = mpsc::unbounded_channel();
    let _ = sh.calls.terminals.sharing.asks.set(asks);
    let mut wake = sh.events.subscribe();
    let mut current: Option<(mpsc::UnboundedSender<Said>, tokio::task::JoinHandle<()>)> = None;
    loop {
        let ask = tokio::select! {
            () = sh.calls_end.cancelled() => break,
            Some(ask) = asked.recv() => ask,
            woke = wake.recv() => {
                if may_change_the_seat(&woke) {
                    // Awaited here: a yes to the next one is only passed on after it, so
                    // this can't end that.
                    tokio::select! {
                        () = sh.calls_end.cancelled() => break,
                        () = end_strays(&sh) => {}
                    }
                }
                continue;
            }
        };
        let busy = current.as_ref().filter(|(_, task)| !task.is_finished());
        match (ask, busy) {
            (Ask::Said(said), Some((share, _))) => {
                let _ = share.send(said);
            }
            (Ask::Said(_), None) => {}
            (Ask::Offered(terminal), Some(_)) => refuse(terminal, Why::AlreadySharing),
            (Ask::Offered(terminal), None) => match Share::of(&sh, terminal) {
                Ok((share, said)) => current = Some((said, crate::spawning::spawn(share.run()))),
                Err((terminal, why)) => refuse(terminal, why),
            },
        }
    }
    if let Some((said, task)) = current {
        drop(said);
        let _ = task.await;
    }
}

/// Whether what `woke` us can put a share on your seat, or end the one that runs here.
fn may_change_the_seat(woke: &Result<ClientEvent, broadcast::error::RecvError>) -> bool {
    use broadcast::error::RecvError;
    matches!(
        woke,
        Ok(ClientEvent::VoiceChanged | ClientEvent::TerminalChanged | ClientEvent::Connection(_))
            | Err(RecvError::Lagged(_))
    )
}

/// Ends a share that your seat has and none here runs: the request for one that you
/// cancelled can reach the server after the word that you stopped. Others would see it, and
/// you'd have no Stop.
async fn end_strays(sh: &Shared) {
    let sharing = &sh.calls.terminals.sharing;
    let runs = !matches!(
        sharing.state(),
        YourTerminal::Off | YourTerminal::Asking | YourTerminal::Stopped(_)
    );
    let Some(stray) = shared_by(sh, sh.user.id).filter(|_| !runs) else {
        return;
    };
    if *sharing.over() == Some(stray) {
        return;
    }
    match sh.api.stop_terminal().await {
        Ok(()) => *sharing.over() = Some(stray),
        Err(e) => tracing::warn!(error = %e, "couldn't end a terminal that isn't shared here"),
    }
}

/// Those who watch, and who of them needs a full screen.
#[derive(Debug, Default)]
struct Audience {
    /// As the server last said, for the share it said it of.
    listed: Option<(TerminalId, Vec<UserId>)>,
    /// A full screen was asked for them.
    waiting: HashSet<UserId>,
    /// The full screen that is being handed out goes to these.
    served: HashSet<UserId>,
}

impl Audience {
    fn list(&mut self, id: TerminalId, watchers: Vec<UserId>, fresh: Vec<UserId>) {
        self.waiting.extend(fresh);
        let listed = |user: &UserId| watchers.contains(user);
        self.waiting.retain(listed);
        self.served.retain(listed);
        self.listed = Some((id, watchers));
    }

    fn watchers(&self, id: TerminalId) -> &[UserId] {
        match &self.listed {
            Some((of, watchers)) if *of == id => watchers,
            _ => &[],
        }
    }

    /// Everyone who watches `id` needs a full screen.
    fn all_wait(&mut self, id: TerminalId) {
        self.waiting = self.watchers(id).iter().copied().collect();
    }

    /// Who gets `told` of the share `id`.
    fn of(&mut self, id: TerminalId, told: &Told) -> Vec<UserId> {
        match told {
            Told::Update(_) => self.watchers(id).to_vec(),
            Told::Fresh(packet) => {
                if let Ok(Update::Screen { part: [1, _], .. }) = serde_json::from_slice(packet) {
                    self.served = std::mem::take(&mut self.waiting);
                }
                let watchers = self.watchers(id).iter();
                watchers
                    .filter(|u| self.served.contains(u))
                    .copied()
                    .collect()
            }
        }
    }
}

/// A packet to pass on, and whom to say that it's done to.
type Passed = (Told, oneshot::Sender<()>);

/// One terminal, from its offer to its end.
struct Share {
    sh: Arc<Shared>,
    room: ChannelId,
    /// Dropped: `yapp-term` is hung up on.
    tells: Option<std::sync::mpsc::Sender<Tell>>,
    packets: mpsc::Receiver<Passed>,
    said: mpsc::UnboundedReceiver<Said>,
    wake: broadcast::Receiver<ClientEvent>,
    line: watch::Receiver<Option<Line>>,
    audience: Audience,
    /// Until when your seat may go without the share: the word on it can come after the
    /// yes. `None` once it was there.
    shown_by: Option<Instant>,
    /// The packet on its way: whether it was sent, and whom to say that it's done to.
    sending: Option<(BoxFuture<'static, bool>, oneshot::Sender<()>)>,
}

impl Share {
    /// Unless there is a reason why `terminal` can't be shared now.
    fn of(
        sh: &Arc<Shared>,
        terminal: Terminal,
    ) -> Result<(Share, mpsc::UnboundedSender<Said>), (Terminal, Why)> {
        let line = sh.calls.terminals.sharing.line.subscribe();
        let (Some(room), true) = (here(sh), line.borrow().is_some()) else {
            return Err((terminal, Why::NoCall));
        };
        if sh.api.trying_out().is_on() {
            return Err((terminal, Why::TryingOut));
        }
        if !sh
            .server_terminal
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err((terminal, Why::NotAllowed));
        }
        let Ok(handle) = terminal.handle() else {
            return Err((terminal, Why::Unknown));
        };
        let (to_share, said) = mpsc::unbounded_channel();
        let share = Share {
            sh: sh.clone(),
            room,
            tells: Some(teller(handle)),
            packets: packets_of(terminal),
            said,
            wake: sh.events.subscribe(),
            line,
            audience: Audience::default(),
            shown_by: None,
            sending: None,
        };
        Ok((share, to_share))
    }

    async fn run(mut self) {
        self.tell(Tell::Welcome);
        set(&self.sh, YourTerminal::Asking);
        if !self.is_wanted().await {
            // Nobody saw anything, and whoever said no knows it.
            self.hang_up();
            return set(&self.sh, YourTerminal::Off);
        }
        set(&self.sh, YourTerminal::Starting);
        let (id, why) = match self.begin().await {
            Ok(id) => {
                self.tell(Tell::Share);
                let why = self.carry(id).await;
                self.clear(id, &why).await;
                (Some(id), why)
            }
            Err(why) => {
                self.hang_up();
                (None, why)
            }
        };
        if self.say_stopped().await && id.is_some() {
            *self.sh.calls.terminals.sharing.over() = id;
        }
        set(&self.sh, YourTerminal::Stopped(why));
    }

    fn tell(&self, tell: Tell) {
        if let Some(tells) = &self.tells {
            let _ = tells.send(tell);
        }
    }

    /// From here on [`Terminal::next`] returns a blank screen for viewers, and then nothing.
    fn hang_up(&mut self) {
        self.tell(Tell::Stop);
        self.tells = None;
    }

    /// Whether the call goes on, and the server can say who may see what is shared in it.
    fn in_the_call(&self) -> Result<(), TerminalStop> {
        if *self.sh.state.borrow() != crate::client::ConnectionState::Online {
            return Err(TerminalStop::ServerLost);
        }
        match here(&self.sh) == Some(self.room) {
            true => Ok(()),
            false => Err(TerminalStop::Left),
        }
    }

    /// Whether the server still says that you share `id`. It can end a share while the call
    /// goes on, and says so only on your seat.
    fn still_shared(&mut self, id: TerminalId) -> Result<(), TerminalStop> {
        self.in_the_call()?;
        let shown = shared_by(&self.sh, self.sh.user.id);
        let early = self.shown_by.is_some_and(|by| Instant::now() < by);
        if !stands(id, shown, early) {
            return Err(TerminalStop::TakenAway);
        }
        if shown.is_some() {
            self.shown_by = None;
        }
        Ok(())
    }

    /// The person's answer; no, too, if they can't give one any more.
    async fn is_wanted(&mut self) -> bool {
        loop {
            tokio::select! {
                said = self.said.recv() => match said {
                    Some(Said::Yes) => return self.in_the_call().is_ok(),
                    Some(Said::Listed { .. }) => {}
                    Some(Said::Stop | Said::TryingOut) | None => return false,
                },
                _ = self.wake.recv() => if self.in_the_call().is_err() {
                    return false;
                },
                packet = self.packets.recv() => match packet {
                    // Nothing comes before the yes.
                    Some(_) => {}
                    None => return false,
                },
            }
        }
    }

    /// The server's yes. Until then nothing may be sent.
    async fn begin(&mut self) -> Result<TerminalId, TerminalStop> {
        let sh = self.sh.clone();
        let mut answer = Box::pin(async move { sh.api.share_terminal().await });
        loop {
            tokio::select! {
                said = self.said.recv() => match said {
                    Some(Said::Listed { id, watchers, fresh }) => {
                        self.audience.list(id, watchers, fresh);
                    }
                    Some(Said::Yes | Said::TryingOut) => {}
                    Some(Said::Stop) | None => return Err(TerminalStop::You),
                },
                _ = self.wake.recv() => self.in_the_call()?,
                answer = &mut answer => return answer.map(|share| share.id).map_err(why_not),
            }
        }
    }

    /// Asks the server to let you go on with the share `id` on a new connection to the
    /// call. A yes to one share is no yes to another: this never begins one.
    fn go_on(&self, id: TerminalId) -> BoxFuture<'static, Result<(), ApiError>> {
        let sh = self.sh.clone();
        Box::pin(async move { sh.api.go_on_with_terminal(id).await })
    }

    /// Passes on what `yapp-term` tells of the share `id`. Returns why that ended.
    async fn carry(&mut self, id: TerminalId) -> TerminalStop {
        // Everyone listed so far gets the first screen.
        self.audience.waiting.clear();
        self.show_watchers(id);
        self.shown_by = Some(Instant::now() + SHOWN_WITHIN);
        if let Err(why) = self.still_shared(id) {
            return why;
        }
        // After the media server was connected to anew, until ours has said yes again.
        // Nothing is sent meanwhile.
        let mut confirming: Option<BoxFuture<'static, _>> = None;
        let mut make_up: Option<Instant> = None;
        self.line.mark_unchanged();
        loop {
            tokio::select! {
                biased;
                said = self.said.recv() => match said {
                    Some(Said::Listed { id: of, watchers, fresh }) => {
                        let needed = !fresh.is_empty();
                        self.audience.list(of, watchers, fresh);
                        self.show_watchers(id);
                        if needed {
                            self.tell(Tell::Fresh);
                        }
                    }
                    Some(Said::Yes | Said::TryingOut) => {}
                    Some(Said::Stop) | None => return TerminalStop::You,
                },
                _ = self.wake.recv() => if let Err(why) = self.still_shared(id) {
                    return why;
                },
                () = at(self.shown_by) => if let Err(why) = self.still_shared(id) {
                    return why;
                },
                Ok(()) = self.line.changed() => {
                    let connected = self.line.borrow_and_update().is_some();
                    confirming = connected.then(|| self.go_on(id));
                    make_up = None;
                }
                answer = some(&mut confirming) => match answer {
                    Ok(()) => {
                        confirming = None;
                        make_up = Some(Instant::now());
                    }
                    Err(ApiError::Status { code: ErrorCode::NotFound, .. }) => {
                        return TerminalStop::TakenAway;
                    }
                    Err(e) => return why_not(e),
                },
                sent = sent(&mut self.sending) => if !sent {
                    make_up.get_or_insert(Instant::now() + MAKE_UP);
                },
                () = at(make_up), if confirming.is_none() => {
                    make_up = None;
                    self.audience.all_wait(id);
                    self.tell(Tell::Fresh);
                }
                packet = self.packets.recv(), if self.sending.is_none() => {
                    let Some(packet) = packet else {
                        return TerminalStop::ShellEnded;
                    };
                    let (Told::Update(told) | Told::Fresh(told)) = &packet.0;
                    if seen(&self.sh, told) {
                        self.tell(Tell::Fresh);
                    }
                    if confirming.is_none() {
                        self.pass_on(id, packet);
                    }
                }
            }
        }
    }

    /// Sends a packet to those it's for. Dropped if it's for nobody, or can't be sent now:
    /// then a new connection is on its way, with a full screen.
    fn pass_on(&mut self, id: TerminalId, (told, done): Passed) {
        let to = self.audience.of(id, &told);
        let line = self.line.borrow().clone();
        let Some(line) = line.filter(|_| !to.is_empty() && self.in_the_call().is_ok()) else {
            return;
        };
        let (Told::Update(packet) | Told::Fresh(packet)) = told;
        let to = to.iter().map(UserId::to_string).collect();
        let sending = line.packets.send(packet, to);
        let sent = async move {
            match tokio::time::timeout(SENT_WITHIN, sending).await {
                Ok(Ok(())) => true,
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "couldn't send a terminal's screen");
                    false
                }
                Err(_) => false,
            }
        };
        self.sending = Some((Box::pin(sent), done));
    }

    fn show_watchers(&self, id: TerminalId) {
        let watchers = self.audience.watchers(id).to_vec();
        set(&self.sh, YourTerminal::On { watchers });
    }

    /// Viewers get a blank screen, if they can still be reached.
    async fn clear(&mut self, id: TerminalId, why: &TerminalStop) {
        set(&self.sh, YourTerminal::Stopping);
        self.hang_up();
        if matches!(
            why,
            TerminalStop::Left | TerminalStop::ServerLost | TerminalStop::TakenAway
        ) {
            // The server has told them that it's over.
            return;
        }
        let clearing = async {
            loop {
                if self.sending.is_some() {
                    sent(&mut self.sending).await;
                }
                let Some(packet) = self.packets.recv().await else {
                    return;
                };
                self.pass_on(id, packet);
            }
        };
        if tokio::time::timeout(CLEARED_WITHIN, clearing)
            .await
            .is_err()
        {
            tracing::warn!("clearing viewers' screens took too long");
        }
    }

    /// The server hears that you stopped, whatever the reason: nobody may send in your name
    /// or be shown a share that has no strip here. Where the seat or the connection is
    /// gone, it knows. Whether it said so.
    async fn say_stopped(&mut self) -> bool {
        for attempt in 1..=TELL_STOP {
            if self.in_the_call().is_err() {
                return false;
            }
            let Err(e) = self.sh.api.stop_terminal().await else {
                return true;
            };
            tracing::warn!(error = %e, "couldn't say that the terminal isn't shared any more");
            tokio::time::sleep(Duration::from_millis(300) * attempt).await;
        }
        false
    }
}

/// Whether the share `id` goes on when your seat has `shown`; `early`: the word that it
/// began may still be on its way.
fn stands(id: TerminalId, shown: Option<TerminalId>, early: bool) -> bool {
    shown.map_or(early, |shown| shown == id)
}

/// Whether the packet on its way was sent, once that's known; then the next one may be
/// taken. Never resolves without one.
async fn sent(sending: &mut Option<(BoxFuture<'static, bool>, oneshot::Sender<()>)>) -> bool {
    let Some((sent, _)) = sending else {
        return std::future::pending().await;
    };
    let sent = sent.await;
    // Dropping it says that it's done.
    *sending = None;
    sent
}

async fn some<T>(future: &mut Option<BoxFuture<'static, T>>) -> T {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

async fn at(when: Option<Instant>) {
    match when {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn why_not(e: ApiError) -> TerminalStop {
    tracing::warn!(error = %e, "the server didn't let the terminal be shared");
    match e {
        ApiError::Status {
            code: ErrorCode::Forbidden | ErrorCode::UnknownEndpoint,
            ..
        } => TerminalStop::NotAllowed,
        ApiError::Status {
            code: ErrorCode::NotFound,
            ..
        } => TerminalStop::Left,
        ApiError::Status { message, .. } => TerminalStop::Failed(message),
        ApiError::Transport(_) => TerminalStop::Failed("the server didn't answer".into()),
        ApiError::TryingOut => TerminalStop::Failed(crate::trying_out::REFUSAL.into()),
    }
}

/// Tells `yapp-term` things in order, on a thread of its own as that may block. Dropping
/// the sender hangs up.
fn teller(terminal: Terminal) -> std::sync::mpsc::Sender<Tell> {
    let (tells, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for tell in told {
            if terminal.tell(tell).is_err() {
                break;
            }
        }
        terminal.hang_up();
    });
    tells
}

/// What `yapp-term` tells, one packet at a time: the next is taken only once this one's
/// sender is dropped.
fn packets_of(terminal: Terminal) -> mpsc::Receiver<Passed> {
    let (to, packets) = mpsc::channel(1);
    std::thread::spawn(move || {
        while let Ok(Some(told)) = terminal.next() {
            let (done, is_done) = oneshot::channel();
            if to.blocking_send((told, done)).is_err() {
                return;
            }
            let _ = is_done.blocking_recv();
        }
    });
    packets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(part: [u16; 2]) -> Told {
        let screen = Update::Screen {
            epoch: 1,
            n: 1,
            part,
            size: [80, 24],
            cursor: None,
            lines: Vec::new(),
            past: Vec::new(),
        };
        Told::Fresh(serde_json::to_vec(&screen).unwrap())
    }

    #[test]
    fn a_share_goes_on_only_while_the_seat_has_it_and_no_other() {
        let (id, other) = (TerminalId::new(), TerminalId::new());
        assert!(stands(id, Some(id), false));
        assert!(stands(id, None, true), "just begun");
        assert!(!stands(id, None, false));
        assert!(!stands(id, Some(other), false));
        assert!(
            !stands(id, Some(other), true),
            "nobody said yes to that one"
        );
    }

    #[test]
    fn a_full_screen_goes_only_to_those_who_needed_one_when_it_began() {
        let (id, ada, bob) = (TerminalId::new(), UserId::new(), UserId::new());
        let mut audience = Audience::default();
        audience.list(id, vec![ada, bob], vec![ada]);
        assert_eq!(audience.of(id, &whole([1, 2])), [ada]);
        // Bob asks between two parts: they'd make no screen for him.
        audience.list(id, vec![ada, bob], vec![bob]);
        assert_eq!(audience.of(id, &whole([2, 2])), [ada]);
        assert_eq!(audience.of(id, &whole([1, 1])), [bob], "his own");
        assert_eq!(audience.of(id, &whole([1, 1])), [], "nobody asked");
    }

    #[test]
    fn whoever_is_off_the_list_gets_nothing_more_of_anything() {
        let (id, ada, bob) = (TerminalId::new(), UserId::new(), UserId::new());
        let mut audience = Audience::default();
        audience.list(id, vec![ada, bob], vec![ada, bob]);
        assert_eq!(audience.of(id, &whole([1, 3])).len(), 2);
        audience.list(id, vec![bob], vec![]);
        assert_eq!(audience.of(id, &whole([2, 3])), [bob]);
        assert_eq!(audience.of(id, &Told::Update(vec![])), [bob]);
        let another = TerminalId::new();
        assert_eq!(
            audience.of(another, &Told::Update(vec![])),
            [],
            "not its list"
        );
    }
}
