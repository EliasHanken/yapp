//! The box as the app meets it: the real program with real games, nice ones and others. Every
//! program started here is stopped after a while whatever happens.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use wasm_encoder::{
    BlockType, CodeSection, EntityType, ExportKind, ExportSection, Function, FunctionSection,
    ImportSection, Instruction, MemorySection, MemoryType, Module, TypeSection, ValType,
};
use wit_component::{ComponentEncoder, StringEncoding};
use yapp_box_game::link::{
    Ask, Draw, End, Happened, MAX_TELL, Open, Picture, Table, Tell, VERSION, length, packed,
};
use yapp_box_game::package::Package;
use yapp_box_game::picture::{Canvas, Item};
use yapp_box_game::pieces::{Game, RULES};
use yapp_client_core::play_box::{BoxNews, Playing};

/// Longer than everything the box allows. Then the test's own watch ends it.
const TOO_LONG: Duration = Duration::from_secs(20);

struct Hostile {
    rules: Vec<u8>,
    screen: Vec<u8>,
}

static HOSTILE: LazyLock<Hostile> = LazyLock::new(|| {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hostile");
    let half = |feature| yapp_play_pack::half(&folder, feature).unwrap();
    Hostile {
        rules: half("rules"),
        screen: half("screen"),
    }
});

static PONG: LazyLock<Game> = LazyLock::new(|| {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/pong");
    let file = yapp_play_pack::pack(&folder).unwrap();
    Game::read(&Package::read(file, &RULES).unwrap()).unwrap()
});

struct Box {
    program: Child,
    to: Option<ChildStdin>,
    from: ChildStdout,
}

impl Box {
    fn start() -> Box {
        let mut program = Command::new(env!("CARGO_BIN_EXE_yapp-play"))
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, from) = (program.stdin.take(), program.stdout.take().unwrap());
        let mut started = Box { program, to, from };
        let ready = started.hear();
        assert_eq!(ready, Some(Tell::Ready { version: VERSION }));
        started
    }

    fn ask(&mut self, ask: &Ask) {
        // It may have ended already: then the next thing it says is nothing.
        let _ = self.to.as_mut().unwrap().write_all(&packed(ask));
    }

    fn hear(&mut self) -> Option<Tell> {
        let mut head = [0; 4];
        self.from.read_exact(&mut head).ok()?;
        let mut body = vec![0; length(head, MAX_TELL).unwrap()];
        self.from.read_exact(&mut body).ok()?;
        Some(Tell::read(&body).unwrap())
    }

    fn draw(&mut self, passed: u32, happened: Vec<Happened>) -> Option<Picture> {
        self.ask(&Ask::Draw(Draw { passed, happened }));
        match self.hear()? {
            Tell::Picture(picture) => Some(picture),
            other => panic!("{other:?}"),
        }
    }

    /// Why it ended, and what it wrote about that.
    fn end(mut self) -> (End, String) {
        let asked = Instant::now();
        let status = loop {
            match self.program.try_wait().unwrap() {
                Some(status) => break status,
                None if asked.elapsed() > TOO_LONG => panic!("it doesn't end"),
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        let mut why = String::new();
        let mut from = self.program.stderr.take().unwrap();
        from.read_to_string(&mut why).unwrap();
        (End::of(status.code()), why)
    }
}

impl Drop for Box {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

fn table() -> Table {
    Table {
        name: "Ada".into(),
        dark: true,
        calm: false,
    }
}

fn open(rules: &[u8], screen: &[u8], seeds: [u64; 2]) -> Ask {
    Ask::Open(Open {
        rules: rules.to_vec(),
        screen: screen.to_vec(),
        ticks: 30,
        seeds,
        table: table(),
    })
}

fn opened(ask: &Ask) -> Box {
    let mut program = Box::start();
    program.ask(ask);
    assert_eq!(program.hear(), Some(Tell::Opened));
    program
}

fn hostile(seeds: [u64; 2]) -> Box {
    opened(&open(&HOSTILE.rules, &HOSTILE.screen, seeds))
}

fn words(canvas: &Canvas) -> Vec<String> {
    let texts = canvas.items().filter_map(|item| match item {
        Item::Text(text) => Some(text.words.clone()),
        Item::Block(_) => None,
    });
    texts.collect()
}

#[test]
fn pong_plays_a_whole_round() {
    let mut program = opened(&open(&PONG.rules, &PONG.screen, [7, 7]));
    let mut canvas = Canvas::default();
    let first = program.draw(16, vec![]).unwrap();
    assert_eq!(canvas.change(first.changes), Ok(0));
    assert_eq!(words(&canvas)[..4], ["Ada", "Computer", "0", "0"]);

    let start = PONG.note.control("space").unwrap();
    let press = |down| Happened::Control {
        number: start,
        down,
    };
    program.draw(16, vec![press(true), press(false)]).unwrap();
    let mut aloud = Vec::new();
    // Nobody at the keys: the computer wins in a few minutes of the game's own time.
    let finished = (0..20_000).find_map(|_| {
        let picture = program.draw(33, vec![]).unwrap();
        assert_eq!(canvas.change(picture.changes), Ok(0));
        assert_eq!(picture.log, [""; 0]);
        aloud.extend(picture.aloud);
        picture.finished
    });
    let finished = finished.unwrap();
    assert_eq!((finished[0].seat, finished[0].place), (0, 2));
    assert!(
        program.draw(33, vec![]).is_some(),
        "it goes on after a round"
    );
    assert!(
        aloud.iter().any(|line| line.contains("scored")),
        "{aloud:?}"
    );

    drop(program.to.take());
    assert_eq!(program.end(), (End::Closed, String::new()));
}

/// The same game through the app's own side of the link.
#[tokio::test]
async fn the_app_and_the_box_understand_each_other() {
    let Ask::Open(game) = open(&PONG.rules, &PONG.screen, [7, 7]) else {
        unreachable!()
    };
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let program = env!("CARGO_BIN_EXE_yapp-play").into();
    let rt = tokio::runtime::Handle::current();
    let playing = Playing::start(&rt, program, game, move |news| {
        let _ = tell.send(news);
    });
    let mut hear = async || {
        let news = tokio::time::timeout(TOO_LONG, told.recv());
        news.await.unwrap().unwrap()
    };
    assert_eq!(hear().await, BoxNews::Opened);
    let mut canvas = Canvas::default();
    for _ in 0..10 {
        let happened = vec![];
        playing.draw(Draw {
            passed: 16,
            happened,
        });
        let BoxNews::Picture(picture) = hear().await else {
            panic!("no picture");
        };
        canvas.change(picture.changes).unwrap();
    }
    assert_eq!(words(&canvas)[..2], ["Ada", "Computer"]);
}

#[test]
fn a_game_that_goes_too_far_is_ended_and_says_why() {
    // The seeds of its rules and of its screen: see tests/hostile.
    for (seeds, end, why) in [
        ([1, 0], End::TooMuch, "fuel"),
        ([0, 1], End::NotReady, "out of time"),
    ] {
        let mut program = Box::start();
        program.ask(&open(&HOSTILE.rules, &HOSTILE.screen, seeds));
        assert_eq!(program.hear(), None, "{seeds:?}");
        let (ended, said) = program.end();
        assert!(
            ended == end && said.contains(why),
            "{seeds:?}: {ended:?} {said}"
        );
    }
    for (seeds, end, why) in [
        ([2, 0], End::TooMuch, "fuel"),
        ([3, 0], End::TooBig, ""),
        ([4, 0], End::TooMuch, "sent too much"),
        ([5, 0], End::TooMuch, "sent too much"),
        ([6, 0], End::Broke, "fuel"),
        ([0, 2], End::Stuck, "out of time"),
        ([0, 3], End::TooBig, ""),
        ([0, 4], End::Broke, ""),
        ([0, 5], End::Broke, "unreachable"),
        ([0, 6], End::TooMuch, "256 KiB"),
        ([0, 7], End::Broke, "fuel"),
        ([0, 10], End::TooMuch, "said too much"),
        ([0, 11], End::TooMuch, "said too much"),
        ([0, 13], End::TooMuch, "more than 64 changes"),
    ] {
        let mut program = hostile(seeds);
        assert_eq!(program.draw(16, vec![]), None, "{seeds:?}");
        let (ended, said) = program.end();
        assert!(
            ended == end && said.contains(why),
            "{seeds:?}: {ended:?} {said}"
        );
    }
}

#[test]
fn what_does_no_harm_goes_on_without_the_odd_parts() {
    let mut loud = hostile([0, 8]);
    let picture = loud.draw(16, vec![]).unwrap();
    assert_eq!(picture.log, ["noise "; 10]);
    assert!(loud.draw(16, vec![]).is_some());

    let mut odd = hostile([0, 9]);
    let picture = odd.draw(16, vec![]).unwrap();
    assert_eq!(picture.aloud, None);
    assert_eq!(Canvas::default().change(picture.changes), Ok(4));
    assert!(odd.draw(16, vec![]).is_some());

    // The rules tell a seat where nobody sits: nobody hears it.
    let mut other = hostile([7, 12]);
    assert_eq!(other.draw(16, vec![]).unwrap().log, ["told 0"]);
}

#[test]
fn a_long_pause_isnt_played_after() {
    let mut program = hostile([0, 0]);
    let asked = Instant::now();
    assert!(program.draw(u32::MAX, vec![]).is_some());
    assert!(asked.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_wall_is_up_before_the_box_takes_a_game() {
    #[allow(unsafe_code)]
    fn walled(program: &Child) -> bool {
        unsafe extern "C" {
            fn sandbox_check(pid: i32, operation: *const i8, filter: i32, ...) -> i32;
        }
        let pid = i32::try_from(program.id()).unwrap();
        // SAFETY: without an operation it only says whether there is a sandbox at all.
        unsafe { sandbox_check(pid, std::ptr::null(), 0) == 1 }
    }
    let program = Box::start();
    assert!(walled(&program.program));
}

/// The app has sockets and files open that its other programs would be given too.
#[test]
fn what_the_app_has_open_isnt_the_boxs() {
    // Building the games starts programs of its own, and those keep what they are given.
    LazyLock::force(&HOSTILE);
    LazyLock::force(&PONG);
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let given = to_be_inherited(&theirs);
    drop(theirs);
    let mut program = Box::start();
    drop(given);
    // The other end is closed once nobody has it any more.
    assert_eq!(ours.read(&mut [0]).unwrap(), 0);
    program.ask(&open(&PONG.rules, &PONG.screen, [7, 7]));
    assert_eq!(
        program.hear(),
        Some(Tell::Opened),
        "its link is still there"
    );
}

/// The same, as every program started from now on gets it.
fn to_be_inherited(what: &impl AsRawFd) -> OwnedFd {
    // SAFETY: `what` is open, and the copy belongs to nobody else.
    #[allow(unsafe_code)]
    unsafe {
        OwnedFd::from_raw_fd(libc::dup(what.as_raw_fd()))
    }
}

#[test]
fn what_isnt_a_game_is_refused() {
    let nothing_else = &HOSTILE.screen;
    // What is made by hand here is a game. So each of the others is refused for what is
    // wrong with it.
    opened(&open(
        &component(module(None, 1, &[]), WIT),
        nothing_else,
        [0, 0],
    ));
    let more = WIT.replace("import log:", "import open: func();\n  import log:");
    for (what, rules, wrong) in [
        ("nothing", vec![], "unexpected end-of-file"),
        ("noise", vec![7; 1000], "bad magic number"),
        ("text", b"(component)".to_vec(), "bad magic number"),
        ("the other half", HOSTILE.screen.clone(), "no export `step`"),
        (
            "half of a half",
            HOSTILE.rules[..HOSTILE.rules.len() / 2].to_vec(),
            "out of bounds",
        ),
        (
            "a module that isn't a component",
            module(None, 1, &[]),
            "wasm module with a component parser",
        ),
        (
            "asks for more than there is",
            component(module(Some("open"), 1, &[]), &more),
            "imports function `open`",
        ),
        (
            "starts with too much memory",
            component(module(None, 60_000, &[]), WIT),
            "exceeds memory limits",
        ),
    ] {
        let mut program = Box::start();
        program.ask(&open(&rules, nothing_else, [0, 0]));
        assert_eq!(program.hear(), None, "{what}");
        let (end, why) = program.end();
        assert_eq!(end, End::NotAGame, "{what}: {why}");
        assert!(why.contains(wrong), "{what}: {why}");
    }
}

/// Compiling takes what a file asks for, and Wasmtime has no limit on that: the box's own
/// watch ends it.
#[test]
fn a_half_that_takes_too_long_to_compile_is_ended() {
    let mut program = Box::start();
    program.ask(&open(
        &component(module(None, 1, &much_to_compile()), WIT),
        &HOSTILE.screen,
        [0, 0],
    ));
    assert_eq!(program.hear(), None);
    let (end, why) = program.end();
    assert!(matches!(end, End::TooBig | End::NotReady), "{end:?} {why}");
}

const WIT: &str = include_str!("../../../crates/box-game/wit/play.wit");

/// The rules of a game as a compiler wouldn't make them: they may want one function more, and
/// begin with as many pages of memory as asked. Their step does `work`, which returns.
fn module(wants: Option<&str>, pages: u64, work: &[Instruction]) -> Vec<u8> {
    let (int, long) = (ValType::I32, ValType::I64);
    let mut types = TypeSection::new();
    types.ty().function([], []);
    types.ty().function([long], []);
    types.ty().function([long, int, int], [int]);
    types.ty().function([int, int, int, int], [int]);
    let mut imports = ImportSection::new();
    if let Some(name) = wants {
        imports.import("$root", name, EntityType::Function(0));
    }
    let mut functions = FunctionSection::new();
    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: pages,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    let mut code = CodeSection::new();
    let first = u32::from(wants.is_some());
    for (at, name) in (0..).zip(["start", "step", "cabi_realloc"]) {
        functions.function(at + 1);
        exports.export(name, ExportKind::Func, first + at);
        let mut body = Function::new([(LOCALS, int)]);
        if name == "step" {
            work.iter().for_each(|one| {
                body.instruction(one);
            });
        }
        if name != "start" {
            body.instruction(&Instruction::I32Const(0));
        }
        body.instruction(&Instruction::End);
        code.function(&body);
    }
    let mut module = Module::new();
    module.section(&types).section(&imports).section(&functions);
    module.section(&memories).section(&exports).section(&code);
    module.finish()
}

const LOCALS: u32 = 1000;

/// One very long function.
fn much_to_compile() -> Vec<Instruction<'static>> {
    let all = (0..100_000_u32).flat_map(|n| {
        let some = |times: u32| 3 + n.wrapping_mul(times) % LOCALS;
        [
            Instruction::LocalGet(some(7919)),
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(some(7907)),
            Instruction::LocalSet(some(7901)),
            Instruction::End,
        ]
    });
    all.collect()
}

/// `module` as the rules half of the game that `wit` describes.
fn component(mut module: Vec<u8>, wit: &str) -> Vec<u8> {
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve.push_str("play.wit", wit).unwrap();
    let world = resolve.select_world(&[package], Some("rules")).unwrap();
    let text = StringEncoding::UTF8;
    wit_component::embed_component_metadata(&mut module, &resolve, world, text).unwrap();
    let mut encoder = ComponentEncoder::default().module(&module).unwrap();
    encoder.encode().unwrap()
}
