//! `yapp-panel run`: keeps the panel in this folder going. It starts the maker's program
//! when a page is due and when someone presses, one at a time, sends its pages, and says in
//! this window what went wrong.
//!
//! Never printed or kept: the token, the code, who pressed, the page, and what the program
//! says to people. Only what the program itself writes as errors, or instead of an answer,
//! is shown.

use std::io::{IsTerminal as _, Write as _, stdin};
use std::path::Path;
use std::pin::pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow, bail};
use time::OffsetDateTime;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout_at};
use url::Url;
use yapp_app_content::program::PRESS;
use yapp_bot::bot::UNHANDLED;
use yapp_bot::{Bot, Client, Error, Interaction, PanelPage, WENT_WRONG};
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_helper_program::talk::Tell;
use yapp_protocol::events::Event;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::interactions::InteractionAction;

use super::check::{self, FOR_A_PAGE};
use super::computer::{self, Computer};
use super::contract::{self, Answer, Asked, By, Kind, Press, Used, Why, Written};
use super::crowd::{Crowd, Entry};
use super::folder::Panel;
use super::game;
use super::link::{
    Folder, Link, NEW_CODE, Origin, is_refused, is_switched_off, is_unknown, no_longer_linked,
    not_linked,
};
use super::program::{Failure, Program, Stop};
use super::turns::{Awake, Places, Turn};
use crate::process::Interrupts;
use crate::{Output, newer, shown, terminal_safe};

/// How long a press may wait for its turn. The server takes an answer for two minutes.
const FOR_A_TURN: Duration = Duration::from_secs(90);
/// Presses that wait at once. More than that wouldn't get their turn.
const PRESSES: usize = 200;
/// How often to ask where the panel is, in case an event was lost.
const LOOK: Duration = Duration::from_secs(10 * 60);
/// How often to look at the clock on the wall, whatever else is due.
const NAP: Duration = Duration::from_secs(10);
/// How often to ask whether an app that was switched off is on again.
const SWITCHED_ON: Duration = Duration::from_secs(60);
/// When the server can't be reached.
const TRY_AGAIN: Duration = Duration::from_secs(15);
/// What a paste put in the window comes within this.
const TYPED_BEFORE: Duration = Duration::from_millis(300);
/// How long a page without `fresh_for` is true: so many times `every`, and at least this.
const TIMES_EVERY: u32 = 3;
const FRESH_FOR: Duration = Duration::from_secs(180);

/// How often a message is tried, and the longest to wait before the next time: everyone else
/// waits meanwhile.
const POST_TRIES: u32 = 3;
const FOR_A_POST: Duration = Duration::from_secs(5);

const NO_POST: &str = "The program wants to post in the chat, but this panel may not. In YAPP, \
     on the app's page, tick \"Write messages in the chat\".";

/// What the maker reads once, whose bot has something for everyone.
const ONLY_THEM: &str = "This answer was for everyone, but only whoever asked gets it. If \
     everyone should, tick \"Write messages in the chat\" in YAPP, on the app's page.";

/// Said once, when a folder with a bot has the code of something else.
const NO_COMMAND: &str = "It has no command in YAPP, so nobody can write to it. Was the code for a \
     panel?";

/// Where it says how it goes.
#[derive(Clone)]
pub struct Window {
    pub out: Output,
    /// Who started it, if that's the app and not somebody in a terminal.
    pub app: Option<Tells>,
}

/// Hears what isn't for people.
pub type Tells = Arc<dyn Fn(Tell) + Send + Sync>;

impl From<Output> for Window {
    fn from(out: Output) -> Window {
        Window { out, app: None }
    }
}

/// How keeping it going ended.
#[derive(Debug)]
pub(crate) enum Ended {
    /// It wasn't linked: the program isn't as it has to be.
    NotLinked(ExitCode),
    /// It isn't this folder's to run any more.
    ForGood,
    /// Something broke, which may be gone the next time.
    Broke,
}

/// `yapp-panel run`: link the folder first if there's a `link` (a server and a code).
pub async fn run(folder: &Path, link: Option<(&Url, &str)>) -> Result<ExitCode> {
    let out: Output = Arc::new(|text| {
        for line in text.lines() {
            println!("{}", terminal_safe(line));
        }
    });
    let panel = Panel::in_folder(folder)?;
    let held = Folder::hold(folder, Computer::this())?;
    let held = held.with_token_in(computer::own_folder().as_deref());
    // Asked before Ctrl-C is ours: nobody would hear it while this waits for an answer.
    let may = match link {
        Some((server, code)) => (may_link_anew(&held).await?).then_some(Way::Anew(server, code)),
        None => may_go_on(&held, &out)?,
    };
    let Some(way) = may else {
        out("Nothing was changed.".to_owned());
        return Ok(ExitCode::FAILURE);
    };
    let mut interrupts = Interrupts::new()?;
    let stop = Stop::default();
    let going = async {
        tokio::select! {
            ended = keep_going(folder, &panel, &held, way, Arc::clone(&out).into(), &stop) => ended,
            never = newer::tell(Arc::clone(&out)) => match never {},
        }
    };
    let done = stop.or(going, async || interrupts.next().await).await;
    match done.transpose()? {
        None => Ok(ExitCode::SUCCESS),
        Some(Ended::NotLinked(code)) => Ok(code),
        Some(Ended::ForGood | Ended::Broke) => Ok(ExitCode::FAILURE),
    }
}

/// A folder that keeps another panel going is only linked anew if somebody says so. A link
/// that doesn't work any more is no loss.
async fn may_link_anew(held: &Folder) -> Result<bool> {
    let Some(link) = held.link().unwrap_or_default() else {
        return Ok(true);
    };
    if !held.may_still_work(&link).await {
        return Ok(true);
    }
    let (name, server) = (quoted(&link.name), shown(&link.server));
    let already = format!("This folder is linked to {name} on {server} already.");
    is_yes(&already, "Link it anew?", "Start it without --link.")
}

/// A folder that came from elsewhere may be somebody else's: their panel would run here, as
/// them, or their program as yours.
fn may_go_on(held: &Folder, out: &Output) -> Result<Option<Way<'static>>> {
    let link = held.link()?.ok_or_else(not_linked)?;
    if !held.has_token(&link) {
        bail!(
            "What opens {} isn't here: it stays on the computer that was linked, {}. {NEW_CODE}",
            link.name,
            link.computer
        );
    }
    let (name, server) = (quoted(&link.name), shown(&link.server));
    let mut why = match held.origin(&link) {
        Origin::Here => return Ok(Some(Way::On(link, Token::Moves))),
        // One from before that starts by itself, such as at login: it goes on as it did.
        Origin::Unsure if !stdin().is_terminal() => {
            return Ok(Some(Way::On(link, Token::Stays)));
        }
        Origin::Unsure => format!(
            "This folder is linked to {name} on {server}. What opens {name} is still in the \
             folder, as it was in YAPP before, so this can't tell whether it's yours or somebody \
             gave it to you: then their program would run here."
        ),
        Origin::Elsewhere => format!(
            "This folder was linked to {name} on {server} in another place or by another \
             computer, called {}. If somebody gave it to you, their program would run here.",
            quoted(&link.computer)
        ),
    };
    if let Some(e) = held.why_it_stays() {
        why += &format!(
            " What opens {name} can't be kept in a folder of YAPP's own ({e}), so this is asked at \
             every start."
        );
    }
    let yes = is_yes(
        &why,
        "Is it yours, and should it go on from here?",
        "Start it in a terminal to say that it's yours, or get a new code in YAPP.",
    )?;
    if !yes {
        return Ok(None);
    }
    let brought = held.bring_here(&link).unwrap_or_else(|e| {
        out(format!(
            "This couldn't be written down, so it's asked again at the next start ({e:#}). All else \
             goes on as before."
        ));
        link
    });
    Ok(Some(Way::On(brought, Token::Moves)))
}

/// A name from a folder, as it's said in a question about it.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "'"))
}

/// How the folder comes to its link.
#[derive(Debug)]
pub(crate) enum Way<'a> {
    /// With a code, on this server.
    Anew(&'a Url, &'a str),
    /// It has this one: the same that was asked about, whatever is in the folder by now.
    On(Link, Token),
}

/// What becomes of a token that's still in its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token {
    /// Out of it.
    Moves,
    /// It's left there: nobody was there to say whose the folder is.
    Stays,
}

/// Ask `question` about what `is`. Where nobody can answer, `otherwise` says what to do. What
/// was typed or pasted before the question is no answer to it.
fn is_yes(is: &str, question: &str, otherwise: &str) -> Result<bool> {
    if !stdin().is_terminal() {
        bail!("{is} {otherwise}");
    }
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in stdin().lines() {
            if tell.send(line).is_err() {
                break;
            }
        }
    });
    std::thread::sleep(TYPED_BEFORE);
    // Half a line too, where the system can.
    #[cfg(unix)]
    let _ = nix::sys::termios::tcflush(stdin(), nix::sys::termios::FlushArg::TCIFLUSH);
    while told.try_recv().is_ok() {}
    print!("{} {question} [y/N] ", terminal_safe(is));
    std::io::stdout().flush()?;
    let said = told.recv().unwrap_or_else(|_| Ok(String::new()))?;
    Ok(matches!(said.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub(crate) async fn keep_going(
    folder: &Path,
    panel: &Panel,
    held: &Folder,
    way: Way<'_>,
    window: Window,
    stop: &Stop,
) -> Result<Ended> {
    let out = Arc::clone(&window.out);
    let game = match &panel.game {
        None => None,
        Some(run) => {
            let game = Program::find(run.clone(), folder).await;
            Some(game.map_err(|e| anyhow!("The game: {e}"))?.stopped_by(stop))
        }
    };
    let (program, link) = match way {
        Way::Anew(server, code) => {
            let (program, report) = check::try_out(panel, folder, None, &[], stop).await;
            let Some(program) = program.filter(|_| report.ok) else {
                out(report.words());
                if window.app.is_none() {
                    out("Nothing was linked, so your code is still good.".to_owned());
                }
                return Ok(Ended::NotLinked(report.exit_code()));
            };
            let link = held.link_to(server, code).await?;
            window.tell(Tell::Linked);
            out(format!("Linked to {}.", link.name));
            if held.token_is_in_it() && held.looks_shared() {
                out(
                    "This folder looks synced or shared. Whoever gets its .yapp folder can speak \
                     as your panel, so better move it to one only you have."
                        .to_owned(),
                );
            }
            (program, link)
        }
        Way::On(link, token) => {
            let moved = match token {
                Token::Moves => held.move_token_out(&link),
                Token::Stays => {
                    out(format!(
                        "What opens {} is still in this folder, in .yapp, and whoever gets the \
                         folder gets that. Start this once in a terminal to move it out.",
                        link.name
                    ));
                    Ok(None)
                }
            };
            match &moved {
                Ok(None) => {}
                Ok(Some(_)) => out(format!(
                    "What opens {} was in this folder. It's in a folder of YAPP's own on this \
                     computer now, so whoever gets this one doesn't get that. If you ever gave \
                     this folder to anybody, get a new code in YAPP: what's in their copy still \
                     works.",
                    link.name
                )),
                Err(e) => out(format!(
                    "What opens {} is still in this folder, in .yapp: it couldn't be moved to a \
                     folder of YAPP's own ({e:#}). All else goes on as before. Don't give .yapp to \
                     anybody.",
                    link.name
                )),
            }
            let link = moved.ok().flatten().unwrap_or(link);
            let program = Program::find(panel.run.clone(), folder).await;
            let program = program.map_err(|e| anyhow!("{e}"))?;
            (program.stopped_by(stop), link)
        }
    };
    let client = held.client(&link)?;
    let done = serve(
        client,
        (program, game),
        (panel.kind, panel.every),
        &link,
        window.clone(),
        Times::default(),
    );
    let ended = done.await;
    let how = match &ended {
        e if is_refused(e) => Ended::ForGood,
        Error::Replaced => Ended::ForGood,
        _ => Ended::Broke,
    };
    if window.app.is_some() && is_refused(&ended) {
        // `serve` ends with this only once the server said itself that it doesn't know this token
        // (`comes_back`). Without it the app sees that a start takes a code.
        held.forget_token(&link);
    }
    out(match ended {
        e if is_refused(&e) && window.app.is_some() => format!(
            "This computer isn't linked to {} any more. Another one was linked, its link was \
             ended, or the app was removed. Press Start to link this one again.",
            link.name
        ),
        e if is_refused(&e) => no_longer_linked(&link.name),
        Error::Replaced => format!(
            "{} runs in another place now, with the same link. Only one can.",
            link.name
        ),
        e => e.to_string(),
    });
    Ok(how)
}

impl Window {
    fn tell(&self, tell: Tell) {
        if let Some(app) = &self.app {
            app(tell);
        }
    }
}

/// How long things take: a test may have them shorter.
#[derive(Clone, Copy, Debug)]
pub struct Times {
    /// How often to look whether the app is switched on again.
    pub look: Duration,
    /// What a bot has for an answer: everyone who wrote after them waits.
    pub for_an_answer: Duration,
    pub(crate) game: game::Times,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            look: SWITCHED_ON,
            // What `check` gives it.
            for_an_answer: FOR_A_PAGE,
            game: game::Times::default(),
        }
    }
}

/// Until it can't go on, and why. An app that's switched off may be switched on again: that's
/// looked for every so often. The second program is that of the game beside it, if there's one.
pub async fn serve(
    client: Client,
    programs: (Program, Option<Program>),
    (kind, every): (Kind, Option<Duration>),
    link: &Link,
    window: impl Into<Window>,
    times: Times,
) -> Error {
    let window = window.into();
    loop {
        let (client, programs) = (client.clone(), programs.clone());
        let me = client.clone();
        let ended = connected(client, programs, (kind, every), link, window.clone(), times).await;
        if !is_refused(&ended) || !comes_back(&me, &link.name, &window.out, times.look).await {
            return ended;
        }
    }
}

/// The token was refused. Whether it's taken again, however long that takes; not if the server
/// doesn't know it any more.
async fn comes_back(client: &Client, name: &str, out: &Output, look: Duration) -> bool {
    let (mut off, mut away) = (false, false);
    loop {
        match client.me().await {
            Err(e) if is_unknown(&e) => return false,
            Err(e) if is_switched_off(&e) => {
                if !std::mem::replace(&mut off, true) {
                    out(said_at(&format!(
                        "{name} is switched off in YAPP. This goes on once it's switched on again."
                    )));
                }
            }
            Err(e) => {
                if !std::mem::replace(&mut away, true) {
                    out(no_answer(&e));
                }
            }
            Ok(_) if off => {
                out(said_at(&format!("{name} is switched on again.")));
                return true;
            }
            // It was off for a moment only.
            Ok(_) => {
                sleep(look).await;
                return true;
            }
        }
        sleep(look).await;
    }
}

async fn connected(
    client: Client,
    (program, game): (Program, Option<Program>),
    (kind, every): (Kind, Option<Duration>),
    link: &Link,
    window: Window,
    times: Times,
) -> Error {
    let out = Arc::clone(&window.out);
    let has_game = game.is_some();
    let (pressed, presses) = mpsc::channel(PRESSES);
    let moved = Arc::new(Notify::new());
    let over = Arc::new(watch::Sender::new(false));
    let runner = Runner {
        client: client.clone(),
        program,
        kind,
        every,
        for_an_answer: times.for_an_answer,
        link: link.clone(),
        window,
        presses,
        moved: Arc::clone(&moved),
        over: Arc::clone(&over),
        places: Places::new(every),
        look: Instant::now(),
        awake: Awake::new(Instant::now(), SystemTime::now()),
        away: false,
        said_where: false,
        said_no_post: false,
    };
    let name = link.name.clone();
    let (written, bots_name, bots_out) = (pressed.clone(), name.clone(), Arc::clone(&out));
    let crowd = Crowd::default();
    let plays = {
        let (client, out, over) = (
            client.clone(),
            Arc::clone(&runner.window.out),
            Arc::clone(&over),
        );
        async move {
            match game {
                Some(game) => game::keep_going(client, game, out, times.game, over).await,
                None => std::future::pending().await,
            }
        }
    };
    let bot = Bot::new(client)
        .other_buttons(move |i| used(i, pressed.clone(), name.clone(), Arc::clone(&out)))
        .other_commands(move |i| {
            let entry = crowd.enter(i.user().id, Instant::now());
            let (written, name, out) = (written.clone(), bots_name.clone(), Arc::clone(&bots_out));
            async move {
                match entry {
                    // Held until the answer is sent.
                    Entry::Answer(_place) => used(i, written, name, out).await,
                    Entry::Refuse(why) => i.reply_private(why).await,
                    Entry::Ignore => i.ack().await,
                }
            }
        })
        .on_event(move |_, event| {
            if matches!(event.event, Event::PanelAdded(_) | Event::PanelRemoved(_)) {
                moved.notify_one();
            }
            async { Ok(()) }
        });
    let (mut runs, mut plays) = (pin!(runner.run()), pin!(plays));
    // Whichever can't go on, both programs may be in the middle of their notes.
    let ended = tokio::select! {
        ended = bot.run() => ended.err().unwrap_or_else(connection_ended),
        e = &mut runs => {
            over.send_replace(true);
            if has_game {
                let _ = plays.await;
            }
            return e;
        }
        e = &mut plays => {
            over.send_replace(true);
            let _ = runs.await;
            return e;
        }
    };
    over.send_replace(true);
    let _ = runs.await;
    if has_game {
        let _ = plays.await;
    }
    ended
}

pub(crate) async fn is_over(over: &watch::Sender<bool>) {
    // It can't fail while there's a sender, which is here.
    let _ = over.subscribe().wait_for(|over| *over).await;
}

pub(crate) fn connection_ended() -> Error {
    Error::Network("the connection ended".to_owned())
}

/// Someone who pressed or wrote, and waits.
struct Waiting {
    channel: ChannelId,
    used: Used,
    /// Nothing may be posted for them.
    private_only: bool,
    /// The program has to be done by then.
    until: Instant,
    /// It's their turn. If this can't be sent, they were told already that it's too late.
    turn: oneshot::Sender<()>,
    answer: oneshot::Sender<Reply>,
}

/// What a press is answered with.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// Only to them.
    Say(String),
    /// In the chat.
    Post(String),
    Nothing,
    WentWrong,
}

/// Answer one press or message, once the program had its turn with it. It never fails: the server
/// would send it again, and the program did what it does.
async fn used(
    i: Interaction,
    presses: mpsc::Sender<Waiting>,
    name: String,
    out: Output,
) -> yapp_bot::Result<()> {
    let now = Instant::now();
    let by = By {
        id: i.user().id,
        name: i.user().display_name.clone(),
    };
    let used = match &i.data().action {
        InteractionAction::WidgetButton { custom_id, row, .. } => Used::Press(Press {
            button: custom_id.clone(),
            row: row.clone(),
            by,
            pressed_at: OffsetDateTime::now_utc(),
        }),
        InteractionAction::Command { text, .. } => Used::Written(Written {
            text: text.clone(),
            by,
            written_at: OffsetDateTime::now_utc(),
        }),
        _ => return i.reply_private(UNHANDLED).await,
    };
    let what = used.what();
    let (turn, my_turn) = oneshot::channel();
    let (answer, answered) = oneshot::channel();
    let waiting = Waiting {
        channel: i.channel_id(),
        used,
        private_only: i.private_only(),
        until: now + PRESS,
        turn,
        answer,
    };
    let gets_a_turn =
        presses.try_send(waiting).is_ok() && gets_its_turn(my_turn, now + FOR_A_TURN).await;
    let reply = match gets_a_turn {
        true => answered.await.unwrap_or(Reply::WentWrong),
        false => {
            out(said_at(&format!(
                "{what}: it waited too long, so it wasn't run"
            )));
            Reply::Say(format!(
                "{name} has too much to do right now, so nothing happened. Try again in a while."
            ))
        }
    };
    let sent = match reply {
        Reply::Say(words) => i.reply_private(words).await,
        Reply::Post(words) => i.reply(words).await.map(drop),
        Reply::Nothing => i.ack().await,
        Reply::WentWrong => i.reply_private(WENT_WRONG).await,
    };
    if let Err(e) = sent
        && !matches!(e, Error::OnlyTried | Error::PrivateOnly)
    {
        out(said_at(&format!("{what}: the answer didn't arrive: {e}")));
    }
    Ok(())
}

/// Whether the panel may write in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chat {
    Open,
    /// Only its maker sees the panel.
    Tried,
    /// The box for it isn't ticked.
    NoBox,
    Closed,
}

/// Whether its turn comes `until` then. If not, it never will: `turn` can't be sent any more.
async fn gets_its_turn(mut turn: oneshot::Receiver<()>, until: Instant) -> bool {
    match timeout_at(until, &mut turn).await {
        Ok(came) => came.is_ok(),
        Err(_) => {
            turn.close();
            turn.try_recv().is_ok()
        }
    }
}

/// Runs the program, one thing at a time.
struct Runner {
    client: Client,
    program: Program,
    kind: Kind,
    every: Option<Duration>,
    for_an_answer: Duration,
    link: Link,
    window: Window,
    presses: mpsc::Receiver<Waiting>,
    /// The panel was added somewhere, or taken away.
    moved: Arc<Notify>,
    /// The connection ended for good: what's under way is the last.
    over: Arc<watch::Sender<bool>>,
    places: Places,
    /// When to ask where the panel is.
    look: Instant,
    awake: Awake,
    /// The server couldn't be reached the last time, and that was said.
    away: bool,
    said_where: bool,
    /// The maker was told that this bot may only answer whoever asks.
    said_no_post: bool,
}

impl Runner {
    /// Until the server doesn't know this computer any more, or it's all over.
    async fn run(mut self) -> Error {
        loop {
            if *self.over.borrow() {
                return connection_ended();
            }
            if let Err(e) = self.step().await {
                return e;
            }
        }
    }

    /// One thing. An error ends it all.
    async fn step(&mut self) -> yapp_bot::Result<()> {
        let now = Instant::now();
        if self.awake.slept(now, SystemTime::now()) {
            self.places.slept(now);
            self.look = now;
        }
        if self.look <= Instant::now() {
            return self.look_where().await;
        }
        if let Ok(waiting) = self.presses.try_recv() {
            return self.pressed(waiting).await;
        }
        match self.places.next(Instant::now()) {
            Turn::Send(channel) => self.send(channel).await,
            Turn::Run(channel, why) => self.due(channel, why).await,
            Turn::Wait(until) => {
                let until = until.map_or(self.look, |at| at.min(self.look));
                let until = until.min(now + NAP);
                tokio::select! {
                    Some(waiting) = self.presses.recv() => self.pressed(waiting).await,
                    () = self.moved.notified() => {
                        self.look = Instant::now();
                        Ok(())
                    }
                    () = is_over(&self.over) => Ok(()),
                    () = sleep_until(until) => Ok(()),
                }
            }
        }
    }

    async fn look_where(&mut self) -> yapp_bot::Result<()> {
        let mut has_command = false;
        let list = match self.kind {
            Kind::Panel => self.client.panels().await,
            // It's nowhere in particular: only whether the server still knows it.
            Kind::Bot => self.client.me().await.map(|me| {
                has_command = me.scopes.iter().any(|s| s == "commands");
                Vec::new()
            }),
        };
        let now = Instant::now();
        self.look = now + LOOK;
        match list {
            Ok(list) => {
                self.back();
                self.places.found(list, now);
                if !std::mem::replace(&mut self.said_where, true) {
                    let (name, server) = (&self.link.name, shown(&self.link.server));
                    let place = match self.places.len() {
                        _ if has_command => "It answers in YAPP.".to_owned(),
                        _ if self.kind == Kind::Bot => NO_COMMAND.to_owned(),
                        0 => "Nobody added it to a channel yet.".to_owned(),
                        1 => "It's in 1 channel.".to_owned(),
                        n => format!("It's in {n} channels."),
                    };
                    let stops = match self.window.app {
                        None => " Keep this window open; Ctrl-C stops it.",
                        Some(_) => "",
                    };
                    (self.window.out)(format!("{name} on {server} is running. {place}{stops}"));
                    self.window.tell(Tell::Running);
                }
                Ok(())
            }
            Err(e) => {
                self.look = now + self.trouble(e)?;
                Ok(())
            }
        }
    }

    /// A page is due in `channel`.
    async fn due(&mut self, channel: ChannelId, why: Why) -> yapp_bot::Result<()> {
        let asked = Asked {
            why,
            channel,
            maker: self.link.maker,
            used: None,
            check: false,
        };
        let answer = self.ask("page", &asked, FOR_A_PAGE).await;
        let now = Instant::now();
        self.places.ran(channel, answer.is_none(), now);
        let Some(answer) = answer else {
            return Ok(());
        };
        self.show(channel, answer.page).await?;
        if let Some(post) = answer.post {
            match self.chat(channel).await? {
                Chat::Open => self.post(channel, post).await?,
                Chat::Tried => (self.window.out)(said_at(
                    "a message for the chat wasn't posted: only you see this panel yet",
                )),
                Chat::NoBox | Chat::Closed => {}
            }
        }
        Ok(())
    }

    /// Somebody's turn. The page goes before the answer, so the chat never says more than the
    /// panel.
    async fn pressed(&mut self, waiting: Waiting) -> yapp_bot::Result<()> {
        let Waiting {
            channel,
            used,
            private_only,
            until,
            turn,
            answer,
        } = waiting;
        if turn.send(()).is_err() {
            return Ok(());
        }
        let started = Instant::now();
        let what = used.what();
        let by_maker = used.by().id == self.link.maker;
        let asked = Asked {
            why: used.why(),
            channel,
            maker: self.link.maker,
            used: Some(used),
            check: false,
        };
        let limit = match self.kind {
            Kind::Panel => until - started,
            Kind::Bot => self.for_an_answer.min(until - started),
        };
        let gave = self.ask(&what, &asked, limit).await;
        let Some(gave) = gave else {
            let reply = match self.kind {
                // The one who can do something about it.
                Kind::Bot if by_maker => Reply::Say(match self.window.app {
                    None => format!(
                        "That went wrong. The window where {} runs says why: copy that to your AI.",
                        self.link.name
                    ),
                    Some(_) => format!(
                        "That went wrong. \"What it says\" on {}'s page, in Apps, says why: copy \
                         that for your AI.",
                        self.link.name
                    ),
                }),
                Kind::Bot | Kind::Panel => Reply::WentWrong,
            };
            let _ = answer.send(reply);
            return Ok(());
        };
        let took = started.elapsed().as_secs_f32();
        (self.window.out)(said_at(&format!("{what}: answered in {took:.1} s")));
        if self.kind == Kind::Bot {
            let reply = self.in_words(gave, private_only).await?;
            let _ = answer.send(reply);
            return Ok(());
        }
        self.show(channel, gave.page).await?;

        let (reply, post) = match (gave.say, gave.post) {
            (None, None) => (Reply::Nothing, None),
            (Some(say), None) => (Reply::Say(say), None),
            // They'd be told that they can't, though there's an answer for them.
            (Some(say), Some(_)) if private_only => (Reply::Say(say), None),
            (say, Some(post)) => match (say, self.chat(channel).await?) {
                (Some(say), Chat::Open) => (Reply::Say(say), Some(post)),
                (None, Chat::Open) => (Reply::Post(post), None),
                (say, Chat::Tried) => (Reply::Say(only_tried(say, &post)), None),
                // The one who can do something about it, and may not look at this window.
                (say, Chat::NoBox) if by_maker => {
                    let said: Vec<String> = say.into_iter().chain([NO_POST.to_owned()]).collect();
                    (Reply::Say(said.join("\n\n")), None)
                }
                (Some(say), _) => (Reply::Say(say), None),
                (None, _) => (Reply::Nothing, None),
            },
        };
        let _ = answer.send(reply);
        match post {
            Some(post) => self.post(channel, post).await,
            None => Ok(()),
        }
    }

    /// What a bot answers. What's for everyone goes to whoever asked, if everyone may not have it.
    async fn in_words(&mut self, gave: Answer, private_only: bool) -> yapp_bot::Result<Reply> {
        Ok(match (gave.say, gave.post) {
            (Some(say), _) => Reply::Say(say),
            (None, Some(post)) if !private_only && self.may_write().await? => Reply::Post(post),
            (None, Some(post)) => Reply::Say(post),
            (None, None) => Reply::Say(format!("{} has no answer to that.", self.link.name)),
        })
    }

    /// Whether the box for it is ticked. It can be meanwhile, so it's asked each time.
    async fn may_write(&mut self) -> yapp_bot::Result<bool> {
        let may = match self.client.me().await {
            Ok(me) => me.scopes.iter().any(|s| s == "messages:write"),
            Err(e) => {
                self.trouble(e)?;
                return Ok(false);
            }
        };
        if !may && !std::mem::replace(&mut self.said_no_post, true) {
            (self.window.out)(said_at(ONLY_THEM));
        }
        Ok(may)
    }

    /// Run the program. If there's no answer to use, this window says why.
    async fn ask(&self, what: &str, asked: &Asked, limit: Duration) -> Option<Answer> {
        // For a bot, whoever wrote hears that it went wrong.
        let (can, last) = match self.kind {
            Kind::Panel => ("show", " The last good page stays."),
            Kind::Bot => ("say", ""),
        };
        let (gave, errors) = match self.program.once(asked, limit).await {
            Ok(ran) => (contract::read(&ran.wrote, self.kind), ran.errors),
            Err(why) => {
                (self.window.out)(said_at(&format!("{what}: {why}{last}")));
                if let Failure::Ended { errors, .. } = &why {
                    self.errors(errors);
                }
                return None;
            }
        };
        self.errors(&errors);
        match gave {
            Ok(answer) => Some(answer),
            Err(problems) => {
                let name = &self.link.name;
                (self.window.out)(said_at(&format!(
                    "{what}: {name} can't {can} this.{last}\n{}",
                    check::list(&problems)
                )));
                None
            }
        }
    }

    fn errors(&self, errors: &str) {
        if !errors.is_empty() {
            (self.window.out)(check::as_errors(errors));
        }
    }

    /// A page the program gave, if it did: sent now, unless that's too soon.
    async fn show(
        &mut self,
        channel: ChannelId,
        page: Option<yapp_app_content::page::Page>,
    ) -> yapp_bot::Result<()> {
        let Some(page) = page else {
            return Ok(());
        };
        let fresh_for = page.fresh_for.or_else(|| {
            let holds = (self.every?.saturating_mul(TIMES_EVERY)).max(FRESH_FOR);
            u32::try_from(holds.as_secs()).ok()
        });
        let page = PanelPage::of(page.content, fresh_for);
        self.places.gave(channel, page, fresh_for, Instant::now());
        // The answer to a press waits for it: that's two seconds at most, unless the server
        // said to wait.
        match self.places.waiting(channel) {
            Some((at, _)) if at <= Instant::now() + FOR_A_MOMENT => {
                sleep_until(at).await;
                self.send(channel).await
            }
            _ => Ok(()),
        }
    }

    async fn send(&mut self, channel: ChannelId) -> yapp_bot::Result<()> {
        let Some((_, page)) = self.places.waiting(channel) else {
            return Ok(());
        };
        let Some(panel) = self.places.get(channel).map(|place| place.panel.clone()) else {
            return Ok(());
        };
        let sent = self.client.set_panel(channel, &panel, page.clone()).await;
        let now = Instant::now();
        match sent {
            Ok(answer) => {
                self.back();
                self.places.sent(channel, page, answer.rev, now);
            }
            Err(Error::Page(problems)) => {
                self.places.wont_go(channel);
                let name = &self.link.name;
                (self.window.out)(said_at(&format!(
                    "page: {name} can't show this. The last good page stays.\n{}",
                    check::list(&problems)
                )));
            }
            Err(e) if is_refused(&e) => return Err(e),
            Err(Error::Api {
                status: 403 | 404, ..
            }) => {
                // Somebody took the panel away, or added it again.
                self.places.gone(channel);
                self.look = self.look.min(now + TRY_AGAIN);
            }
            Err(e) => {
                let wait = self.trouble(e)?;
                self.places.send_at(channel, now + wait);
            }
        }
        Ok(())
    }

    /// Whether only its maker sees the panel in `channel`. Asked anew while it was so: nobody
    /// says when it's shown to everyone.
    async fn is_tried(&mut self, channel: ChannelId) -> yapp_bot::Result<bool> {
        let tried = |places: &Places| places.get(channel).is_some_and(|place| place.trying);
        if tried(&self.places) {
            self.look_where().await?;
        }
        Ok(tried(&self.places))
    }

    /// Whether something may be posted in the chat of `channel`: not while the panel is only
    /// tried, and not without the right to write there. Asked each time, since that box can be
    /// ticked meanwhile.
    async fn chat(&mut self, channel: ChannelId) -> yapp_bot::Result<Chat> {
        if self.is_tried(channel).await? {
            return Ok(Chat::Tried);
        }
        if self.places.get(channel).is_none() {
            return Ok(Chat::Closed);
        }
        match self.client.me().await {
            Ok(me) if me.scopes.iter().any(|s| s == "messages:write") => Ok(Chat::Open),
            Ok(_) => {
                (self.window.out)(said_at(NO_POST));
                Ok(Chat::NoBox)
            }
            Err(e) => {
                self.trouble(e)?;
                Ok(Chat::Closed)
            }
        }
    }

    /// Post in the chat. The server takes one message a second there: a second one waits.
    async fn post(&mut self, channel: ChannelId, post: String) -> yapp_bot::Result<()> {
        // The same id each time, so it's never there twice.
        let id = ClientMessageId::new();
        let mut tries = 1;
        loop {
            let e = match self.client.post_once(channel, id, post.clone()).await {
                Ok(_) => return Ok(()),
                Err(e) => e,
            };
            let wait = match &e {
                Error::Api { retry_after, .. } => *retry_after,
                Error::Network(_) => Some(Duration::from_secs(1)),
                _ => None,
            };
            if let Some(wait) = wait.filter(|wait| *wait <= FOR_A_POST && tries < POST_TRIES) {
                tries += 1;
                sleep(wait).await;
                continue;
            }
            if is_refused(&e) {
                return Err(e);
            }
            if e.is(ErrorCode::MissingScope) {
                (self.window.out)(said_at(NO_POST));
            } else {
                let why = format!("a message for the chat wasn't posted: {e}");
                (self.window.out)(said_at(&why));
            }
            return Ok(());
        }
    }

    /// The server didn't do it: how long to wait. An error if it never will.
    fn trouble(&mut self, e: Error) -> yapp_bot::Result<Duration> {
        if is_refused(&e) {
            return Err(e);
        }
        if let Error::Api {
            retry_after: Some(wait),
            ..
        } = &e
        {
            return Ok((*wait).max(Duration::from_secs(1)));
        }
        if !std::mem::replace(&mut self.away, true) {
            (self.window.out)(no_answer(&e));
        }
        Ok(TRY_AGAIN)
    }

    fn back(&mut self) {
        if std::mem::take(&mut self.away) {
            (self.window.out)(said_at("the server is back"));
        }
    }
}

fn no_answer(e: &Error) -> String {
    said_at(&format!("the server doesn't answer, trying again: {e}"))
}

/// How long an answer waits so that its page can go first.
const FOR_A_MOMENT: Duration = Duration::from_millis(2_500);

/// What the maker reads who tries the panel: nothing is posted yet.
fn only_tried(say: Option<String>, post: &str) -> String {
    let post = format!("Everyone will read this in the chat, once you show the panel:\n{post}");
    match say {
        Some(say) => format!("{say}\n\n{post}"),
        None => post,
    }
}

/// `what`, with this computer's time before it.
pub(crate) fn said_at(what: &str) -> String {
    format!("{} {what}", jiff::Zoned::now().strftime("%H:%M"))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use yapp_bot::BotToken;
    use yapp_domain::{InstallationId, UserId};

    use super::*;

    #[test]
    fn a_bot_has_as_long_as_check_gives_it() {
        assert_eq!(Times::default().for_an_answer, FOR_A_PAGE);
    }

    #[tokio::test]
    async fn a_turn_that_comes_too_late_never_comes() {
        let soon = || Instant::now() + Duration::from_millis(20);
        let (turn, mine) = oneshot::channel();
        turn.send(()).unwrap();
        assert!(gets_its_turn(mine, soon()).await);
        let (turn, mine) = oneshot::channel::<()>();
        assert!(!gets_its_turn(mine, soon()).await);
        assert!(turn.send(()).is_err());
        let (turn, mine) = oneshot::channel::<()>();
        drop(turn);
        assert!(!gets_its_turn(mine, soon()).await);
    }

    /// Who was told that it's too late isn't surprised by it after all.
    #[tokio::test]
    async fn a_press_that_waited_too_long_isnt_run() {
        let folder = tempfile::tempdir().unwrap();
        let line = ["sh", "-c", "echo ran >> ran; echo '{}'"].map(str::to_owned);
        let program = Program::find(line.to_vec(), folder.path()).await.unwrap();
        let token = BotToken::new("yapp_b_test-token").unwrap();
        let (presses, waiting) = mpsc::channel(2);
        let mut runner = Runner {
            client: Client::new("http://127.0.0.1:9", token).unwrap(),
            program,
            kind: Kind::Panel,
            every: None,
            for_an_answer: FOR_A_PAGE,
            link: Link {
                server: Url::parse("http://127.0.0.1:9").unwrap(),
                installation_id: InstallationId::new(),
                name: "Thursday".into(),
                maker: UserId::new(),
                computer: String::new(),
                computer_id: None,
                kept: None,
            },
            window: Window::from(Arc::new(|_| {}) as Output),
            presses: waiting,
            moved: Arc::default(),
            over: Arc::new(watch::Sender::new(false)),
            places: Places::new(None),
            look: Instant::now() + LOOK,
            awake: Awake::new(Instant::now(), SystemTime::now()),
            away: false,
            said_where: false,
            said_no_post: false,
        };
        for waits in [false, true] {
            let (turn, my_turn) = oneshot::channel();
            let (answer, answered) = oneshot::channel();
            let press = Waiting {
                channel: ChannelId::new(),
                used: Used::Press(Press {
                    button: "in".into(),
                    row: None,
                    by: By {
                        id: UserId::new(),
                        name: "Mira".into(),
                    },
                    pressed_at: OffsetDateTime::now_utc(),
                }),
                private_only: false,
                until: Instant::now() + PRESS,
                turn,
                answer,
            };
            presses.try_send(press).ok().unwrap();
            let my_turn = waits.then_some(my_turn);
            runner.step().await.unwrap();
            drop(my_turn);
            assert_eq!(answered.await.ok(), waits.then_some(Reply::Nothing));
        }
        let ran = std::fs::read_to_string(folder.path().join("ran")).unwrap();
        assert_eq!(ran, "ran\n");
    }
}
