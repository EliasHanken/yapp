//! The tab of a job in the channel, where whoever manages the channel allows one (`agents.tab.v1`,
//! ADR-0022, 14). **This program makes it and keeps it, never the AI:** which files changed comes from
//! looking at the folder ([`changed`](crate::changed)), and how the job stands from what we know of it.
//! The AI's words are only the title, the sentence, the steps, why a file changed and what nobody
//! checked.
//!
//! Only the first look at the folder is waited for, and not for long ([`Tabs::begins`]). Else each
//! job's tab has a task of its own, which takes the last word on the job and says it when it may. A
//! server that knows no tabs, or nobody's yes, and all goes as without. The agent's owner hears of
//! that yes, and may say no at their own computer ([`yes`]).

mod made;
mod yes;

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use panel_helper::terminal_safe;
use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};
use yapp_bot::types::{
    FileIs, JobFile, JobFiles, JobHow, JobPage, JobStep, LinesChanged, MakeTabRequest, StepHow,
};
use yapp_bot::{Client, Error};
use yapp_domain::{MessageId, has_hidden_characters, without_hidden_characters};

use crate::changed::{Changed, First, Found, Is, Look, Looker, Most};
use crate::job::{Ended, How, Job, Theirs, shown};
use crate::results::Results;
use crate::tokens;
use crate::yapp::{is_stopped_here, passes};
use made::Names;
use yes::Takes;
pub use yes::{Yes, may};

const TICK: Duration = Duration::from_millis(250);
/// One change in so long, at most.
const EVERY: Duration = Duration::from_secs(3);
/// It says that it's still there, if nothing else.
const SIGN_OF_LIFE: Duration = Duration::from_secs(30);
/// A job that changed no file and made nothing gets a tab once it has a plan and takes this long.
const LONG: Duration = Duration::from_secs(30);
/// After a failure.
const AGAIN: Duration = Duration::from_secs(5);
/// There's no room: that can change while the job goes on.
const ASKS_AGAIN: Duration = Duration::from_mins(1);
/// How often the end is tried.
const TRIES: u32 = 20;
/// So long the AI waits for the first look at the folder, at most.
const FIRST_LOOK: Duration = Duration::from_secs(5);
/// So long the end waits for a last look at the folder.
const LAST_LOOK: Duration = Duration::from_millis(2500);
/// A folder that takes long to look at is looked at less often: a tenth of the time, at most.
const LOOKS_LESS: u32 = 10;
/// How many files are named for one job, over all of it. Whoever plants words in a file can have the
/// AI make files by any name, and so carry some text out. This is where it ends.
const NAMED: usize = 40;
const SHOWN: usize = 20;
const NAME_CHARS: usize = 80;
const TITLE_CHARS: usize = 60;
const SENTENCE_CHARS: usize = 200;
const WHY_CHARS: usize = 120;
const WHYS: usize = 60;

/// The tabs of this agent's jobs.
pub struct Tabs {
    client: Client,
    yes: Yes,
    folder: PathBuf,
    home: PathBuf,
    secrets: Vec<String>,
    now: Option<One>,
    /// Those of jobs that are over, until that's said.
    over: Vec<JoinHandle<()>>,
}

/// The job it's on.
struct One {
    says: watch::Sender<Says>,
    called: Called,
    whys: BTreeMap<String, String>,
    keeps: JoinHandle<()>,
}

/// What a tab is called, while it's there. That stays, whatever the AI calls its job later.
#[derive(Debug, Clone, Default)]
struct Called(Arc<Mutex<Option<String>>>);

impl Called {
    fn get(&self) -> Option<String> {
        let called = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        called.clone()
    }

    fn set(&self, title: Option<&str>) {
        let mut called = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *called = title.map(str::to_owned);
    }
}

/// The last word on a job.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Says {
    /// Nothing before the AI said what it will do.
    title: Option<String>,
    page: JobPage,
    /// By the file, from the agent's folder.
    whys: BTreeMap<String, String>,
    results: Results,
}

impl Tabs {
    pub fn new(client: Client, yes: Yes, folder: &Path, home: &Path, secrets: &[String]) -> Tabs {
        Tabs {
            client,
            yes,
            folder: folder.to_owned(),
            home: home.to_owned(),
            secrets: secrets.to_owned(),
            now: None,
            over: Vec::new(),
        }
    }

    /// A job begins with `order`. **The AI may begin only after what comes back:** how the folder is
    /// now is what it's compared with, and the rules there now say what's private. The AI could take a
    /// line out of them. A folder that takes too long isn't compared, in all of this job.
    pub fn begins(&mut self, order: MessageId) -> impl Future<Output = ()> + use<> {
        let looks = self.yes.is_its_owners().then(|| self.starts(order));
        async move {
            if let Some((first, in_time)) = looks {
                waits(first, FIRST_LOOK, in_time).await;
            }
        }
    }

    fn starts(&mut self, order: MessageId) -> (First, oneshot::Sender<()>) {
        self.over.retain(|tab| !tab.is_finished());
        let (says, heard) = watch::channel(Says {
            title: None,
            page: page(JobHow::Working),
            whys: BTreeMap::new(),
            results: Results::default(),
        });
        let called = Called::default();
        let (looker, first) = Looker::at(self.folder.clone(), self.home.clone(), Most::default());
        let (in_time, was_in_time) = oneshot::channel();
        let keeper = Keeper {
            client: self.client.clone(),
            yes: self.yes.clone(),
            order,
            secrets: self.secrets.clone(),
            called: called.clone(),
            files: Files::new(looker, was_in_time),
            named: HashSet::new(),
            made: Names::new(self.client.clone()),
        };
        self.now = Some(One {
            says,
            called,
            whys: BTreeMap::new(),
            keeps: tokio::spawn(keeper.keeps(heard)),
        });
        (first, in_time)
    }

    /// How the job stands now.
    pub fn says(&self, job: &Job, results: &Results, asks: bool) {
        let how = if asks {
            JobHow::Waiting
        } else {
            JobHow::Working
        };
        self.tell(job, results, page(how));
    }

    fn tell(&self, job: &Job, results: &Results, page: JobPage) {
        let Some(one) = &self.now else { return };
        let says = Says {
            results: results.clone(),
            ..Says::of(job, page, &one.whys)
        };
        one.says.send_if_modified(|was| {
            let is_new = *was != says;
            *was = says;
            is_new
        });
    }

    /// The AI said why it changed some files, in `with["files"]`.
    pub fn hears_why(&mut self, with: &Value) {
        let Some(one) = &mut self.now else { return };
        let files = with["files"].as_array().map_or(&[][..], Vec::as_slice);
        for file in files.iter().take(WHYS) {
            let text = |name: &str| file[name].as_str().unwrap_or_default();
            let Some(why) = Theirs::line(text("why"), WHY_CHARS, &self.secrets) else {
                continue;
            };
            let path = Path::new(text("file").trim());
            let path = path.strip_prefix(&self.folder).unwrap_or(path);
            let path = path.strip_prefix(".").unwrap_or(path);
            if let Some(path) = path.to_str()
                && (one.whys.len() < WHYS || one.whys.contains_key(path))
            {
                one.whys
                    .insert(path.to_owned(), fit(why.as_str(), WHY_CHARS));
            }
        }
    }

    /// What the tab of the job it's on is called, once it's there.
    pub fn title(&self) -> Option<String> {
        self.now.as_ref()?.called.get()
    }

    /// The job is over, `ended` after `took`. The tab says so by itself. `no` is as in
    /// [`shown::begins_with`].
    pub fn ends(
        &mut self,
        job: &Job,
        results: &Results,
        ended: Ended,
        no: Option<&str>,
        took: Duration,
    ) {
        let mut page = page(match ended {
            Ended::Done => JobHow::Done,
            Ended::NeedsYou | Ended::NotFinished => JobHow::Unfinished,
            Ended::Stopped => JobHow::Stopped,
            Ended::CutOff => JobHow::CutOff,
        });
        page.sentence = whats_open(job, page.how, no);
        page.took_s = u32::try_from(took.as_secs()).ok();
        self.tell(job, results, page);
        if let Some(one) = self.now.take() {
            self.over.push(one.keeps);
        }
    }

    /// The program before this one ended while it was on `order`.
    pub fn was_left(&mut self, order: MessageId) {
        let (client, channel) = (self.client.clone(), self.yes.channel);
        self.over.push(tokio::spawn(async move {
            for _ in 0..TRIES {
                match client.end_tab(channel, order, JobHow::CutOff).await {
                    Err(e) if passes(&e) => sleep(wait(&e)).await,
                    // Most jobs have none.
                    _ => return,
                }
            }
        }));
    }

    /// Until all of them have said their last word.
    pub async fn settle(&mut self) {
        for tab in self.over.drain(..) {
            let _ = tab.await;
        }
    }
}

/// Until the `first` look is done, or for `most`. Says so if it was `in_time`.
async fn waits(first: First, most: Duration, in_time: oneshot::Sender<()>) {
    if timeout(most, first).await.is_ok() {
        let _ = in_time.send(());
    }
}

/// What a result that isn't all of it begins with in the chat, without the signs that make it bold.
fn whats_open(job: &Job, how: JobHow, no: Option<&str>) -> Option<String> {
    let outcome = job.result.as_ref().filter(|_| how == JobHow::Unfinished)?;
    let begins = shown::begins(outcome, no)?.replace("**", "");
    Some(match outcome.not_done.as_ref() {
        Some(not_done) if outcome.needs_you.is_none() => {
            format!("{begins} Not done: {}", not_done.as_str())
        }
        _ => begins,
    })
}

fn page(how: JobHow) -> JobPage {
    JobPage {
        how,
        took_s: None,
        sentence: None,
        not_checked: None,
        steps: Vec::new(),
        files: Some(JobFiles::default()),
        made: Vec::new(),
    }
}

/// `page` without what an older server doesn't know, and would refuse.
fn as_before(page: &mut JobPage) {
    page.made.clear();
    for step in &mut page.steps {
        // It would say that this one is done.
        if step.failed {
            step.how = StepHow::Open;
        }
        (step.by, step.failed, step.instead) = (None, false, None);
    }
}

impl Says {
    /// `page` with what the AI said of `job`. A sentence that `page` has already stays.
    fn of(job: &Job, page: JobPage, whys: &BTreeMap<String, String>) -> Says {
        let title = |promise: &crate::job::Promise| {
            let title = job.title.as_ref().unwrap_or(&promise.will);
            fit(title.as_str(), TITLE_CHARS)
        };
        let promise = job.promise.as_ref();
        let has_its_word = matches!(page.how, JobHow::Done | JobHow::Unfinished);
        let result = job.result.as_ref().filter(|_| has_its_word);
        let sentence = match result {
            Some(outcome) => outcome.what.as_str().lines().next(),
            None => promise.map(|promise| promise.you_get.as_str()),
        };
        let sentence = page.sentence.as_deref().or(sentence);
        let sentence = sentence.map(|text| fit(text, SENTENCE_CHARS));
        let not_checked = result.and_then(|outcome| outcome.not_checked.as_ref());
        let step = |step: &crate::job::Step| JobStep {
            title: Some(fit(step.title.as_str(), NAME_CHARS))
                .filter(|title| !title.is_empty())
                // Left out, it would change the numbers of the others.
                .unwrap_or_else(|| "…".to_owned()),
            how: match step.how {
                How::Past => StepHow::Past,
                How::Now => StepHow::Now,
                How::Open => StepHow::Open,
            },
            by: step.by,
            failed: step.failed,
            instead: step.instead.and_then(|number| u32::try_from(number).ok()),
            count: None,
        };
        let steps = job.steps.iter().map(step);
        Says {
            title: promise.map(title).filter(|title| !title.is_empty()),
            page: JobPage {
                sentence: sentence.filter(|text| !text.is_empty()),
                not_checked: not_checked.map(|text| fit(text.as_str(), SENTENCE_CHARS)),
                steps: steps.collect(),
                ..page
            },
            whys: whys.clone(),
            results: Results::default(),
        }
    }
}

/// `text` in one line of `most` characters. [`Theirs`] is clean already, but where it was cut something
/// can be left that joins nothing any more.
fn fit(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = match line.char_indices().nth(most) {
        Some(_) => {
            let short: String = line.chars().take(most - 1).collect();
            format!("{}…", without_hidden_characters(&short).trim_end())
        }
        None => line,
    };
    without_hidden_characters(&short).trim().to_owned()
}

/// Keeps the tab of one job.
struct Keeper {
    client: Client,
    yes: Yes,
    order: MessageId,
    secrets: Vec<String>,
    called: Called,
    files: Files,
    named: HashSet<String>,
    made: Names,
}

/// What came of saying something.
enum Came {
    Said,
    /// Try again in a while.
    Later(Duration),
    /// It doesn't take this word.
    Refused(Error),
    Over,
}

impl Keeper {
    async fn keeps(mut self, heard: watch::Receiver<Says>) {
        let Some(takes) = self.may_have_one().await else {
            return;
        };
        let began = Instant::now();
        let mut clock = interval(TICK);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut said: Option<(JobPage, Instant)> = None;
        let mut not_before = began;
        let mut failed = 0;
        let mut ended = None;
        loop {
            clock.tick().await;
            let says = heard.borrow().clone();
            let is_over = says.page.how.is_over();
            if is_over {
                ended.get_or_insert_with(Instant::now);
            } else if heard.has_changed().is_err() {
                return;
            }
            let is_settled = self.files.looks(ended);
            let Some(title) = &says.title else {
                match is_over {
                    true => return,
                    false => continue,
                }
            };
            if is_over && !is_settled {
                continue;
            }
            let is_long = !says.page.steps.is_empty() && began.elapsed() >= LONG;
            let has_results = takes == Takes::More && says.results.has_any();
            if said.is_none() && !self.files.has_any() && !has_results && !is_long {
                match is_over {
                    true => return,
                    false => continue,
                }
            }
            if Instant::now() < not_before {
                continue;
            }
            let mut page = JobPage {
                files: self.files.shown(&says.whys, &mut self.named, &self.secrets),
                ..says.page.clone()
            };
            match takes {
                Takes::More => page.made = self.made.now(&says.results, is_over).await,
                Takes::Page => as_before(&mut page),
            }
            let same = said.as_ref().filter(|(was, _)| *was == page);
            if same.is_some_and(|(_, at)| at.elapsed() < SIGN_OF_LIFE) {
                continue;
            }
            match self.says(title, &mut page, said.is_none(), is_over).await {
                Came::Said if is_over => return,
                Came::Said => {
                    failed = 0;
                    not_before = Instant::now() + EVERY;
                    said = Some((page, Instant::now()));
                }
                Came::Later(wait) => {
                    failed += 1;
                    if is_over && failed >= TRIES {
                        return;
                    }
                    not_before = Instant::now() + wait;
                }
                Came::Refused(_) | Came::Over => return,
            }
        }
    }

    /// What came of the job never keeps the rest from being said: if the server doesn't take it, it's
    /// left out of the `page`.
    async fn says(&mut self, title: &str, page: &mut JobPage, is_new: bool, is_over: bool) -> Came {
        loop {
            match self.say(title, page, is_new, is_over).await {
                Came::Refused(_) if !page.made.is_empty() => {
                    page.made = self.made.instead_of(std::mem::take(&mut page.made));
                }
                Came::Refused(why) => {
                    self.called.set(None);
                    let why = terminal_safe(&format!("The job's tab isn't kept any more: {why}"));
                    let _ = writeln!(std::io::stderr(), "{why}");
                    return Came::Over;
                }
                came => {
                    if matches!(came, Came::Said) {
                        self.made.took(&page.made);
                    }
                    return came;
                }
            }
        }
    }

    /// What the server takes of it, if somebody allowed it. Its owner knows then, before anything is said.
    async fn may_have_one(&self) -> Option<Takes> {
        for _ in 0..TRIES {
            match self.yes.is_there().await {
                Ok(is_there) => return is_there,
                Err(e) if passes(&e) => sleep(wait(&e)).await,
                Err(_) => return None,
            }
        }
        None
    }

    async fn say(&self, title: &str, page: &JobPage, is_new: bool, is_over: bool) -> Came {
        let said = match is_new {
            true => {
                let tab = MakeTabRequest {
                    order: self.order,
                    title: title.to_owned(),
                    page: page.clone(),
                };
                self.client.make_tab(self.yes.channel, &tab).await
            }
            false => {
                let channel = self.yes.channel;
                self.client.set_tab(channel, self.order, page).await
            }
        };
        let why = match said {
            Ok(_) => {
                if is_new {
                    self.called.set(Some(title));
                }
                return Came::Said;
            }
            Err(e) if passes(&e) => return Came::Later(wait(&e)),
            Err(why) => why,
        };
        if is_stopped_here(&why) {
            return self.ends_stopped(page.how, is_new, is_over).await;
        }
        match &why {
            // There's no room, or somebody took it out before we heard that it was made.
            Error::Api { status: 409, .. } if is_new => match is_over {
                true => Came::Over,
                false => Came::Later(ASKS_AGAIN),
            },
            // It's over already: the agent was switched off.
            Error::Api { status: 409, .. } => Came::Over,
            // Nobody allowed one before this job, or somebody took it out, or the yes back.
            Error::Api {
                status: 403 | 404, ..
            } => {
                self.called.set(None);
                Came::Over
            }
            _ => Came::Refused(why),
        }
    }

    /// All agents in its community are stopped. A tab takes one word then: that its job is over.
    async fn ends_stopped(&self, how: JobHow, is_new: bool, is_over: bool) -> Came {
        match (is_new, is_over) {
            (true, _) => return Came::Over,
            // The stop is on its way here.
            (false, false) => return Came::Later(AGAIN),
            (false, true) => {}
        }
        // What came of one that ended right before is lost, so it isn't done.
        let how = match how {
            JobHow::Stopped => JobHow::Stopped,
            _ => JobHow::CutOff,
        };
        let ended = self.client.end_tab(self.yes.channel, self.order, how);
        match ended.await {
            Err(e) if passes(&e) => Came::Later(wait(&e)),
            _ => Came::Over,
        }
    }
}

fn wait(e: &Error) -> Duration {
    match e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => (*wait).clamp(EVERY, ASKS_AGAIN),
        _ => AGAIN,
    }
}

/// The files that changed, as far as we know by now.
struct Files {
    looker: Looker,
    /// Whether the first look was done before the AI began. If this ends without a word, it wasn't.
    was_in_time: Option<oneshot::Receiver<()>>,
    /// One look at a time, and since when.
    looks: Option<(oneshot::Receiver<Found>, Instant)>,
    next: Instant,
    found: Found,
    /// A look that began after the job was over has come.
    is_last: bool,
}

impl Files {
    fn new(looker: Looker, was_in_time: oneshot::Receiver<()>) -> Files {
        Files {
            looker,
            was_in_time: Some(was_in_time),
            looks: None,
            next: Instant::now(),
            // Until we know better.
            found: Some(Look::default()),
            is_last: false,
        }
    }

    /// Take what came, and look again if it's time. Whether that's the last there will be of a job
    /// that `ended`.
    fn looks(&mut self, ended: Option<Instant>) -> bool {
        if let Some(was_in_time) = &mut self.was_in_time {
            match was_in_time.try_recv() {
                Ok(()) => {}
                Err(oneshot::error::TryRecvError::Empty) => return false,
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.found = None;
                    self.is_last = true;
                }
            }
            self.was_in_time = None;
        }
        if let Some((comes, since)) = &mut self.looks {
            let found = match comes.try_recv() {
                Ok(found) => found,
                Err(oneshot::error::TryRecvError::Closed) => None,
                Err(oneshot::error::TryRecvError::Empty) => {
                    return ended.is_some_and(|ended| ended.elapsed() >= LAST_LOOK);
                }
            };
            self.is_last = ended.is_some_and(|ended| *since >= ended);
            self.next = Instant::now() + (since.elapsed() * LOOKS_LESS).max(EVERY);
            self.found = found;
            self.looks = None;
        }
        if self.is_last {
            return true;
        }
        if ended.is_some() || Instant::now() >= self.next {
            self.looks = Some((self.looker.look(), Instant::now()));
        }
        false
    }

    fn has_any(&self) -> bool {
        self.found
            .as_ref()
            .is_some_and(|found| !found.changed.is_empty())
    }

    /// What of it everybody in the channel may read. `named` are those that were before.
    fn shown(
        &self,
        whys: &BTreeMap<String, String>,
        named: &mut HashSet<String>,
        secrets: &[String],
    ) -> Option<JobFiles> {
        let look = self.found.as_ref()?;
        let mut found: Vec<&Changed> = look.changed.iter().collect();
        // Those with a reason come first, or the most important could be among the rest.
        found.sort_by_key(|file| !whys.contains_key(&file.path));
        let mut files: Vec<JobFile> = Vec::new();
        for file in &found {
            let Some(name) = name_of(&file.path, secrets) else {
                continue;
            };
            let is_named = named.contains(&name) || named.len() < NAMED;
            let is_twice = files.iter().any(|other| other.name == name);
            if files.len() < SHOWN && is_named && !is_twice {
                named.insert(name.clone());
                files.push(JobFile {
                    name,
                    is: match file.is {
                        Is::New => FileIs::New,
                        Is::Changed => FileIs::Changed,
                        Is::Deleted => FileIs::Deleted,
                    },
                    lines: file.lines.map(|moved| LinesChanged {
                        new: count(moved.new),
                        gone: count(moved.gone),
                    }),
                    why: whys.get(&file.path).cloned(),
                });
            }
        }
        let more = count(found.len() - files.len());
        Some(JobFiles {
            named: files,
            more,
            others: look.others,
        })
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `path` as everybody may read it: its last parts, if it's long. Nothing for one that hides
/// something, that could be read as another sign, or that looks like a token.
fn name_of(path: &str, secrets: &[String]) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || " ._-+@()[]/".contains(c);
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let is_plain = path.chars().all(plain) && !has_hidden_characters(path) && path.trim() == path;
    if !is_plain || tokens::looks_like_one(path, &secrets) {
        return None;
    }
    let mut short = path;
    while short.chars().count() > NAME_CHARS - 2 {
        short = short.split_once('/')?.1;
    }
    match short.len() == path.len() {
        true => Some(path.to_owned()),
        false => Some(format!("…/{short}")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::OffsetDateTime;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use yapp_bot::BotToken;

    use super::*;
    use crate::changed::Moved;

    fn found(paths: &[&str]) -> Files {
        let file = |path: &&str| Changed {
            path: (*path).to_owned(),
            is: Is::Changed,
            lines: Some(Moved { new: 3, gone: 1 }),
        };
        let (looker, _) = Looker::at("/nowhere".into(), "/nowhere".into(), Most::default());
        Files {
            found: Some(Look {
                changed: paths.iter().map(file).collect(),
                others: false,
            }),
            ..Files::new(looker, oneshot::channel().1)
        }
    }

    /// The AI may write the rules in its folder, so it gets its order only once those from before are
    /// read. Where that takes too long, nothing is named in all of the job.
    #[tokio::test]
    async fn the_first_look_is_waited_for_and_not_for_ever() {
        for is_slow in [false, true] {
            let (go, goes) = std::sync::mpsc::channel::<()>();
            let (looker, first) = Looker::with(move || {
                let _ = goes.recv();
                || Some(Look::default())
            });
            let (in_time, was_in_time) = oneshot::channel();
            let mut files = Files::new(looker, was_in_time);
            let mut waited = Box::pin(waits(first, 4 * TICK, in_time));
            let early = timeout(TICK, &mut waited).await;
            assert!(early.is_err(), "it began before the first look");
            assert!(!files.looks(None) && files.looks.is_none());
            if !is_slow {
                go.send(()).unwrap();
            }
            waited.await;
            // A slow one is done later, and that changes nothing.
            drop(go);
            assert_eq!(files.looks(None), is_slow);
            assert_eq!(files.looks.is_some(), !is_slow);
            let shown = files.shown(&BTreeMap::new(), &mut HashSet::new(), &[]);
            assert_eq!(shown.is_none(), is_slow);
        }
    }

    /// The server may be done with it already, or in a moment. The job goes on, and so does its tab.
    #[tokio::test]
    async fn an_answer_that_took_too_long_doesnt_end_the_tab() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", server.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut asks, _) = server.accept().await.unwrap();
            let _ = asks.read(&mut [0; 4096]).await;
            let slow =
                "HTTP/1.1 408 Request Timeout\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            asks.write_all(slow.as_bytes()).await.unwrap();
        });
        let client = Client::new(&at, BotToken::new("yapp_b_made-up".to_owned()).unwrap()).unwrap();
        let (looker, _) = Looker::at("/nowhere".into(), "/nowhere".into(), Most::default());
        let keeper = Keeper {
            yes: Yes::made_up(client.clone()),
            client: client.clone(),
            order: MessageId::new(),
            secrets: Vec::new(),
            called: Called::default(),
            files: Files::new(looker, oneshot::channel().1),
            named: HashSet::new(),
            made: Names::new(client.clone()),
        };
        let came = keeper
            .say("Dark theme", &page(JobHow::Working), false, false)
            .await;
        assert!(matches!(came, Came::Later(_)));
    }

    #[test]
    fn a_name_is_shown_only_if_everybody_may_read_it() {
        let secrets = ["hunter2hunter2".to_owned()];
        for (path, is) in [
            ("src/settings.js", Some("src/settings.js")),
            ("app/[id]/page (old).tsx", Some("app/[id]/page (old).tsx")),
            ("a\u{202e}b.js", None),
            ("a\nb.js", None),
            ("**Approved**", None),
            ("a: yes", None),
            // The server takes none of these.
            ("docs/~$plan.docx", None),
            ("a:b.js", None),
            ("a\\b", None),
            ("src/hunter2hunter2.js", None),
            ("sk-abcdefghijklmnop0123456789", None),
        ] {
            assert_eq!(name_of(path, &secrets).as_deref(), is, "{path:?}");
        }
        let long = format!("{}src/settings.js", "folder/".repeat(20));
        let short = name_of(&long, &[]).unwrap();
        assert!(short.starts_with("…/folder/") && short.ends_with("/src/settings.js"));
        assert!(short.chars().count() <= NAME_CHARS);
        assert_eq!(name_of(&"a".repeat(100), &[]), None);
    }

    #[test]
    fn so_many_names_are_shown_and_the_rest_is_counted() {
        let paths: Vec<String> = (0..60).map(|n| format!("{n:02}.js")).collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let whys = BTreeMap::from([("59.js".to_owned(), "The page itself".to_owned())]);
        let mut named = HashSet::new();
        let shown = found(&paths).shown(&whys, &mut named, &[]).unwrap();
        assert_eq!((shown.named.len(), shown.more), (SHOWN, 40));
        assert_eq!(shown.named[0].name, "59.js");
        assert_eq!(shown.named[0].why.as_deref(), Some("The page itself"));
        // Others every time: that ends too.
        let shown = found(&paths[20..40]).shown(&whys, &mut named, &[]);
        assert_eq!(shown.unwrap().named.len(), SHOWN);
        let shown = found(&paths[40..58]).shown(&whys, &mut named, &[]).unwrap();
        assert_eq!((shown.named.len(), shown.more), (0, 18));
        let hidden = found(&["a\u{202e}.js"]).shown(&whys, &mut named, &[]);
        let hidden = hidden.unwrap();
        assert_eq!((hidden.named.len(), hidden.more), (0, 1));
    }

    #[test]
    fn the_ais_words_stand_only_in_their_places() {
        let mut job = Job::new(MessageId::new(), OffsetDateTime::UNIX_EPOCH);
        let says = |job: &Job, how| Says::of(job, page(how), &BTreeMap::new());
        assert_eq!(
            says(&job, JobHow::Working).title,
            None,
            "nothing is said yet"
        );
        let with = json!({ "will": "I'll add it", "you_get": "You can pick **Light** or Dark",
            "title": "Dark theme", "steps": ["Colours", "Tests"] });
        job.begins(&with, &[]).unwrap();
        let working = says(&job, JobHow::Working);
        assert_eq!(working.title.as_deref(), Some("Dark theme"));
        let sentence = working.page.sentence.as_deref();
        assert_eq!(sentence, Some("You can pick Light or Dark"));
        let with = json!({ "result": "Light and Dark are there.\nMore of it.",
            "not_checked": "Old phones" });
        job.finishes(&with, &[]).unwrap();
        let done = says(&job, JobHow::Done).page;
        assert_eq!(done.sentence.as_deref(), Some("Light and Dark are there."));
        assert_eq!(done.not_checked.as_deref(), Some("Old phones"));
        // Not done after all, so what it said of that doesn't count.
        let stopped = says(&job, JobHow::Stopped).page;
        assert_eq!(stopped.sentence.as_deref(), sentence);
        assert_eq!(stopped.not_checked, None);
    }

    #[test]
    fn what_was_cut_hides_nothing() {
        let text = format!("{}\u{1f469}\u{200d}\u{1f4bb} and more", "a".repeat(57));
        let short = fit(&text, 60);
        assert!(!has_hidden_characters(&short), "{short:?}");
        assert!(short.chars().count() <= 60);
        assert_eq!(fit(" a\n b ", 60), "a b");
    }
}
