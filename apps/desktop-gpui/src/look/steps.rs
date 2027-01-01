//! What a steps file asks for: one step a line, `#` for a remark.

use std::time::Duration;

use gpui::{Keystroke, OperatingSystem, Pixels, Point, Size, point, px, size};
use yapp_client_core::Appearance;

/// One line of the file.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Step {
    /// `size 1200x800`: what's inside the window, so without the system's title bar.
    Size(Size<Pixels>),
    /// `light`, `dark`.
    Appearance(Appearance),
    /// `open #general`.
    Open(String),
    /// `call 9`, `call 4 cameras share weak`: a made-up call in the open voice room or
    /// conversation, of that many people with you; with every other camera on, with a
    /// share of your own and its sound, with your terminal shared, with some whose connection isn't good, with the last of them
    /// talking aside to the one before, with the first one's tile popped out, folded,
    /// with you about to talk aside to the first two, with a screen of the first one, and
    /// with two who watch that or yours, with a sound alone that the first one or you share, and
    /// with an agent that the first one asks, and you do, or just did.
    Call(MadeUpCall),
    /// `click`, `right-click` or `double-click`, then `x y` or `@selector`.
    Click(Press, At),
    /// `move x y`: the pointer rests there.
    Move(At),
    /// `hold x y` or `hold @selector`: the left button goes down there and stays down, so that
    /// a `move x y` drags. `let-go`: it comes up where the pointer is.
    Hold(At),
    LetGo,
    /// `scroll x y by`: the wheel there, down for a positive `by`.
    Scroll(Point<Pixels>, Pixels),
    /// `key cmd-k`; several with spaces between.
    Keys(Vec<Keystroke>),
    /// `type some words`.
    Type(String),
    /// `press Save`: Tab to the control a screen reader calls that (and the arrows, when
    /// it's on a row of a list), then Enter.
    Press(String),
    /// `playing Lantern: bob carol; 2048: you`: who sits at which game in the open channel,
    /// and nobody else.
    Playing(Vec<Table>),
    /// `yours Lantern open`: how it goes with your own there.
    Yours(String, Playing),
    /// `cards waits bob; plays bob you; over; late`: how it stands with the messages in the open
    /// channel that ask people to a game, the first first. Somebody has to have asked.
    Cards(Vec<Card>),
    /// `no-games`: as on a system that can't play them.
    NoGames,
    /// `call-over`: you leave the made-up call, which took long enough to be asked about.
    CallOver,
    /// `pictures-come`: a picture of each share of others that you watch by now, and
    /// of their cameras.
    PicturesCome,
    /// `games-inside`: a game you play from now on stands in YAPP's window, as a stand-in.
    GamesInside,
    /// `wait 500`, in milliseconds.
    Wait(Duration),
    /// `until some words`: until a screen reader would find them.
    Until(String),
    /// `names`: prints what a screen reader finds, to write `press` and `until` by.
    Names,
    /// `picture settings.png`.
    Picture(String),
    /// `desktop tiles.png`: a made-up display with the popped-out tiles on it.
    Desktop(String),
    /// `frames glide 8 click @tab`: the step, and a picture of each of the frames after it.
    Frames(String, usize, Box<Step>),
}

/// A call that nobody is in: for looking at its stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MadeUpCall {
    /// Everyone in it, you too.
    pub people: usize,
    pub cameras: bool,
    pub share: bool,
    /// It has a sound that goes along.
    pub sound: bool,
    pub terminal: bool,
    pub weak: bool,
    pub aside: bool,
    pub out: bool,
    pub folded: bool,
    pub chip: bool,
    /// And you hold it without a key.
    pub held: bool,
    /// There's an agent to ask, and the first one asks it.
    pub agent: bool,
    /// You ask it too.
    pub asking: bool,
    /// What you asked is about to go.
    pub asked: bool,
    /// You threw it away and didn't let go: the call hears nothing.
    pub silent: bool,
    /// Nobody else is there: the app leaves it soon.
    pub alone: bool,
    /// Whoever shares a screen shares a window beside it.
    pub second: bool,
    /// That second one is still being picked in the system's picker.
    pub picking: bool,
    /// Two others watch what is shared.
    pub watched: bool,
    /// Someone else shares their screen.
    pub theirs: bool,
    /// The first one shares only a sound, which the next hears.
    pub plays: bool,
    /// A bot plays, which has no seat.
    pub bot_plays: bool,
    /// And so do you, or alone.
    pub yours_plays: bool,
    /// And the others may hear nothing of yours.
    pub unheard: bool,
    /// Others see YAPP on the screen you share.
    pub seen: bool,
    /// What you share only ends.
    pub stopping: bool,
    /// They throw reactions at the first ones' tiles, and at what is shared.
    pub thrown: bool,
    /// You watch what someone else shares.
    pub watching: bool,
    /// Its picture got smaller because of your connection.
    pub smaller: bool,
    /// One of them speaks: the third, or the first of fewer.
    pub speaks: bool,
    /// And so do you.
    pub you_speak: bool,
    /// The last one does.
    pub last_speaks: bool,
    /// There are microphones and speakers to choose between, and you speak.
    pub devices: bool,
}

/// More than a call holds.
const MOST_PEOPLE: usize = 99;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    Left,
    Double,
    Right,
}

/// A game, and the usernames of those who play it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Table {
    pub game: String,
    pub people: Vec<String>,
}

/// How it stands with a card, and the usernames of those who sit there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Card {
    pub stands: Stands,
    pub people: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stands {
    /// Without whoever asked, they left the board.
    Waits,
    /// Full with as many as can play.
    Plays,
    Over,
    Late,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Playing {
    Getting,
    Open,
    Stopped,
    Closed,
}

/// A place in the window.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum At {
    /// From the top left, in points: half of what it is in a picture.
    Point(Point<Pixels>),
    /// The middle of what the code gave this `debug_selector`.
    Selector(String),
}

/// The steps in `text`, each with its line's number from 1.
pub(super) fn read(text: &str) -> Result<Vec<(usize, Step)>, String> {
    let lines = text.lines().enumerate().map(|(n, line)| (n + 1, line));
    lines
        .filter(|(_, line)| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .map(|(n, line)| match step(line.trim()) {
            Ok(step) => Ok((n, step)),
            Err(e) => Err(format!("line {n}: {e}")),
        })
        .collect()
}

fn step(line: &str) -> Result<Step, String> {
    let (what, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let words = || match rest {
        "" => Err(format!("{what} what?")),
        words => Ok(words.to_owned()),
    };
    Ok(match what {
        "size" => Step::Size(window_size(rest)?),
        "light" | "dark" if !rest.is_empty() => return Err(format!("{what} takes nothing")),
        "light" => Step::Appearance(Appearance::Light),
        "dark" => Step::Appearance(Appearance::Dark),
        "open" => match rest.strip_prefix('#') {
            Some(channel) if !channel.is_empty() => Step::Open(channel.to_owned()),
            _ => return Err("open which #channel?".into()),
        },
        "call" => Step::Call(call(rest)?),
        "click" => Step::Click(Press::Left, place(rest)?),
        "double-click" => Step::Click(Press::Double, place(rest)?),
        "right-click" => Step::Click(Press::Right, place(rest)?),
        "move" => Step::Move(place(rest)?),
        "hold" => Step::Hold(place(rest)?),
        "let-go" if rest.is_empty() => Step::LetGo,
        "let-go" => return Err("let-go takes nothing".into()),
        "scroll" => match numbers(rest).as_deref() {
            Some(&[x, y, by]) => Step::Scroll(point(px(x), px(y)), px(by)),
            _ => return Err("scroll is `scroll x y by`".into()),
        },
        "key" => Step::Keys(keys(&words()?)?),
        "type" => Step::Type(words()?),
        "press" => Step::Press(words()?),
        "playing" => Step::Playing(tables(rest)?),
        "yours" => yours(rest)?,
        "cards" => Step::Cards(cards(rest)?),
        "no-games" if rest.is_empty() => Step::NoGames,
        "no-games" => return Err("no-games takes nothing".into()),
        "call-over" if rest.is_empty() => Step::CallOver,
        "call-over" => return Err("call-over takes nothing".into()),
        "pictures-come" if rest.is_empty() => Step::PicturesCome,
        "pictures-come" => return Err("pictures-come takes nothing".into()),
        "games-inside" if rest.is_empty() => Step::GamesInside,
        "games-inside" => return Err("games-inside takes nothing".into()),
        "wait" => match rest.parse() {
            Ok(ms) => Step::Wait(Duration::from_millis(ms)),
            Err(_) => return Err("wait how many milliseconds?".into()),
        },
        "until" => Step::Until(words()?),
        "names" if rest.is_empty() => Step::Names,
        "names" => return Err("names takes nothing".into()),
        "picture" => Step::Picture(picture(rest)?),
        "desktop" => Step::Desktop(picture(rest)?),
        "frames" => frames(rest)?,
        _ => return Err(format!("there's no step {what:?}")),
    })
}

fn call(text: &str) -> Result<MadeUpCall, String> {
    let how = || {
        format!(
            "call is `call 9`, and any of cameras, share, sound, terminal, weak, aside, out, folded, chip, held, agent, asking, asked, silent, alone, second, picking, watched, theirs, plays, bot-plays, yours-plays, unheard, seen, stopping, thrown, watching, smaller, speaks, last-speaks, you-speak, devices: 1 to {MOST_PEOPLE}"
        )
    };
    let mut words = text.split_whitespace();
    let people = words.next().and_then(|n| n.parse().ok());
    let people = people.filter(|n| (1..=MOST_PEOPLE).contains(n));
    let mut call = MadeUpCall {
        people: people.ok_or_else(how)?,
        cameras: false,
        share: false,
        sound: false,
        terminal: false,
        weak: false,
        aside: false,
        out: false,
        folded: false,
        chip: false,
        held: false,
        agent: false,
        asking: false,
        asked: false,
        silent: false,
        alone: false,
        second: false,
        picking: false,
        watched: false,
        theirs: false,
        plays: false,
        bot_plays: false,
        yours_plays: false,
        unheard: false,
        seen: false,
        stopping: false,
        thrown: false,
        watching: false,
        smaller: false,
        speaks: false,
        you_speak: false,
        last_speaks: false,
        devices: false,
    };
    for word in words {
        match word {
            "cameras" => call.cameras = true,
            "share" => call.share = true,
            "sound" => (call.share, call.sound) = (true, true),
            "terminal" => call.terminal = true,
            "weak" => call.weak = true,
            "aside" => call.aside = true,
            "out" => call.out = true,
            "folded" => call.folded = true,
            "chip" => call.chip = true,
            "held" => (call.chip, call.held) = (true, true),
            "agent" => call.agent = true,
            "asking" => (call.agent, call.asking) = (true, true),
            "asked" => (call.agent, call.asked) = (true, true),
            "silent" => (call.agent, call.silent) = (true, true),
            "alone" => call.alone = true,
            "second" => call.second = true,
            "picking" => call.picking = true,
            "watched" => call.watched = true,
            "theirs" => call.theirs = true,
            "plays" => call.plays = true,
            "bot-plays" => call.bot_plays = true,
            "yours-plays" => call.yours_plays = true,
            "unheard" => (call.yours_plays, call.unheard) = (true, true),
            "seen" => (call.share, call.seen) = (true, true),
            "stopping" => call.stopping = true,
            "thrown" => call.thrown = true,
            "watching" => (call.theirs, call.watching) = (true, true),
            "smaller" => (call.theirs, call.watching, call.smaller) = (true, true, true),
            "speaks" => call.speaks = true,
            "last-speaks" => call.last_speaks = true,
            "you-speak" => call.you_speak = true,
            "devices" => call.devices = true,
            _ => return Err(how()),
        }
    }
    Ok(call)
}

/// More than a movement takes.
const MOST_FRAMES: usize = 120;

fn frames(text: &str) -> Result<Step, String> {
    let how = || format!("frames is `frames name 8 click @tab`, {MOST_FRAMES} at most");
    let mut words = text.splitn(3, char::is_whitespace);
    let (Some(name), Some(count), Some(then)) = (words.next(), words.next(), words.next()) else {
        return Err(how());
    };
    let count = count.parse().ok();
    let count = count.filter(|n| (1..=MOST_FRAMES).contains(n));
    picture(&format!("{name}.png"))?;
    match step(then.trim())? {
        Step::Wait(_)
        | Step::Until(_)
        | Step::Names
        | Step::Picture(_)
        | Step::Desktop(_)
        | Step::Frames(..) => Err("frames wants a step that does something to the app".into()),
        step => Ok(Step::Frames(
            name.to_owned(),
            count.ok_or_else(how)?,
            Box::new(step),
        )),
    }
}

/// Nothing at all: nobody plays.
fn tables(text: &str) -> Result<Vec<Table>, String> {
    let tables = text.split(';').map(str::trim).filter(|t| !t.is_empty());
    let table = |text: &str| {
        let (game, people) = text.split_once(':')?;
        let people: Vec<_> = people.split_whitespace().map(str::to_owned).collect();
        let game = game.trim().to_owned();
        (!game.is_empty() && !people.is_empty()).then_some(Table { game, people })
    };
    let tables: Option<_> = tables.map(table).collect();
    tables.ok_or_else(|| "playing is `playing Lantern: bob carol; 2048: you`".into())
}

fn cards(text: &str) -> Result<Vec<Card>, String> {
    let card = |text: &str| {
        let mut words = text.split_whitespace();
        let stands = match words.next()? {
            "waits" => Stands::Waits,
            "plays" => Stands::Plays,
            "over" => Stands::Over,
            "late" => Stands::Late,
            _ => return None,
        };
        let people = words.map(str::to_owned).collect();
        Some(Card { stands, people })
    };
    let cards: Option<_> = text.split(';').map(card).collect();
    cards.ok_or_else(|| "cards is `cards waits bob; plays bob you; over; late`".into())
}

fn yours(text: &str) -> Result<Step, String> {
    let how = |word| match word {
        "getting" => Some(Playing::Getting),
        "open" => Some(Playing::Open),
        "stopped" => Some(Playing::Stopped),
        "closed" => Some(Playing::Closed),
        _ => None,
    };
    let read = text.rsplit_once(char::is_whitespace);
    let read = read.and_then(|(game, word)| Some((game.trim().to_owned(), how(word)?)));
    let (game, how) = read.ok_or("yours is `yours Lantern open`, or getting, stopped, closed")?;
    Ok(Step::Yours(game, how))
}

fn window_size(text: &str) -> Result<Size<Pixels>, String> {
    // As many as a big screen has; a slip of the finger isn't tens of gigabytes.
    let side = |s: &str| s.parse().ok().filter(|n| (100..=4000).contains(n));
    let sides = text.split_once('x').map(|(w, h)| (side(w), side(h)));
    match sides {
        Some((Some(w), Some(h))) => Ok(size(px(w as f32), px(h as f32))),
        _ => Err("size is `size 1200x800`, each from 100 to 4000".into()),
    }
}

fn place(text: &str) -> Result<At, String> {
    match (text.strip_prefix('@'), numbers(text).as_deref()) {
        (Some(selector), _) if !selector.is_empty() => Ok(At::Selector(selector.to_owned())),
        (None, Some(&[x, y])) => Ok(At::Point(point(px(x), px(y)))),
        _ => Err("where? `x y`, or `@selector`".into()),
    }
}

fn numbers(text: &str) -> Option<Vec<f32>> {
    let number = |s: &str| s.parse().ok().filter(|n: &f32| n.is_finite());
    text.split_whitespace().map(number).collect()
}

fn keys(text: &str) -> Result<Vec<Keystroke>, String> {
    text.split_whitespace().map(key_named).collect()
}

/// The key as GPUI writes it (`ctrl-shift-a`), which this system has.
pub(super) fn key_named(name: &str) -> Result<Keystroke, String> {
    let os = match std::env::consts::OS {
        "macos" => OperatingSystem::Mac,
        "windows" => OperatingSystem::Windows,
        _ => OperatingSystem::Linux,
    };
    Keystroke::parse_with_os(name, os).map_err(|e| format!("{name}: {e}"))
}

/// A picture's file, right in the folder for them.
fn picture(name: &str) -> Result<String, String> {
    let named = name.strip_suffix(".png").is_some_and(|n| !n.is_empty());
    match named && !name.contains(['/', '\\', ':']) {
        true => Ok(name.to_owned()),
        false => Err("picture is `picture name.png`, right in the folder for them".into()),
    }
}
