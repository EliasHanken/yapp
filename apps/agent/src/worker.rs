//! `yapp-agent run`: one agent that we start ourselves, from its owner's word to the result. It
//! listens in the agent's channel, starts the AI for each order and ends it after, shows how far the
//! job is in one message that changes, and says what came of it in a new one.
//!
//! **When the channel gets a new message is decided here and not by the AI:** a question that holds
//! the job up, a promise that changes, something to look at (once an hour at most), the end. All
//! else changes the one that's there.

mod builds;
mod chosen;
mod docs;
mod planned;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use panel_helper::terminal_safe;
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval, timeout};
use uuid::Uuid;
use yapp_bot::Card;
use yapp_bot::types::{AgentModelDto, AgentStopId, BotMessageDto, BotStopDto};
use yapp_domain::{MessageId, UserId};

use crate::acp::{self, Ai, Asked, End, Kind, Question, TaskHow, Tells};
use crate::all_stop;
use crate::allows::{self, Learned};
use crate::board::Board;
use crate::bridge::{self, Bridge, May};
use crate::claude::Version;
use crate::command::{self, Does};
use crate::config::{self, Config};
use crate::connect::{ASKS, BUILDS, READS};
use crate::doing::{AtWork, Doings};
use crate::empty::Empty;
use crate::ends::Ends;
use crate::folder::{self, Around, TopGit};
use crate::guard::{Apart, Guard, Rests, TOO_LONG, Verdict, is_set};
use crate::in_answer::{InAnswer, KEPT, TOO_OLD};
use crate::job::asks;
use crate::job::shown::{self, Beside, Marked};
use crate::job::{Ended, How, Job, Theirs, Why};
use crate::job_page::Made;
use crate::keep::Keep;
use crate::level::{self, Level};
use crate::offers::Offers;
use crate::orders::{Came, Door, No, Order, Said};
use crate::outside::{GoesBy, Writes};
use crate::own::{self, Own};
use crate::pages::{Ask, What};
use crate::plans::{Plan, Plans};
use crate::settings::{
    ADD_TO_ANSWER, BEGIN, Below, COMMAND, FILE, FINISH, HOOK, MODE, MORE, NOW, OUTSIDE, Opens,
    PAGES, Places, READY, SHOW, TOOLS,
};
use crate::steps::Steps;
use crate::tab::{Tabs, Yes};
use crate::tools::{Call, Desk};
use crate::wants::Wants;
use crate::ways::Choice;
use crate::words::{Me, Word};
use crate::yapp::{self, Heard, Post, Wish, Wishes};
use crate::{at_home, look, own_git, place, settings, setup, start, tool};
use builds::Becomes;
use docs::Docs;

const TICK: Duration = Duration::from_millis(500);
const AT_ONCE: usize = 32;
/// An answer that comes sooner needs no word about the work.
const QUICK: Duration = Duration::from_secs(30);
/// An app shows somebody as typing for a few seconds.
const TYPES_EVERY: Duration = Duration::from_secs(3);
/// How long a question waits for its person, unless it's a Builder's. Then it's a no.
const ASKS_FOR: Duration = Duration::from_mins(10);
/// So many commands are kept that our hook told of.
const HEARD: usize = 64;
/// How long a question can't be answered at first.
const SHUT_FOR: Duration = Duration::from_secs(2);
/// What the AI hears of a command that its person couldn't read on one screen.
const SPLIT_IT: &str = "That command is too long to show your person, so it didn't run. Split it into \
    shorter ones, or write it to a file in your folder and run that.";
/// How often the channel hears of something to look at. In between it stands in the message that
/// changes.
const READY_EVERY: Duration = Duration::from_mins(60);
/// How often a promise may change with a message of its own, in one job.
const CHANGES: u8 = 3;
/// How long the AI may take to end its turn after a Stop. Then it's ended.
const ENDS: Duration = Duration::from_millis(700);
const TELLS_STRANGERS: Duration = Duration::from_mins(10);
const MOST_WAITING: usize = 20;
/// How often the AI is started for an order, if its tool renews itself meanwhile.
const STARTS: usize = 2;
/// How much of what the AI says is kept, for the end.
const LAST_WORDS: usize = 16_000;
const LAST_WORDS_SHOWN: usize = 2000;
/// How long the last messages may take when the program ends.
const LAST_POSTS: Duration = Duration::from_secs(5);
/// Who stopped it, if the server can't say.
const SOMEBODY: &str = "Somebody who manages this community";
const TWICE: &str = "This is finished already, and its result is in its page.";

/// For a Builder's person. An agent can't make one, as git would go by what it put in there.
const NO_GIT: &str = "There's no git folder in its project, so it can't commit. If it should, end it, run \
    git init there yourself, and start it again.";

type Starting = Pin<Box<dyn Future<Output = Result<Begun>>>>;

/// The AI, right after its start.
struct Begun {
    ai: Box<Ai>,
    session: String,
    version: Version,
    today: (May, Option<String>),
    /// What it may do for this order: that, or less.
    may: May,
    /// Its model, and those that there are.
    model: Option<String>,
    models: Vec<AgentModelDto>,
    /// How hard it thinks, and how hard models can.
    effort: Option<String>,
    efforts: Vec<Learned>,
    /// [`May::follows_its_shell`].
    follows: bool,
    /// What it's kept from as it began.
    apart: Apart,
    /// What its hook says to be known.
    secret: String,
}

/// Where its AI is.
enum At {
    Rest,
    Starting(Starting),
    Works(Box<Ai>),
}

/// The order it's on.
struct Now {
    /// What the AI gets to do.
    prompt: String,
    /// What it says at the end is a plan that it could build from.
    is_a_plan: bool,
    job: Job,
    order: Order,
    board: Board,
    began: Instant,
    /// The last time the AI showed that it's there.
    seen: Instant,
    typed: Option<Instant>,
    steps: Steps,
    /// For what's said live of it, and nothing else.
    at_work: AtWork,
    helpers: HashSet<String>,
    question: Option<Open>,
    /// A Builder's questions that come after that one.
    in_line: VecDeque<Question>,
    /// The order that was given to the AI in the middle of this one, until the tool says whether it
    /// got in.
    given: Option<MessageId>,
    /// The last commands that our hook told of.
    commands: VecDeque<ToldOf>,
    /// One of them could have moved the shell, and where it is by now isn't known. It is again after
    /// all steps of that moment, if the check proved that our hook is told ([`Setup::follows`]).
    has_moved: bool,
    /// What stands under its answer.
    shows: InAnswer,
    /// The words since its last step.
    last_words: String,
    changes: u8,
    /// The channel heard why every step is refused by now.
    said_shut: bool,
    /// A question of the AI's got a no, in words for the channel.
    no: Option<&'static str>,
    /// Its owner said stop, or all agents are stopped, and by then it's ended.
    stops: Option<Instant>,
    /// Who stopped it, if that wasn't its owner.
    stopped_by: Option<String>,
    /// The AI or this program ended in the middle.
    is_cut_off: bool,
    /// The AI promised nothing and ended with a short answer: that's all there is to it.
    only_answered: bool,
}

impl Now {
    /// As far as we know it. Everything that people read of its end goes by this.
    fn how_it_ended(&self) -> Ended {
        match &self.job.result {
            _ if self.stops.is_some() => Ended::Stopped,
            Some(outcome) => outcome.ended(self.no.is_some()),
            None if self.is_cut_off => Ended::CutOff,
            None if self.only_answered && self.no.is_none() => Ended::Done,
            None => Ended::NotFinished,
        }
    }

    /// What the `command` of a `step` does, if it's the one that our hook told of.
    fn knows(&self, step: &str, command: &str, setup: &Setup) -> Does {
        let mut heard = self.commands.iter().rev();
        let heard = heard.find(|heard| heard.step == step);
        let heard = heard.filter(|heard| heard.command == command);
        heard.map_or(Does::Unclear, |heard| {
            let at = heard.at.as_deref().filter(|at| {
                let counts = setup.follows || *at == setup.folder;
                counts && !self.has_moved
            });
            setup.does(command, at)
        })
    }
}

/// A command that our hook told of.
struct ToldOf {
    step: String,
    command: String,
    /// It's to run without the sandbox.
    outside: bool,
    /// Where the shell is by the hook, if that's in the agent's folder.
    at: Option<PathBuf>,
}

/// A question that waits for its person.
struct Open {
    what: Waits,
    /// A Builder's waits however long it takes.
    until: Option<Instant>,
    /// The keys are shut at first, or what's typed for another question would count for this one.
    shut_until: Option<Instant>,
    /// This one's yes has a number: it lets a command out of the sandbox, or the one before ended by itself
    /// and somebody may be typing its yes.
    number: Option<u32>,
    /// The command, in marked rows, if it was only told what it does.
    behind: Option<String>,
    /// For a command outside the sandbox: a yes counts only if these are what they were.
    goes_by: Option<GoesBy>,
}

impl Open {
    fn prompt(&self) -> String {
        shown::may_it(self.number, self.behind.is_some())
    }
}

/// What waits for a yes.
enum Waits {
    /// A step of the AI tool's own.
    Step(Asked),
    /// The same about something that's no command.
    Else(Asked),
    /// A page that the AI would like to make.
    Page(Call, What),
}

impl Waits {
    /// What the channel reads of a no, once the job is over.
    fn no(&self, answered: bool) -> &'static str {
        match (self, answered) {
            (Waits::Step(_), true) => shown::NO_TO_A_COMMAND,
            (Waits::Step(_), false) => shown::NO_ANSWER,
            (Waits::Else(_), true) => asks::NO,
            (Waits::Else(_), false) => asks::NO_ANSWER,
            (Waits::Page(..), true) => shown::NO_TO_A_PAGE,
            (Waits::Page(..), false) => shown::NO_ANSWER_TO_A_PAGE,
        }
    }

    fn is_step(&self, id: &Asked) -> bool {
        matches!(self, Waits::Step(step) | Waits::Else(step) if step == id)
    }

    /// The AI gave up waiting, so nothing comes of a yes any more. Of a step it says so itself.
    fn is_given_up(&self) -> bool {
        matches!(self, Waits::Page(call, _) if call.is_given_up())
    }
}

/// Something that happens.
enum Event {
    Heard(Option<Heard>),
    Called(Call),
    Typed(Option<String>),
    Began(Result<Begun>),
    Told(Result<Tells>),
    Tick,
    Ends,
}

/// What stays the same while it runs.
struct Setup {
    own: Own,
    /// Its owner, as kept here when it was set up.
    owner: UserId,
    name: String,
    config: config::Ai,
    /// With the settings folder that the AI tool is started with.
    around: Around,
    folder: PathBuf,
    ours: PathBuf,
    bridge: Bridge,
    /// Where the AI tool is started.
    empty: Empty,
    /// By its person's word. What comes of it today is in `today`.
    level: Level,
    /// Where it can write, as far as a command outside could go by what's there.
    writes: Writes,
    /// Folders with programs that a Builder may read.
    programs: Vec<PathBuf>,
    /// What it may do, and what its owner has to know of that.
    today: (May, Option<String>),
    /// What the order that it's on may do. **Never more than `today`**, and less if its person chose
    /// so ([`May::narrowed`]).
    may: May,
    /// [`May::follows_its_shell`].
    follows: bool,
    guard: Guard,
    /// What each secret for a hook begins with, see [`secret_for_a_hook`].
    hooks: String,
    /// Never part of a message: that, and the token.
    secrets: Vec<String>,
}

/// A new one for each start, so that an AI that was ended can't speak for the next. All begin with the same
/// words that nobody can guess: by those each is kept out of our messages, whichever start it's of.
fn secret_for_a_hook(hooks: &str) -> String {
    format!("{hooks}{}", Uuid::new_v4().simple())
}

/// What the walls are made from, at each start of its AI: what's in the folder can be another by then.
struct Walls {
    folder: PathBuf,
    around: Around,
    /// If it's to be one.
    builder: Option<Builds>,
}

struct Builds {
    programs: Vec<PathBuf>,
    cache: PathBuf,
    has_git: bool,
    /// Those further down that are known.
    notes: Vec<PathBuf>,
}

impl Walls {
    /// For one that `may` do that, with a hook that says `secret`.
    fn today(&self, may: May, secret: &str) -> Result<(Apart, Value)> {
        let sign_ins = self.around.sign_ins();
        let places = Places {
            project: &self.folder,
            agents: &self.around.agents,
            sign_ins: &sign_ins,
        };
        if may != May::Build {
            let below = Below::here(&self.folder)?;
            let walls = settings::claude(&places, &[], secret, &below)?;
            return Ok((Apart::default(), walls));
        }
        let builds = self.builder.as_ref();
        let builds = builds.context("It isn't to be a Builder")?;
        let apart = Apart::of(&self.folder, builds.notes.clone());
        let opens = Opens {
            tools: &builds.programs,
            cache: &builds.cache,
            git: builds.has_git,
            steers: &apart.steers,
            notes: &apart.notes,
        };
        let walls = settings::builder(&places, secret, &opens)?;
        Ok((apart, walls))
    }
}

struct Worker {
    setup: Setup,
    door: Door,
    desk: Desk,
    heard: mpsc::Receiver<Heard>,
    wishes: mpsc::Sender<Wish>,
    asks: mpsc::Sender<Ask>,
    typed: mpsc::Receiver<String>,
    /// Somebody may still type.
    somebody: bool,
    /// How many questions there were, and whether the last one ended without an answer.
    questions: u32,
    ended_by_itself: bool,
    clock: Interval,
    me: Option<Me>,
    /// Its own messages.
    ours: HashSet<MessageId>,
    at: At,
    now: Option<Now>,
    /// The boards of jobs that are over, until they've said so.
    boards: Vec<Board>,
    waiting: VecDeque<Order>,
    /// One of them is read once more, right before it's begun.
    looks: Option<Order>,
    /// And then the plan that it answers.
    looks_at: Option<Plan>,
    plans: Plans,
    /// The number of each post, and which message its board answers, if it's one of a board.
    posts: HashMap<u64, Option<MessageId>>,
    docs: Docs,
    tabs: Tabs,
    doings: Doings,
    offers: Offers,
    number: u64,
    /// The steps of the last job.
    steps: String,
    told_strangers: Option<Instant>,
    said_ready: Option<Instant>,
    /// When a Stop could have come last.
    last_heard: Instant,
    /// The last stop of all agents that it heard.
    all_stop: Option<AgentStopId>,
    /// That one is kept, and still to be answered.
    answers_it: bool,
    /// It came just now.
    heard_it: bool,
}

/// Run the agent in `own` until its program is ended, or the server doesn't know it any more.
pub async fn run(own: &Own) -> Result<()> {
    let _held = own.hold()?;
    own.check_private()?;
    let mut config = Config::read(own)?;
    if let Some(word) = level::at_the_start(own, &mut config)? {
        tell(&word);
    }
    if let Some(word) = allows::at_the_start(own, &mut config)? {
        tell(&word);
    }
    let Some(ai) = config.ai.clone() else {
        bail!(
            "This agent is started in a terminal, with {}",
            own.start().display()
        );
    };
    let keep = Keep::at(own, ai.secrets)?;
    let token = keep.token()?;
    let client = yapp::client(&config.server, token.clone())?;
    let me = client.me().await;
    let name = me.map_or_else(|_| "Your agent".to_owned(), |me| me.user.display_name);
    let setup = Setup::look(own, &ai, config.owner, name, token.expose().to_owned()).await?;
    tell(&setup.at_the_start());
    if let Some(word) = Made::word_at_the_start(own) {
        tell(&word);
    }
    let only_reads = setup.today.0 == May::LookOnly;
    if let Some(word) = place::word_at_the_start(own, only_reads).await {
        tell(&word);
    }

    let plans = Plans::of(own);
    let secrets = setup.secrets.clone();
    let (folder, home) = (&setup.folder, &setup.around.home);
    let yes = Yes::new(client.clone(), own, &config);
    if let Some(word) = yes.word_at_the_start() {
        tell(&word);
    }
    let tabs = Tabs::new(client.clone(), yes, folder, home, &secrets);
    let doings = Doings::new(client.clone(), config.channel);
    let offers = Offers::new(client.clone(), &config, setup.today.0);
    let (to_us, heard) = mpsc::channel(AT_ONCE);
    let (wishes, channel) = mpsc::channel(AT_ONCE);
    let (asks, pages) = mpsc::channel(AT_ONCE);
    let mut clock = interval(TICK);
    clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut worker = Worker {
        door: Door::of(own)?,
        desk: Desk::open(own)?,
        setup,
        heard,
        wishes,
        asks,
        typed: typed(),
        somebody: true,
        questions: 0,
        ended_by_itself: false,
        clock,
        me: None,
        ours: HashSet::new(),
        at: At::Rest,
        now: None,
        boards: Vec::new(),
        waiting: VecDeque::new(),
        looks: None,
        looks_at: None,
        plans,
        posts: HashMap::new(),
        docs: Docs::default(),
        tabs,
        doings,
        offers,
        number: 0,
        steps: String::new(),
        told_strangers: None,
        said_ready: None,
        last_heard: Instant::now(),
        all_stop: None,
        answers_it: false,
        heard_it: false,
    };
    tokio::spawn(yapp::run(
        client,
        config,
        to_us,
        Wishes {
            channel,
            pages,
            secrets,
        },
    ));
    worker.works().await
}

impl Setup {
    /// Look around before anything starts, as a console does ([`start::place`]).
    async fn look(
        own: &Own,
        ai: &config::Ai,
        owner: UserId,
        name: String,
        token: String,
    ) -> Result<Setup> {
        let tool = tool::by_id(&ai.tool)?;
        let around = Around::with(own.all(), ai.settings.clone())?;
        let path = std::env::var_os("PATH").context("There's no PATH here.")?;
        let ours_ = start::ours()?;
        let programs = start::Programs {
            ours: &ours_,
            claude: &ai.program,
            path: Some(&path),
        };
        let (_, folder) = start::place(own, &around, &programs)?;
        let bridge = Bridge::find(own.all(), &path)?;
        bridge.node.is_outside(&folder, own.all())?;
        let empty = Empty::new(own.all())?;
        let version = tool::version(tool, &ai.program, &empty).await?;
        let pays = tool::pays(tool, &ai.program, ai.settings.as_deref(), &empty).await?;
        tool::may_start(tool, pays.unwrap_or(ai.pays), tool::own_plan_is_on())?;

        let hooks = Uuid::new_v4().simple().to_string();
        let level = ai.level();
        let top_git = match level {
            Level::Builder => folder::top_git_of_a_builder(&folder)?,
            Level::Careful => folder::top_git(&folder),
        };
        if level == Level::Builder && top_git == TopGit::Nothing {
            tell(NO_GIT);
        }
        let mut programs = Vec::new();
        let temp = [std::env::temp_dir(), PathBuf::from("/tmp")];
        let temp = temp.iter().filter_map(|temp| temp.canonicalize().ok());
        let mut writes = Writes {
            folder: folder.clone(),
            others: temp.collect(),
        };
        if level == Level::Builder {
            programs = at_home::folders(&around.home);
            let cache = at_home::cache_in(&at_home::caches(&around.home), own.path())?;
            let git = look::goes_by(&folder).word(&folder);
            let words = [git, look::hooks_on(&folder), own_git::word()];
            for word in words.into_iter().flatten() {
                tell(&word);
            }
            writes.others.insert(0, cache);
        }
        let today = May::today(level, &around, version);
        let (gits, new) = start::whats_there(own, &folder)?;
        if let Some(new) = new {
            tell(&new);
        }
        let kept =
            serde_json::to_string(&gits).context("A folder there has a name that isn't text")?;
        own.put(&own.gits(), &kept, own::Kind::Kept)?;
        let guard = Guard {
            builds: today.0 == May::Build,
            top_git,
            apart: Apart {
                below: gits.notes(),
                ..Apart::default()
            },
            rests: Rests::with(&gits),
            secret: secret_for_a_hook(&hooks),
            folder: folder.clone(),
            home: around.home.clone(),
            wrong: None,
            version: Some(version),
            gits: Some(gits),
            more: &MORE,
            connected: true,
            auto: None,
        };
        let mut setup = Setup {
            own: own.clone(),
            owner,
            name,
            config: ai.clone(),
            folder,
            ours: ours_,
            bridge,
            empty,
            level,
            writes,
            programs,
            follows: today.0.follows_its_shell(&around, version),
            may: today.0,
            today,
            around,
            guard,
            secrets: vec![hooks.clone(), token],
            hooks,
        };
        // Before anybody waits for it.
        let walls = setup.walls();
        walls.today(May::WorkInItsFolder, &setup.guard.secret)?;
        if walls.builder.is_some() {
            setup.guard.apart = walls.today(May::Build, &setup.guard.secret)?.0;
        }
        Ok(setup)
    }

    fn walls(&self) -> Walls {
        // Its cache is the first place besides its folder where it can write.
        let cache = self.writes.others.first();
        let cache = cache.filter(|_| self.level == Level::Builder);
        Walls {
            folder: self.folder.clone(),
            around: self.around.clone(),
            builder: cache.map(|cache| Builds {
                programs: self.programs.clone(),
                cache: cache.clone(),
                has_git: matches!(self.guard.top_git, TopGit::Folder(_)),
                notes: self.guard.apart.below.clone(),
            }),
        }
    }

    /// What `command` does with the shell `at` a place in the folder, or somewhere.
    fn does(&self, command: &str, at: Option<&Path>) -> Does {
        let path = std::env::var_os("PATH");
        command::does(command, self.here(at, path.as_deref()))
    }

    fn may_move(&self, command: &str, at: Option<&Path>) -> bool {
        let path = std::env::var_os("PATH");
        command::may_move(command, self.here(at, path.as_deref()))
    }

    fn here<'a>(&'a self, at: Option<&'a Path>, path: Option<&'a OsStr>) -> command::Here<'a> {
        command::Here {
            folder: &self.folder,
            at,
            path,
        }
    }

    fn at_the_start(&self) -> String {
        let may = match &self.today {
            (May::Build, _) => {
                let path = std::env::var_os("PATH");
                let shut = at_home::told(path.as_deref(), &self.around.home, &self.programs);
                let shut = shut.map_or(String::new(), |shut| format!("\n{shut}"));
                format!("It's a Builder. {BUILDS}{shut}")
            }
            (May::WorkInItsFolder, why) => {
                let path = std::env::var_os("PATH");
                let shut = at_home::told(path.as_deref(), &self.around.home, &[]);
                let shut = shut.map_or(String::new(), |shut| format!("\n{shut}"));
                // One that's to be a Builder, and isn't yet.
                let why = why.as_ref().map_or(String::new(), |why| format!("\n{why}"));
                format!("It works in that folder. {ASKS} {READS}{shut}{why}")
            }
            (May::LookOnly, Some(why)) => {
                format!("It only reads for now, there and in Docs: {why}")
            }
            (May::LookOnly, None) => {
                "It only reads for now, there and in Docs: its walls weren't tried on this \
                 computer, with this Claude Code. To try them: yapp-agent check --connected"
                    .to_owned()
            }
        };
        let (name, folder) = (&self.name, self.folder.display());
        format!("{name} is there, in {folder}. {may}\nCtrl+C ends it.")
    }

    /// Start the AI, and go on with the session before if there's one. Claude Code renews itself
    /// while we run, so which one it is, and what it may do, is looked at each time. It can do so
    /// right then too, so it's looked at again once it runs: if it's another by then, this one is
    /// ended before it gets an order, and started once more.
    ///
    /// It gets the smaller of what it may do and its person's `choice`.
    fn start(&self, choice: &Choice) -> Result<Starting> {
        let (program, settings) = (self.config.program.clone(), self.config.settings.as_deref());
        let (bridge, empty) = (&self.bridge, &self.empty);
        let commands = [(); STARTS].map(|()| bridge.command(&self.ours, &program, settings, empty));
        let tool = tool::by_id(&self.config.tool)?;
        let (folder, ours) = (self.folder.clone(), self.ours.clone());
        let (own, level) = (self.own.clone(), self.level);
        let (walls, hooks) = (self.walls(), self.hooks.clone());
        let around = self.around.clone();
        let (choice, models) = (choice.clone(), self.models(choice));
        let learn = allows::unknown(&self.own, &self.config.models);
        Ok(Box::pin(async move {
            let empty = Empty::new(own.all())?;
            let mut version = tool::version(tool, &program, &empty).await?;
            // All of it is made anew for each start, and nothing that the one before was told counts.
            for command in commands {
                let secret = secret_for_a_hook(&hooks);
                let today = May::today(level, &around, version);
                let may = today.0.narrowed(&choice);
                let follows = may.follows_its_shell(&around, version);
                let (apart, walls) = walls.today(may, &secret)?;
                let kept = std::fs::read_to_string(session_file(&own, today.0)).ok();
                let before = kept.as_deref().map(str::trim).filter(|id| !id.is_empty());
                let mut session = bridge::session(&folder, &ours, &own, walls, may, before)?;
                bridge::only(&choice, &mut session);
                session.models.clone_from(&models);
                session.learn.clone_from(&learn);
                let mut ai = Ai::start(command).await?;
                let opened = ai.open(&session).await?;
                let is = tool::version(tool, &program, &empty).await?;
                if is == version {
                    return Ok(Begun {
                        ai: Box::new(ai),
                        session: opened.id,
                        version,
                        today,
                        may,
                        model: opened.model,
                        models: opened.models,
                        effort: opened.effort,
                        efforts: opened.efforts,
                        follows,
                        apart,
                        secret,
                    });
                }
                ai.end().await;
                version = is;
            }
            bail!(
                "{} became another version each time it was started.",
                tool.name()
            )
        }))
    }
}

/// What a Builder read on the web stays out of the talk that somebody else can go on with.
fn session_file(own: &Own, may: May) -> PathBuf {
    let [careful, builder] = own.sessions();
    match may {
        May::Build => builder,
        May::LookOnly | May::WorkInItsFolder => careful,
    }
}

/// For whoever sits at the computer. Their terminal may be gone, and the AI still has to be ended.
fn tell(text: &str) {
    let _ = writeln!(std::io::stderr(), "{}", terminal_safe(text));
}

/// What somebody types here, line by line. Where nobody can, it ends at once.
fn typed() -> mpsc::Receiver<String> {
    let (line, typed) = mpsc::channel(1);
    std::thread::spawn(move || {
        for read in std::io::stdin().lines() {
            let Ok(read) = read else { return };
            if line.blocking_send(read).is_err() {
                return;
            }
        }
    });
    typed
}

impl Worker {
    async fn works(&mut self) -> Result<()> {
        let mut ends = Ends::new()?;
        loop {
            let event = tokio::select! {
                biased;
                // First: a tool that floods must not hold up a Stop.
                () = ends.asked() => Event::Ends,
                event = self.event() => event,
            };
            let goes_on = match event {
                Event::Heard(Some(Heard::Closed(why))) => Err(anyhow!(why)),
                Event::Heard(None) => Err(anyhow!("The way to YAPP is gone.")),
                Event::Heard(Some(heard)) => {
                    self.hears(heard).await;
                    Ok(true)
                }
                Event::Called(call) => {
                    self.is_called(call);
                    Ok(true)
                }
                Event::Typed(line) => {
                    self.is_answered(line);
                    Ok(true)
                }
                Event::Began(began) => {
                    self.began(began).await;
                    Ok(true)
                }
                Event::Told(told) => {
                    self.told(told).await;
                    Ok(true)
                }
                Event::Tick => {
                    self.tick().await;
                    Ok(true)
                }
                Event::Ends => Ok(false),
            };
            match goes_on {
                Ok(true) => {
                    self.shows();
                    self.says_it_stopped();
                }
                Ok(false) => {
                    self.closes().await;
                    return Ok(());
                }
                // No Stop could come through any more either.
                Err(why) => {
                    self.ends_the_ai().await;
                    // Or people would see it at work for another minute.
                    self.doings.ends();
                    let _ = timeout(LAST_POSTS, self.doings.settle()).await;
                    return Err(why);
                }
            }
        }
    }

    async fn event(&mut self) -> Event {
        let ai = async {
            match &mut self.at {
                At::Rest => std::future::pending().await,
                At::Starting(starting) => Event::Began(starting.await),
                At::Works(ai) => Event::Told(ai.next().await),
            }
        };
        tokio::select! {
            biased;
            heard = self.heard.recv() => Event::Heard(heard),
            _ = self.clock.tick() => Event::Tick,
            line = self.typed.recv(), if self.somebody => Event::Typed(line),
            Some(call) = self.desk.calls.recv() => Event::Called(call),
            event = ai => event,
        }
    }

    async fn hears(&mut self, heard: Heard) {
        if heard.brings_words() {
            self.last_heard = Instant::now();
        }
        match heard {
            Heard::Open(me, before) => {
                let its = before
                    .iter()
                    .filter(|message| message.author.id == me.agent);
                self.ours.extend(its.map(|message| message.id));
                self.me = Some(me);
                before.iter().for_each(|message| self.sees_a_plan(message));
                self.docs.were_left(&self.setup.own);
                self.tells_of_the_one_before();
            }
            Heard::Stop(stop) => self.hears_an_all_stop(&stop),
            Heard::Words(words) => {
                if let Err(why) = all_stop::is_on_here(&self.setup.own) {
                    tell(&format!("{why:#}"));
                }
                for message in &words {
                    self.word(message).await;
                }
            }
            Heard::Looked(id, looked) => self.has_looked(id, &looked),
            Heard::Posted(post, posted) => self.is_posted(post, posted.ok()),
            Heard::Page(..) | Heard::Wrote(..) => {
                if let Some(wanted) = self.docs.has_come(heard, &self.setup.secrets) {
                    self.asks_for_a_page(wanted);
                }
            }
            Heard::Closed(_) => {}
        }
    }

    /// The program before this one ended in the middle of a job.
    fn tells_of_the_one_before(&mut self) {
        let Some(job) = Job::left(&self.setup.own) else {
            return;
        };
        Job::forget(&self.setup.own);
        self.tabs.was_left(job.order);
        let ago = OffsetDateTime::now_utc() - job.began;
        let text = shown::cut_off(Duration::try_from(ago).unwrap_or_default());
        self.post(Some(job.order), job.message, text, Card::new(), None);
    }

    /// Something was said in the channel.
    async fn word(&mut self, message: &BotMessageDto) {
        let Some(me) = self.me.clone() else { return };
        self.sees_a_plan(message);
        let works = self.now.is_some() || !self.waiting.is_empty() || self.looks.is_some();
        let (ours, now) = (&self.ours, OffsetDateTime::now_utc());
        let is_ours = |id: MessageId| ours.contains(&id);
        let took = self.door.take(Came::new(message), &me, is_ours, works, now);
        let text = match took {
            Ok(Said::Stop(id)) => return self.stops(id),
            Ok(Said::Order(order)) => return self.order(order),
            Err(No::Word(Word::Stranger)) => {
                let lately = |at: Instant| at.elapsed() < TELLS_STRANGERS;
                if self.told_strangers.is_some_and(lately) {
                    return;
                }
                self.told_strangers = Some(Instant::now());
                shown::whose(&me.owner_name)
            }
            Err(No::Word(Word::PassedOn)) => shown::PASSED_ON.to_owned(),
            Err(No::Word(Word::Changed)) => shown::CHANGED.to_owned(),
            Err(No::Word(Word::Old)) => shown::OLD.to_owned(),
            Err(No::Unsigned) => shown::UNSIGNED.to_owned(),
            Err(No::Unkept) => shown::UNKEPT.to_owned(),
            Err(No::Again | No::Word(Word::Nothing | Word::Order)) => return,
        };
        self.says(message.id, text);
    }

    fn order(&mut self, mut order: Order) {
        match asks_about_it(order.text()) {
            Some(About::HowItIs) => {
                let text = self.how_it_is();
                return self.says(order.id(), text);
            }
            Some(About::TheWork) => {
                let now = self.now.as_ref().map(|now| now.steps.shown());
                let steps = now.unwrap_or_else(|| self.steps.clone());
                return self.says(order.id(), shown::the_work(&steps));
            }
            None => {}
        }
        let owner = self.owner();
        // One at a time, so it's clear which one went in.
        let goes_in = self.can_steer() && self.waiting.is_empty() && self.goes_in(&order);
        self.comes_behind(&mut order);
        if let (At::Works(ai), Some(now)) = (&mut self.at, &mut self.now)
            && goes_in
            && ai.steer(&bridge::frame(&owner, order.text())).is_ok()
        {
            // It counts as waiting until the tool says that it's in.
            now.given = Some(order.id());
            self.waiting.push_back(order);
            return;
        }
        if self.waiting.len() < MOST_WAITING {
            self.waiting.push_back(order);
        }
    }

    fn owner(&self) -> String {
        let me = self.me.as_ref();
        me.map_or_else(|| "your person".to_owned(), |me| me.owner_name.clone())
    }

    fn how_it_is(&self) -> String {
        let Some(now) = &self.now else {
            return shown::how_it_is(None, Duration::ZERO, Beside::default(), Duration::ZERO);
        };
        let (took, silent) = (now.began.elapsed(), now.seen.elapsed());
        let how = shown::how_it_is(Some(&now.job), took, self.beside(now), silent);
        self.docs.under(how)
    }

    fn beside(&self, now: &Now) -> Beside {
        Beside {
            helpers: now.helpers.len(),
            asks: now.question.is_some(),
            waiting: self.waiting.len(),
        }
    }

    /// Its owner says stop: nothing that waits is begun, and the AI is ended.
    fn stops(&mut self, id: MessageId) {
        let waited = !self.waiting.is_empty() || self.looks.is_some();
        self.drops_all(None);
        if self.now.is_none() {
            let text = match waited {
                true => shown::STOPPED_EARLY,
                false => shown::NOTHING_RUNS,
            };
            self.says(id, text.to_owned());
        }
    }

    /// All agents are stopped. It comes again and again until it's answered.
    fn hears_an_all_stop(&mut self, stop: &BotStopDto) {
        let by = (!stop.by_owner).then(|| stop.by.clone().unwrap_or_else(|| SOMEBODY.to_owned()));
        self.heard_it = true;
        let is_new = self.all_stop.replace(stop.id) != Some(stop.id);
        if is_new {
            tell(&shown::all_stopped(by.as_deref(), stop.lasts));
        }
        let goes_on = self.now.as_ref().is_some_and(|now| now.stops.is_none());
        if is_new || goes_on || !self.waiting.is_empty() || self.looks.is_some() {
            self.drops_all(by);
        }
        // Before anybody hears that it stopped. If it can't be kept, nobody does.
        self.answers_it = match all_stop::hears(&self.setup.own, stop) {
            Ok(()) => true,
            Err(why) => {
                tell(&format!("{why:#}"));
                false
            }
        };
    }

    /// That it heard, and once nothing runs and nothing waits, that it stopped.
    fn says_it_stopped(&mut self) {
        let heard = std::mem::take(&mut self.heard_it);
        let waits = !self.waiting.is_empty() || self.looks.is_some();
        let over = self.now.is_none() && matches!(self.at, At::Rest) && !waits;
        let answers = self.answers_it && (over || heard);
        if let Some(stop) = self.all_stop.filter(|_| answers) {
            let is_said = self.wishes.try_send(Wish::Stop(stop, over)).is_ok();
            self.answers_it = !(is_said && over);
        }
    }

    /// Nothing that waits is begun, and the AI is ended. `by` says who wants that, if not its owner.
    fn drops_all(&mut self, by: Option<String>) {
        self.waiting.clear();
        self.looks = None;
        self.looks_at = None;
        let owner = self.owner();
        self.docs.stops(by.as_ref().unwrap_or(&owner));
        let Some(now) = &mut self.now else { return };
        now.in_line.clear();
        if now.question.take().is_some() {
            self.ended_by_itself = true;
            tell(match by {
                Some(_) => shown::STOPPED_BY_OTHERS,
                None => shown::STOPPED_BEFORE,
            });
        }
        // Whoever stopped it first did.
        if now.stops.is_some() {
            return;
        }
        now.stopped_by = by;
        // At once if there's no turn to end.
        now.stops = Some(Instant::now());
        if let At::Works(ai) = &mut self.at
            && ai.cancel().is_ok()
        {
            now.stops = Some(Instant::now() + ENDS);
        }
    }

    /// Begin with the next that waits, once it's sure that it still stands there.
    fn takes_up(&mut self) {
        if self.now.is_some() || self.looks.is_some() || self.me.is_none() {
            return;
        }
        let Some(order) = self.waiting.pop_front() else {
            return;
        };
        let look = order.seq().map(|seq| Wish::Look(order.id(), seq));
        if look.is_some_and(|look| self.wishes.try_send(look).is_ok()) {
            self.looks = Some(order);
        }
    }

    fn has_looked(&mut self, id: MessageId, looked: &Result<Option<BotMessageDto>, String>) {
        if let Some(plan) = self.looks_at.take_if(|plan| plan.message == id) {
            return self.has_looked_at(&plan, looked);
        }
        let Some(order) = self.looks.take_if(|order| order.id() == id) else {
            return;
        };
        match looked {
            Ok(now) if order.is_still(now.as_ref()) => self.begins_or_looks(order),
            // Taken back.
            Ok(None) => {}
            Ok(Some(now)) if now.deleted => {}
            Ok(Some(_)) => self.says(id, shown::CHANGED.to_owned()),
            Err(why) => tell(&format!("An order couldn't be read once more: {why}")),
        }
    }

    /// Begin with `order`, which says yes to `plan` if there's one.
    fn begins(&mut self, order: Order, plan: Option<&Plan>) {
        // The one before may have been less than a Builder's.
        self.setup.guard.builds = self.setup.today.0 == May::Build;
        match self.setup.guard.begins() {
            Ok(Some(came)) => {
                tell(&came);
                self.keeps_gits();
            }
            Ok(None) => {}
            Err((why, told)) => {
                tell(&why);
                let why = match told {
                    TOO_LONG => shown::FOLDER_TOO_BIG,
                    _ => "something turned up in my folder that could steer the tools there.",
                };
                return self.says(order.id(), shown::cant_go_on(why));
            }
        }
        // First of all: nothing of this order may be done by what it was before.
        match level::for_an_order(&self.setup.own, order.by()) {
            Ok(level) => {
                if level != std::mem::replace(&mut self.setup.level, level) {
                    let becomes = level::becomes_careful(&self.setup.name);
                    tell(&becomes);
                    self.says(order.id(), becomes);
                }
            }
            Err(why) => {
                tell(&format!("{why:#}"));
                return self.says(order.id(), shown::cant_go_on(shown::WONT_START));
            }
        }
        self.narrows_for(&order);
        // Where only words come of it, there's no job to show.
        let looked = match order.choice().only_looks() {
            true => None,
            false => Some(self.tabs.begins(order.id())),
        };
        let looked = async move {
            if let Some(looked) = looked {
                looked.await;
            }
        };
        match self.setup.start(order.choice()) {
            // It gets its order only then.
            Ok(starting) => {
                let both = async move { tokio::join!(looked, starting).1 };
                self.at = At::Starting(Box::pin(both));
                self.setup.guard.works();
            }
            Err(why) => {
                tell(&format!("{why:#}"));
                return self.says(order.id(), shown::cant_go_on(shown::WONT_START));
            }
        }
        self.doings.begins(order.id());
        let now = Instant::now();
        let job = Job::new(order.id(), OffsetDateTime::now_utc());
        let owner = self.owner();
        self.now = Some(Now {
            prompt: match plan {
                Some(plan) => bridge::frames_a_plan(&owner, order.text(), plan.text()),
                None => bridge::frame(&owner, order.text()),
            },
            is_a_plan: false,
            board: Board::new(order.id(), false),
            job,
            order,
            began: now,
            seen: now,
            typed: None,
            steps: Steps::default(),
            at_work: AtWork::default(),
            helpers: HashSet::new(),
            question: None,
            in_line: VecDeque::new(),
            given: None,
            commands: VecDeque::new(),
            has_moved: false,
            shows: InAnswer::default(),
            last_words: String::new(),
            changes: 0,
            said_shut: false,
            no: None,
            stops: None,
            stopped_by: None,
            is_cut_off: false,
            only_answered: false,
        });
        self.keeps_the_job();
    }

    async fn began(&mut self, began: Result<Begun>) {
        self.at = At::Rest;
        if self.now.is_none() {
            return;
        }
        let mut isnt_as_chosen = None;
        let begun = began.and_then(|mut begun| {
            isnt_as_chosen = self.takes_its_walls(&begun);
            self.keeps_the_talk(&begun.session);
            let now = self.now.as_ref().context("There's no order")?;
            begun.ai.prompt(&now.prompt)?;
            Ok(begun.ai)
        });
        if let Some((order, said)) = isnt_as_chosen {
            self.says(order, said);
        }
        self.keeps_the_job();
        match begun {
            Ok(ai) => {
                if let Some(now) = &mut self.now {
                    now.seen = Instant::now();
                }
                self.at = At::Works(ai);
            }
            Err(why) => {
                tell(&format!("{why:#}"));
                let why = shown::cant_go_on(shown::WONT_START);
                self.ends(Some(Why::Instead(why))).await;
            }
        }
    }

    async fn told(&mut self, told: Result<Tells>) {
        let secrets = &self.setup.secrets;
        let Some(now) = &mut self.now else { return };
        now.seen = Instant::now();
        if let Ok(told) = &told {
            now.at_work.hears(told, now.seen);
        }
        match told {
            Err(why) => {
                tell(&format!("{why:#}"));
                now.is_cut_off = true;
                let why = shown::cant_go_on(shown::DIED);
                self.ends(Some(Why::Instead(why))).await;
            }
            Ok(Tells::Ended(end)) => self.turn_ended(end).await,
            // A Stop holds whatever else it tells.
            Ok(_) if now.stops.is_some() => {}
            Ok(Tells::Plan(tasks)) => {
                let how = |how| match how {
                    TaskHow::Done => How::Past,
                    TaskHow::Now => How::Now,
                    TaskHow::Open => How::Open,
                };
                let tasks = tasks
                    .iter()
                    .map(|task| (task.title.as_str(), how(task.how)));
                now.job.plans(tasks, secrets);
                self.shows_its_steps();
            }
            Ok(Tells::Step(step)) => {
                let tool = match step.kind {
                    Some(Kind::Read) => "Read",
                    Some(Kind::Edit) => "Edit",
                    Some(Kind::Run) => "Bash",
                    Some(Kind::Other) | None => "",
                };
                now.steps.begins(&step.id, tool);
                let file = step.file.as_deref();
                // What lies elsewhere isn't named: that alone could tell something.
                let file = file.filter(|file| folder::holds(&self.setup.folder, file.as_ref()));
                if let Some(file) = file {
                    now.steps.is_about(&step.id, file, secrets);
                }
                match step.how {
                    Some(acp::How::Done) => now.steps.ended(&step.id, true),
                    Some(acp::How::Failed) => {
                        if step.refused {
                            now.steps.is_no_look(&step.id);
                        }
                        now.steps.failed(&step.id);
                    }
                    Some(acp::How::Open) | None => {}
                }
                now.last_words.clear();
            }
            Ok(Tells::Said(text)) => {
                if now.last_words.len() < LAST_WORDS {
                    now.last_words.push_str(&text);
                }
            }
            Ok(Tells::Helper(id, works)) => {
                match works {
                    true => now.helpers.insert(id),
                    false => now.helpers.remove(&id),
                };
            }
            Ok(Tells::Mode(mode)) if mode == MODE => {}
            Ok(Tells::Mode(_)) => {
                tell("The AI tool went into another mode, so it was ended.");
                self.ends(Some(Why::Unsafe(shown::LEFT_ITS_WALLS))).await;
            }
            Ok(Tells::Asks(question)) => self.is_asked(question),
            Ok(Tells::Withdrawn(id)) => {
                let withdrawn = now.question.take_if(|open| open.what.is_step(&id));
                now.in_line.retain(|question| question.id != id);
                if withdrawn.is_some() {
                    self.ended_by_itself = true;
                    tell(shown::GIVEN_UP);
                }
            }
            // If it didn't get in, it has its own turn later.
            Ok(Tells::Steered(is_in)) => {
                let given = now.given.take().filter(|_| is_in);
                self.waiting.retain(|order| Some(order.id()) != given);
            }
            Ok(Tells::Thinks | Tells::Own { .. }) => {}
        }
    }

    /// May it do this? A Builder can ask about more than a command.
    fn is_asked(&mut self, question: Question) {
        if self.setup.may == May::Build {
            return self.a_builder_asks(question);
        }
        let (At::Works(ai), Some(now)) = (&mut self.at, &mut self.now) else {
            return;
        };
        // Shown as one in the sandbox, so it can't be one that leaves it.
        let wants = tool::by_id(&self.setup.config.tool);
        let wants = wants.map(|tool| tool.wants(&question.tool, &question.with));
        let leaves = match wants {
            Ok(Wants::Command { outside, .. }) => outside,
            // It has a name and doesn't read right.
            _ => !question.tool.is_empty(),
        };
        let may_run = self.setup.may.tools().contains(&"Bash") && now.stops.is_none();
        let may_run = may_run && !leaves;
        let command = question
            .command
            .filter(|_| question.kind == Kind::Run && may_run);
        let Some(command) = command else {
            now.steps.is_no_look(&question.step);
            let _ = ai.may(&question.id, false);
            return;
        };
        let does = now.knows(&question.step, &command, &self.setup);
        // Claude Code has a list of commands that it asks nothing about, and none of what's put
        // together from them. Here it is, and it stays in the sandbox like those.
        if does == Does::OnlyLooks {
            let _ = ai.may(&question.id, true);
            return;
        }
        now.steps.is_no_look(&question.step);
        // The AI can't be told why, but it knows that there's one question at a time.
        if !self.somebody || now.question.is_some() {
            let _ = ai.may(&question.id, false);
            self.may_ask(shown::NO_ANSWER);
            return;
        }
        let Some(command) = Marked::new(&command) else {
            // Our hook has told the AI already, so it only comes here if that gave way.
            let _ = ai.may(&question.id, false);
            now.no.get_or_insert(shown::TOO_LONG_TO_ASK);
            return;
        };
        let what_for = question.what_for.as_deref();
        let (here, behind) =
            shown::asks_here(&self.setup.name, &does, what_for, &command, shown::REACHES);
        let there = shown::asks(&self.owner());
        self.opens(Waits::Step(question.id), &here, there, behind, None);
    }

    fn a_builder_asks(&mut self, question: Question) {
        let (At::Works(ai), Some(now)) = (&mut self.at, &mut self.now) else {
            return;
        };
        if now.stops.is_some() {
            let _ = ai.may(&question.id, false);
            return;
        }
        // It's looked at when its turn comes: what was so before may not be by then.
        if now.question.is_some() && now.in_line.len() < builds::IN_LINE {
            return now.in_line.push_back(question);
        }
        let becomes = match now.question {
            None => builds::becomes(&question, now, &self.setup),
            Some(_) => Becomes::No(Some(asks::NO_ANSWER)),
        };
        if !matches!(becomes, Becomes::Yes) {
            now.steps.is_no_look(&question.step);
        }
        match becomes {
            Becomes::Yes => drop(ai.may(&question.id, true)),
            Becomes::No(why) => {
                let _ = ai.may(&question.id, false);
                if let Some(why) = why {
                    now.no.get_or_insert(why);
                }
            }
            Becomes::Asks { .. } if !self.somebody => {
                let _ = ai.may(&question.id, false);
                self.may_ask(asks::NO_ANSWER);
            }
            Becomes::Asks {
                here,
                behind,
                is_command,
                goes_by,
            } => {
                let what = match is_command {
                    true => Waits::Step(question.id),
                    false => Waits::Else(question.id),
                };
                let there = asks::there(&self.owner());
                self.opens(what, &here, there, behind, goes_by);
            }
        }
    }

    /// The next of those that stand in line, once nothing else is asked.
    fn asks_the_next(&mut self) {
        while let Some(now) = &mut self.now
            && now.question.is_none()
            && let Some(next) = now.in_line.pop_front()
        {
            self.a_builder_asks(next);
        }
    }

    /// Ask its person about `what`: the words `here`, at the computer, and those `there`, in the
    /// channel. It can be answered in a moment. What's `behind` them is shown if they ask for it.
    fn opens(
        &mut self,
        what: Waits,
        here: &str,
        there: String,
        behind: Option<String>,
        goes_by: Option<GoesBy>,
    ) {
        let waits = self.setup.may == May::Build;
        let Some(now) = &mut self.now else { return };
        self.questions += 1;
        let numbered = self.ended_by_itself || goes_by.is_some();
        let number = numbered.then_some(self.questions);
        let first = match self.ended_by_itself {
            true => shown::A_NEW_ONE,
            false => "",
        };
        tell(&format!("{first}{here}"));
        let begins = Instant::now();
        now.question = Some(Open {
            what,
            until: (!waits).then(|| begins + ASKS_FOR),
            shut_until: Some(begins + SHUT_FOR),
            number,
            behind,
            goes_by,
        });
        let answers = now.order.id();
        // Each one, however soon: its person is waited for, and only a new message tells them.
        self.says(answers, there);
    }

    /// From now on the question that waits can be answered. What was typed before counts for none.
    fn takes_answers(&mut self) {
        let open = self.now.as_mut().and_then(|now| now.question.as_mut());
        let over = |open: &&mut Open| open.shut_until.is_some_and(|until| until <= Instant::now());
        let Some(open) = open.filter(over) else {
            return;
        };
        setup::forget_what_was_typed();
        while self.typed.try_recv().is_ok() {}
        open.shut_until = None;
        tell(&open.prompt());
    }

    /// Whether its person can be asked something now: one question at a time. Where nobody is there
    /// it's a no, which the channel reads as `no`.
    fn may_ask(&mut self, no: &'static str) -> bool {
        let Some(now) = &mut self.now else {
            return false;
        };
        if !self.somebody {
            now.no.get_or_insert(no);
            now.job.is_refused();
        }
        self.somebody && now.question.is_none()
    }

    /// Somebody typed `line` here, or nobody can any more.
    fn is_answered(&mut self, line: Option<String>) {
        self.somebody = line.is_some();
        let open = self.now.as_ref().and_then(|now| now.question.as_ref());
        let (Some(line), Some(open)) = (line, open) else {
            return self.answers(false, self.somebody);
        };
        if open.shut_until.is_some() {
            return;
        }
        if let Some(behind) = open.behind.as_ref().filter(|_| shown::wants_to_see(&line)) {
            tell(&format!("\n{behind}\n"));
            return tell(&open.prompt());
        }
        match shown::is_a_yes(&line, open.number) {
            Some(yes) => self.answers(yes, true),
            None => tell(&open.prompt()),
        }
    }

    /// After a no the job isn't told as done. It's one that somebody `answered`, or not.
    fn answers(&mut self, yes: bool, answered: bool) {
        let now = self.now.as_mut();
        let open = now.and_then(|now| {
            let open = now.question.take()?;
            if open.what.is_given_up() {
                now.no.get_or_insert(open.what.no(false));
                now.job.is_refused();
                self.ended_by_itself = true;
                tell(shown::GIVEN_UP);
                return None;
            }
            // For a command outside: git may have another folder by now, too, and it can start git.
            let goes_by = open.goes_by.as_ref().filter(|_| yes);
            let shut = goes_by.and_then(|_| self.setup.guard.new_git());
            if let Some((why, _)) = &shut {
                tell(why);
            }
            let is_so = shut.is_none() && goes_by.is_none_or(GoesBy::is_still_so);
            if yes && !is_so {
                now.no.get_or_insert(asks::NOT_THE_SAME);
                now.job.is_refused();
                tell(asks::CHANGED_MEANWHILE);
            } else if !yes {
                now.no.get_or_insert(open.what.no(answered));
                now.job.is_refused();
            }
            Some((open, yes && is_so))
        });
        let (Some((open, yes)), At::Works(ai)) = (open, &mut self.at) else {
            return;
        };
        self.ended_by_itself = !answered;
        match open.what {
            // If it doesn't listen any more, that shows by itself.
            Waits::Step(id) | Waits::Else(id) => drop(ai.may(&id, yes)),
            Waits::Page(call, page) => self.may_make(call, page, yes),
        }
        tell(if yes { "Yes, this once." } else { "No." });
        self.asks_the_next();
    }

    async fn turn_ended(&mut self, end: End) {
        let Some(now) = &mut self.now else { return };
        now.is_cut_off = matches!(end, End::Cancelled | End::Failed);
        let last = || Theirs::text(&now.last_words, LAST_WORDS_SHOWN, &self.setup.secrets);
        now.only_answered = end == End::Done && now.job.promise.is_none() && last().is_some();
        let said = match (end, &now.job.result) {
            _ if now.stops.is_some() => return self.ends(None).await,
            // Its result is all that's said.
            (_, Some(_)) => return self.ends(None).await,
            (End::Done, None) if now.order.choice().is_a_plan() => {
                let (said, is_a_plan) = planned::said(&now.last_words, &self.setup.secrets);
                now.is_a_plan = is_a_plan;
                said
            }
            (End::Done, None) => match (last(), &now.job.promise) {
                // A short answer is simply that.
                (Some(answer), None) => answer.as_str().to_owned(),
                (last, _) => shown::no_result(last.as_ref()),
            },
            (End::TooLong, None) => shown::cant_go_on(shown::TOO_LONG),
            (End::Refused, None) => shown::cant_go_on(shown::REFUSED),
            (End::Cancelled | End::Failed, None) => shown::cant_go_on(shown::DIED),
        };
        self.ends(Some(match end {
            End::Done => Why::Itself(said),
            _ => Why::Instead(said),
        }))
        .await;
    }

    /// The job is over: its message says how it ended, and a new one has its result, or `why` there's
    /// none. What the AI put under its answer stands under its own words only. The AI ends too, with
    /// what it left running.
    async fn ends(&mut self, why: Option<Why>) {
        self.ends_the_ai().await;
        self.looks_what_stays();
        self.docs.calls_off();
        let Some(mut now) = self.now.take() else {
            return;
        };
        self.ended_by_itself |= now.question.is_some();
        let (took, tab) = (now.began.elapsed(), self.tabs.title());
        if let (Some(Why::Unsafe(why)), Some(_)) = (&why, &now.job.result) {
            now.no = Some(why);
        }
        self.docs.hears_a_no(now.no);
        let ended = now.how_it_ended();
        let result = match &now.job.result {
            // Whoever said stop needn't hear why.
            _ if ended == Ended::Stopped => None,
            Some(outcome) => {
                let result = shown::result(&now.job, outcome, &self.setup.name, now.no);
                let result = match outcome.is_cut && self.docs.has_the_result() {
                    true => format!("{result}\n{}", shown::ON_THE_PAGE),
                    false => result,
                };
                Some((result, now.shows.into_card()))
            }
            None => why.map(|why| match why {
                Why::Itself(said) => (said, now.shows.into_card()),
                why => (shown::why(why), Card::new()),
            }),
        };
        self.tabs
            .ends(&now.job, &self.docs.results, ended, now.no, took);
        self.doings.ends();
        now.steps.all_over();
        self.steps = now.steps.shown();
        let no = now.no.filter(|_| now.job.result.is_none());
        let how = match &now.stopped_by {
            Some(by) if ended == Ended::Stopped => shown::stopped_by(by, took),
            _ => shown::over(ended, took, no),
        };
        let how = match tab {
            Some(title) => shown::stays_on_the_tab(&how, &title),
            None => how,
        };
        let order = now.order.id();
        let text = self.docs.ends(order, ended, how, now.job.result.is_some());
        match self.docs.waits_for_its_page(order) {
            true => now.board.says(text),
            false => now.board.ends(text),
        }
        match result {
            // One that nobody saw begin needs no word that it's over.
            Some((result, card)) => {
                if now.is_a_plan {
                    self.sends_a_plan(&now.order, &result);
                }
                self.post(Some(now.order.id()), None, result, card, None);
                if now.board.was_shown() {
                    self.boards.push(now.board);
                }
            }
            None => self.boards.push(now.board),
        }
        // The tool never said whether that got in. It could be done by now, so it isn't begun again.
        let waited = self.waiting.len();
        self.waiting.retain(|order| Some(order.id()) != now.given);
        if let Some(given) = now.given.filter(|_| self.waiting.len() < waited) {
            self.says(given, shown::MAYBE_DONE.to_owned());
        }
        Job::forget(&self.setup.own);
    }

    async fn ends_the_ai(&mut self) {
        if let At::Works(ai) = std::mem::replace(&mut self.at, At::Rest) {
            ai.end().await;
        }
    }

    /// One of our tools, called by the AI or by its tool's hook.
    fn is_called(&mut self, call: Call) {
        if call.tool == HOOK {
            self.hears_of_a_command(&call.with);
            if self.is_after_a_command(&call.with) {
                self.looks_what_came();
            }
            if call.with["event"] == FILE {
                self.setup.guard.looks_what_they_name(&call.with);
            }
            let verdict = self.may_step(&call.with);
            self.is_refused(&call.with, &verdict);
            return call.say(Ok(verdict.answer().to_string()));
        }
        let only_words = self.only_words(&call.tool);
        let secrets = &self.setup.secrets;
        let Some(now) = self.now.as_mut().filter(|now| now.stops.is_none()) else {
            return call.say(Err("Your person stopped this. Do nothing more.".to_owned()));
        };
        now.seen = Instant::now();
        if let Some(why) = only_words {
            return call.say(Err(why));
        }
        let answers = now.order.id();
        self.tabs.hears_why(&call.with);
        let mut hears = vec![shown::SEEN.to_owned()];
        let said = match call.tool.as_str() {
            BEGIN => now.job.begins(&call.with, secrets).map(|changed| {
                let tells = changed && now.changes < CHANGES;
                now.changes += u8::from(tells);
                tells.then(|| shown::changed(&now.job))
            }),
            NOW => {
                let helped = !now.helpers.is_empty();
                let told = now.job.is_at(&call.with, helped, secrets);
                told.map(|told| {
                    hears.extend(told);
                    None
                })
            }
            ADD_TO_ANSWER => {
                let added = match &self.me {
                    Some(me) if me.shows_charts => now.shows.add(&call.with, secrets),
                    _ => Err(TOO_OLD.to_owned()),
                };
                return call.say(added.map(|()| KEPT.to_owned()));
            }
            READY => now.job.is_ready(&call.with, secrets).map(|()| {
                let lately = |at: Instant| at.elapsed() < READY_EVERY;
                let ready = now.job.ready.as_ref();
                let ready = ready.filter(|_| !self.said_ready.is_some_and(lately))?;
                self.said_ready = Some(Instant::now());
                Some(shown::ready(ready))
            }),
            FINISH if self.docs.is_finished() => Err(TWICE.to_owned()),
            FINISH => now.job.finishes(&call.with, secrets).map(|()| None),
            SHOW => return self.adds(call),
            tool if PAGES.contains(&tool) => return self.wants_a_page(call),
            _ => Err("No such tool".to_owned()),
        };
        let told = said.map(|new| {
            if let Some(new) = new {
                self.says(answers, new);
            }
        });
        self.keeps_the_job();
        let told = told.and_then(|()| match call.tool.as_str() {
            BEGIN => self.begins_a_page(),
            _ => {
                self.shows_its_steps();
                Ok(())
            }
        });
        match told {
            Ok(()) if call.tool == FINISH => self.finishes(call),
            told => call.say(told.map(|()| hears.join(" "))),
        }
    }

    /// The hook's question about a step, or its word of something. Nothing runs without a job.
    fn may_step(&self, asked: &Value) -> Verdict {
        let guard = &self.setup.guard;
        let event = asked["event"].as_str().unwrap_or_default();
        let stopped = self.now.as_ref().is_none_or(|now| now.stops.is_some());
        if stopped && [COMMAND, FILE, "PreToolUse"].contains(&event) {
            return Verdict::No("Your person stopped this. Do nothing more.".to_owned());
        }
        // First: the walls of this order have no room for either, whatever our guard would say.
        let changes = event == COMMAND || event == FILE && asked["tool"] != "Read";
        if changes && self.setup.may == May::LookOnly {
            return Verdict::No(self.why_only_looks().to_owned());
        }
        if event == COMMAND {
            let said = |name: &str| asked[name].as_str().unwrap_or_default();
            let command = said("command");
            // One that nobody is asked about needn't be shown.
            let does = |now: &Now| now.knows(said("id"), command, &self.setup);
            let only_looks = self.now.as_ref().map(does) == Some(Does::OnlyLooks);
            let too_long = Marked::new(command).is_none() && !only_looks;
            // Most of a Builder's run in the sandbox without a question, however long they are.
            let is_shown = |verdict: &Verdict| !guard.builds || *verdict == Verdict::Ask;
            return match guard.look_at_command(asked, false) {
                verdict @ (Verdict::GoesOn | Verdict::Ask) if too_long && is_shown(&verdict) => {
                    Verdict::No(SPLIT_IT.to_owned())
                }
                verdict => verdict,
            };
        }
        if event == FILE {
            return match guard.is_the_hook(asked) {
                true => guard.look_at_file(asked, false),
                false => Verdict::NotTheHook,
            };
        }
        // The others only tell of something.
        if event != "PreToolUse" {
            return Verdict::GoesOn;
        }
        let tool = asked["tool"].as_str().unwrap_or_default();
        let kept_from = TOOLS.contains(&tool) && !self.setup.may.tools().contains(&tool);
        if kept_from {
            return Verdict::No(self.why_only_looks().to_owned());
        }
        guard.look(asked)
    }

    /// Keep a command that our hook tells of, and where the shell is for it.
    fn hears_of_a_command(&mut self, asked: &Value) {
        let is_ours = self.setup.guard.is_the_hook(asked);
        let Some(now) = self.now.as_mut().filter(|_| is_ours) else {
            return;
        };
        if asked["event"] == "PostToolBatch" && self.setup.follows {
            now.has_moved = false;
        }
        if asked["event"] != COMMAND {
            return;
        }
        let said = |name: &str| asked[name].as_str().unwrap_or_default().to_owned();
        let (at, command) = (PathBuf::from(said("cwd")), said("command"));
        // One that isn't whole would count from where we are.
        let at = at.is_absolute().then(|| at.canonicalize().ok()).flatten();
        let at = at.filter(|at| at.starts_with(&self.setup.folder));
        now.has_moved |= self.setup.may_move(&command, at.as_deref());
        if now.commands.len() >= HEARD {
            now.commands.pop_front();
        }
        now.commands.push_back(ToldOf {
            step: said("id"),
            command,
            outside: is_set(&asked["outside"], OUTSIDE),
            at,
        });
    }

    /// What people hear of a step that our guard refused. If each one is from now on, the AI can't
    /// say why, so we do, once in a job.
    fn is_refused(&mut self, asked: &Value, verdict: &Verdict) {
        // The AI can call this tool as well, with any number for a step.
        let refused = matches!(verdict, Verdict::No(_) | Verdict::Shut(..));
        let refused = refused && self.setup.guard.is_the_hook(asked);
        let Some(now) = self.now.as_mut().filter(|_| refused) else {
            return;
        };
        if *verdict == Verdict::No(SPLIT_IT.to_owned()) {
            now.no.get_or_insert(shown::TOO_LONG_TO_ASK);
        }
        now.steps
            .is_no_look(asked["id"].as_str().unwrap_or_default());
        if let Verdict::Shut(why, told) = verdict {
            self.is_shut(why, told);
        }
    }

    /// Nothing goes on, and `why`. The channel hears what's `told`, once in a job.
    fn is_shut(&mut self, why: &str, told: &str) {
        let now = self.now.as_mut().filter(|now| !now.said_shut);
        let Some(now) = now else { return };
        now.said_shut = true;
        tell(why);
        // It's about safety, so it goes before a no that was said earlier.
        now.no = Some(shown::REFUSED_ALL);
        let answers = now.order.id();
        self.says(answers, shown::refuses_all(told));
    }

    /// Whether the hook says with `asked` that a command that it told of is over.
    fn is_after_a_command(&self, asked: &Value) -> bool {
        let over = ["PostToolUse", "PostToolUseFailure"].map(|event| asked["event"] == event);
        let commands = self.now.iter().flat_map(|now| &now.commands);
        self.setup.guard.is_the_hook(asked)
            && over.contains(&true)
            && commands.into_iter().any(|heard| asked["id"] == *heard.step)
    }

    /// What a command left that could start a program for its person. After the last one no step comes
    /// that would look.
    fn looks_what_came(&mut self) {
        if let Some((why, told)) = self.setup.guard.after_a_command() {
            self.is_shut(&why, told);
        }
    }

    /// The same once the job is over. What can only steer other tools stops nothing: it's told, each once,
    /// and by name only at its computer.
    fn looks_what_stays(&mut self) {
        let Some(answers) = self.now.as_ref().map(|now| now.order.id()) else {
            return;
        };
        let (shut, came) = self.setup.guard.ends();
        if let Some((why, told)) = shut {
            self.is_shut(&why, told);
        }
        if !came.is_empty() {
            tell(&folder::came_along(&came, &self.setup.folder));
            self.says(answers, shown::CAME_ALONG.to_owned());
            self.keeps_gits();
        }
    }

    /// For the next start: what's known by now.
    fn keeps_gits(&self) {
        let own = &self.setup.own;
        let kept = serde_json::to_string(&self.setup.guard.gits);
        let kept = kept.map_err(anyhow::Error::from);
        let kept = kept.and_then(|kept| own.put(&own.gits(), &kept, own::Kind::Kept));
        if let Err(why) = kept {
            tell(&format!("{why:#}"));
        }
    }

    async fn tick(&mut self) {
        let now = Instant::now();
        let without = self.setup.config.pause_without_server;
        let without = Duration::from_mins(without.into());
        if let Some(job) = &self.now {
            if job.stops.is_some_and(|by| by <= now) {
                return self.ends(None).await;
            }
            if self.last_heard.elapsed() >= without {
                let paused = shown::paused(without);
                tell(&paused);
                return self.ends(Some(Why::Instead(paused))).await;
            }
            let is_over = |open: &Open| {
                open.until.is_some_and(|until| until <= now) || open.what.is_given_up()
            };
            if job.question.as_ref().is_some_and(is_over) {
                self.answers(false, false);
            }
        }
        if self.setup.may == May::Build
            && let At::Works(ai) = &mut self.at
        {
            ai.looks_after();
        }
        self.asks_the_next();
        self.takes_answers();
        self.takes_up();
    }

    /// Bring what people see up to now.
    fn shows(&mut self) {
        // First: one whose page is written to its end is forgotten then.
        for (order, text) in self.docs.came_late() {
            if let Some(board) = self.boards.iter_mut().find(|b| b.answers == order) {
                board.ends(text);
            }
        }
        self.writes();
        let instant = Instant::now();
        let beside = self.now.as_ref().map(|now| self.beside(now));
        let mut shows = Vec::new();
        if let (Some(now), Some(beside)) = (&mut self.now, beside) {
            if now.stops.is_none() {
                let word = now.at_work.word(beside.asks, beside.helpers, instant);
                self.doings.says(word);
            }
            let took = now.began.elapsed();
            let said = now.job.promise.is_some() || beside.asks || took >= QUICK;
            if said && now.stops.is_none() {
                self.tabs.says(&now.job, &self.docs.results, beside.asks);
                let text = match self.tabs.title() {
                    Some(tab) => shown::on_a_tab(&now.job, took, beside, &tab),
                    None => shown::work(&now.job, took, beside),
                };
                now.board.says(self.docs.under(text));
            }
            let lately = |at: Instant| at.elapsed() < TYPES_EVERY;
            if !now.board.was_shown() && !now.typed.is_some_and(lately) {
                now.typed = Some(instant);
                let _ = self.wishes.try_send(Wish::Typing);
            }
            shows.extend(now.board.next(instant));
        }
        for board in &mut self.boards {
            shows.extend(board.next(instant));
        }
        self.boards.retain(|board| !board.is_over());
        for show in shows {
            self.post(
                Some(show.answers),
                show.at,
                show.text,
                Card::new(),
                Some(show.answers),
            );
        }
    }

    /// A new message, in answer to `answers`: a change of an old one tells nobody.
    fn says(&mut self, answers: MessageId, text: String) {
        self.post(Some(answers), None, text, Card::new(), None);
    }

    fn post(
        &mut self,
        answers: Option<MessageId>,
        changes: Option<MessageId>,
        text: String,
        card: Card,
        board: Option<MessageId>,
    ) {
        self.number += 1;
        let id = self.number;
        let post = Post {
            id,
            answers,
            changes,
            text,
            card,
        };
        self.posts.insert(id, board);
        if self.wishes.try_send(Wish::Post(post)).is_err() {
            self.is_posted(id, None);
        }
    }

    fn is_posted(&mut self, post: u64, message: Option<MessageId>) {
        self.ours.extend(message);
        if let Err(why) = self.plans.was_posted(post, message) {
            tell(&format!("{why:#}"));
        }
        let Some(board) = self.posts.remove(&post) else {
            return;
        };
        let Some(answers) = board else {
            if message.is_none() {
                tell("A message didn't get to YAPP.");
            }
            return;
        };
        if let Some(now) = &mut self.now
            && now.order.id() == answers
        {
            now.board.came(message);
            now.job.message = message.or(now.job.message);
            self.keeps_the_job();
        } else if let Some(board) = self.boards.iter_mut().find(|b| b.answers == answers) {
            board.came(message);
        }
    }

    /// For the program after this one, if this is cut off.
    fn keeps_the_job(&self) {
        let kept = self.now.as_ref().map(|now| now.job.keep(&self.setup.own));
        if let Some(Err(why)) = kept {
            tell(&format!("{why:#}"));
        }
    }

    /// Its person ends the program: the AI ends, and the channel hears why it's silent.
    async fn closes(&mut self) {
        if let Some(now) = &mut self.now {
            now.is_cut_off = true;
            self.ends(Some(Why::Instead(shown::CLOSED.to_owned())))
                .await;
        }
        self.shows();
        let last = async {
            while (!self.posts.is_empty() || self.docs.writes_still())
                && let Some(heard) = self.heard.recv().await
            {
                match heard {
                    Heard::Posted(post, posted) => self.is_posted(post, posted.ok()),
                    // Nobody is asked any more.
                    Heard::Page(..) | Heard::Wrote(..) => {
                        drop(self.docs.has_come(heard, &self.setup.secrets));
                    }
                    _ => continue,
                }
                self.shows();
            }
        };
        let _ = timeout(LAST_POSTS, last).await;
        let both = async { tokio::join!(self.tabs.settle(), self.doings.settle()) };
        let _ = timeout(LAST_POSTS, both).await;
    }
}

/// What the owner asks of the program, and the AI needn't hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    HowItIs,
    TheWork,
}

/// Whether `text` is one of these and nothing else, but for names. Anything more is an order.
fn asks_about_it(text: &str) -> Option<About> {
    const HOW: [&str; 11] = [
        "how are we doing",
        "how are you doing",
        "how is it going",
        "hows it going",
        "how far are you",
        "how far are we",
        "how long",
        "how long will it take",
        "are you done",
        "are we there yet",
        "status",
    ];
    let words = text
        .split_whitespace()
        .filter(|word| !word.starts_with('@'));
    let words: Vec<String> = words
        .map(|word| {
            let word: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
            word.to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let said = words.join(" ");
    match said.as_str() {
        "show the work" | "show me the work" => Some(About::TheWork),
        said if HOW.contains(&said) => Some(About::HowItIs),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_these_words_are_for_the_program() {
        for (text, about) in [
            ("@atlas how are we doing?", Some(About::HowItIs)),
            ("How's it going, @atlas-bot?", Some(About::HowItIs)),
            ("@atlas Status!", Some(About::HowItIs)),
            ("@atlas show the work", Some(About::TheWork)),
            ("@atlas how are we doing with the budget?", None),
            ("@atlas show the work to Iris", None),
            ("@atlas", None),
        ] {
            assert_eq!(asks_about_it(text), about, "{text}");
        }
    }
}
