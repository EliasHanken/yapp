//! The program of a game (`[game]` in the folder's note, docs/plans/2026-12-25-networked-games.md
//! section 6), which stays while a panel's is started anew each time. It gets what happens at its
//! tables as lines of JSON on its input and says things on its output, in the words of
//! [`yapp_protocol::game_program`]. One more there is here: `{"away":true}`, when nobody can hear it.
//!
//! - **Its line to the tables lives as long as it does.** When the program stops, the line goes
//!   too, so the server tells the players at once. Started again it hears all its tables anew.
//! - **When it stops,** it's started again after a second, then two, up to a minute.
//! - **When all is to stop,** its input closes and it's asked to end, as any program here.
//! - **What people do in a game is never shown or kept here:** only what the program writes as
//!   errors before it ends, and that a line of it was no word. Not that line itself, which could
//!   have what somebody said in it.

use std::pin::pin;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt as _;
use futures_util::future::FusedFuture as _;
use serde_json::value::RawValue;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _};
use tokio::io::{AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use yapp_bot::games::{self, AtTable, Happens, Says};
use yapp_bot::{Client, Error};
use yapp_protocol::game_program::{ProgramHears, ProgramSays};

use crate::Output;
use crate::program::{End, Failure, Program};
use crate::run::{connection_ended, is_over, said_at};

/// The longest line it may say. The server takes no longer one.
const LONGEST: usize = 64 * 1024 + 128;
/// What waits between the program and its line, each way. Whoever is slower is waited for.
const WAIT: usize = 64;
/// How long to wait before it's started again, at first and at most.
const AGAIN: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(60));
/// One that ran for so long is started again as at first.
const RAN_WELL: Duration = Duration::from_secs(60);
/// When its maker is told that the server doesn't let it to any table.
const NOT_THERE: Duration = Duration::from_secs(10);

/// How long to go on reading once the program has ended.
const LAST_WORDS: Duration = Duration::from_millis(500);

const NOT_A_WORD: &str = "the game's program wrote a line that says nothing to a table, so it was \
     left out. Each is JSON, such as {\"say\":{\"table\":\"…\",\"to\":\"all\",\"m\":1}}. What isn't for \
     a table goes to its errors";
const NO_TABLES: &str = "the game's program isn't let to any table yet. Whoever runs the server \
     names the app in the game's note. Then, in YAPP, tick the box on the app's page that lets it \
     run the game. This goes on asking";

/// How long things take: a test may have them shorter.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Times {
    pub again: (Duration, Duration),
    pub not_there: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            again: AGAIN,
            not_there: NOT_THERE,
        }
    }
}

/// Keep `program` at its tables until it's all `over`, or the server doesn't take `client` any
/// more.
pub(crate) async fn keep_going(
    client: Client,
    program: Program,
    out: Output,
    times: Times,
    over: Arc<watch::Sender<bool>>,
) -> Error {
    let (there, hint) = tell_if_not_there(&client, &out, times.not_there);
    let options = games::Options::default();
    let (client, options) = (&client, &options);
    let line = |to, from| async move {
        match games::run(client, options, to, from).await {
            Err(e) => e,
            // The program doesn't listen any more: its end says why.
            Ok(()) => std::future::pending().await,
        }
    };
    tokio::select! {
        e = keep_started(&program, (&out, &out), times, &over, &there, line) => e,
        never = hint => match never {},
    }
}

/// Keep `program` started for as long as its `line` to the tables works, which is a new one each
/// time. It gets what happens there and says what the program says. `out` gets our own words, and
/// what the program wrote as errors.
pub(crate) async fn keep_started<L: Future<Output = Error>>(
    program: &Program,
    (out, errors_out): (&Output, &Output),
    times: Times,
    over: &watch::Sender<bool>,
    there: &watch::Sender<bool>,
    mut line: impl FnMut(mpsc::Sender<Happens>, mpsc::Receiver<Says>) -> L,
) -> Error {
    let mut wait = times.again.0;
    loop {
        let started = Instant::now();
        let (to, happens) = mpsc::channel(WAIT);
        let (says, from) = mpsc::channel(WAIT);
        let gone = watch::Sender::new(false);
        let stops = async {
            tokio::select! {
                () = program.stop().asked() => {}
                () = is_over(over) => {}
                () = is_over(&gone) => {}
            }
        };
        let mut lives = pin!(live(program, happens, says, out, there, stops));
        let ended = tokio::select! {
            e = line(to, from) => {
                // It may be in the middle of its notes.
                gone.send_replace(true);
                let _ = lives.await;
                return e;
            }
            ended = &mut lives => ended,
        };
        if program.stop().is_asked() {
            // Nothing more is done here.
            std::future::pending::<()>().await;
        }
        if *over.borrow() {
            return connection_ended();
        }
        if started.elapsed() >= RAN_WELL {
            wait = times.again.0;
        }
        let (why, errors) = match ended {
            Ok((status, errors)) => (format!("the game's program ended ({status})"), errors),
            Err(why) => (format!("the game: {why}"), String::new()),
        };
        out(said_at(&format!(
            "{}. It's started again in {} s",
            why.trim_end_matches('.'),
            wait.as_secs_f32().ceil()
        )));
        if !errors.is_empty() {
            errors_out(errors);
        }
        tokio::select! {
            () = sleep(wait) => {}
            () = is_over(over) => return connection_ended(),
        }
        wait = (wait * 2).min(times.again.1);
    }
}

/// A place to say that the program is at its tables, and what tells its maker once if that
/// doesn't come. Without the server there's nothing to tell: the panel's side says so.
fn tell_if_not_there(
    client: &Client,
    out: &Output,
    after: Duration,
) -> (
    watch::Sender<bool>,
    impl Future<Output = std::convert::Infallible>,
) {
    let (there, mut is_there) = watch::channel(false);
    let (client, out) = (client.clone(), Arc::clone(out));
    let hint = async move {
        loop {
            tokio::select! {
                _ = is_there.wait_for(|there| *there) => break,
                () = sleep(after) => {}
            }
            if client.me().await.is_ok() && !*is_there.borrow() {
                out(said_at(NO_TABLES));
                break;
            }
        }
        std::future::pending().await
    };
    (there, hint)
}

/// One life of the program, and the end of what it wrote as errors. Once `stops` is done it's
/// asked to end.
async fn live(
    program: &Program,
    happens: mpsc::Receiver<Happens>,
    says: mpsc::Sender<Says>,
    out: &Output,
    there: &watch::Sender<bool>,
    stops: impl Future<Output = ()>,
) -> Result<(ExitStatus, String), Failure> {
    let _alive = program.stop().stays().await;
    let mut process = program.start()?;
    let (input, output, errors) = process.pipes();
    let mut said = End::default();
    let ended = {
        // Each may be done before the program is: it can close what it doesn't need.
        let mut hears = Box::pin(async {
            if let Some(input) = input {
                tell(input, happens, there).await;
            }
            std::future::pending::<()>().await
        });
        let mut talks = pin!(
            async {
                tokio::join!(listen(output, says, out), said.read(errors));
            }
            .fuse()
        );
        let mut stops = pin!(stops);
        let ended = loop {
            tokio::select! {
                ended = process.wait() => break Some(ended),
                () = &mut hears => {}
                () = &mut talks, if !talks.is_terminated() => {}
                () = &mut stops => break None,
            }
        };
        match ended {
            Some(ended) => {
                // What it wrote last.
                let _ = timeout(LAST_WORDS, talks).await;
                ended
            }
            None => {
                // Its input closes, which is all that one on Windows is told.
                drop(hears);
                // What it still writes is taken: it would fail at that otherwise.
                let hearing = async {
                    talks.await;
                    std::future::pending().await
                };
                process.stop(hearing).await
            }
        }
    };
    let status = ended.map_err(|e| Failure::DidntStart(e.to_string()))?;
    Ok((status, said.text()))
}

/// Tell the program what happens, until it doesn't listen any more.
async fn tell(
    mut input: impl AsyncWrite + Unpin,
    mut happens: mpsc::Receiver<Happens>,
    there: &watch::Sender<bool>,
) {
    while let Some(what) = happens.recv().await {
        if matches!(what, Happens::There(_)) {
            there.send_replace(true);
        }
        let written = async {
            input.write_all(lines(what).as_bytes()).await?;
            input.flush().await
        };
        if written.await.is_err() {
            break;
        }
    }
}

/// `what` as the program reads it, a line for each word.
fn lines(what: Happens) -> String {
    type Word = ProgramHears<Box<RawValue>>;
    let here = |at: AtTable| Word::Here {
        table: at.table,
        game: at.game,
        people: at.people,
    };
    let words = match what {
        Happens::There(tables) => {
            let all = tables.iter().map(|at| at.table).collect();
            let each = tables.into_iter().map(here);
            each.chain([Word::Tables(all)]).collect()
        }
        Happens::Away => return "{\"away\":true}\n".to_owned(),
        Happens::Here(at) => vec![here(at)],
        Happens::Gone(table) => vec![Word::Gone { table }],
        Happens::Said { table, seat, m } => match RawValue::from_string(m) {
            Ok(m) => vec![Word::Say {
                table,
                from: seat,
                m,
            }],
            Err(_) => Vec::new(),
        },
        Happens::Forget(player) => vec![Word::Forget { player }],
    };
    let line = |word: &Word| serde_json::to_string(word).map(|line| line + "\n");
    words.iter().filter_map(|word| line(word).ok()).collect()
}

/// Say what the program says, until it has no more to say. A line that's no word is left out, and
/// its maker is told of the first.
async fn listen(output: Option<impl AsyncRead + Unpin>, says: mpsc::Sender<Says>, out: &Output) {
    let Some(output) = output else { return };
    let mut output = BufReader::new(output);
    let (mut line, mut told) = (Vec::new(), false);
    loop {
        line.clear();
        let most = (&mut output).take(LONGEST as u64 + 1);
        match { most }.read_until(b'\n', &mut line).await {
            Ok(1..) => {}
            Ok(0) | Err(_) => return,
        }
        let whole = line.ends_with(b"\n");
        if let Some(word) = word(&line) {
            if says.send(word).await.is_err() {
                return;
            }
        } else if !line.trim_ascii().is_empty() && !std::mem::replace(&mut told, true) {
            out(said_at(NOT_A_WORD));
        }
        if !whole && !skip_line(&mut output).await {
            return;
        }
    }
}

/// Past the end of a line that's too long. `false`: there's nothing after it.
async fn skip_line(output: &mut (impl AsyncBufRead + Unpin)) -> bool {
    loop {
        let (used, ends) = match output.fill_buf().await {
            Ok([]) | Err(_) => return false,
            Ok(part) => match part.iter().position(|&byte| byte == b'\n') {
                Some(at) => (at + 1, true),
                None => (part.len(), false),
            },
        };
        output.consume(used);
        if ends {
            return true;
        }
    }
}

fn word(line: &[u8]) -> Option<Says> {
    let line = line.trim_ascii();
    if line.len() >= LONGEST {
        return None;
    }
    let text = |m: Box<RawValue>| m.get().to_owned();
    Some(match serde_json::from_slice(line).ok()? {
        ProgramSays::Say { table, to, m } => Says::Say {
            table,
            to,
            m: text(m),
        },
        ProgramSays::Now { table, m } => Says::Now { table, m: text(m) },
        ProgramSays::Forgot { player } => Says::Forgot(player),
    })
}

#[cfg(test)]
#[cfg(unix)]
mod tests;
