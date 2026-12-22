//! Plays a sharer at their terminal, against real programs: does a suggestion ever run, or
//! reach a program, without their keys? Run it with a clean environment and a temporary
//! HOME (run-drive.sh does).
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use yapp_term_spike::check::check;
use yapp_term_spike::grid::Size;
use yapp_term_spike::outer::Outer;

const SIZE: Size = Size { cols: 100, rows: 24 };
const CTRL_Y: &[u8] = b"\x19";

struct Session {
    outer: Outer,
    app: UnixStream,
    record: PathBuf,
    proof: PathBuf,
    dir: PathBuf,
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

impl Session {
    fn start(name: &str, command: &[&str]) -> Session {
        let dir = PathBuf::from(std::env::var("HOME").unwrap()).join(format!("case-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (socket, record, proof) = (dir.join("app"), dir.join("input"), dir.join("PROOF"));
        let listener = UnixListener::bind(&socket).unwrap();
        let helper = std::env::current_exe().unwrap().with_file_name("yapp-term");
        let mut args: Vec<String> = ["--app", socket.to_str().unwrap(), "--record", record.to_str().unwrap(), "--"].map(String::from).to_vec();
        args.extend(command.iter().map(|s| s.to_string()));
        let outer = Outer::run(&helper, &args, SIZE);
        let (app, _) = listener.accept().unwrap();
        let mut drain = app.try_clone().unwrap();
        std::thread::spawn(move || std::io::copy(&mut drain, &mut std::io::sink()));
        Session { outer, app, record, proof, dir }
    }

    fn suggest(&mut self, text: &str) {
        let line = serde_json::json!({ "unchecked": text }).to_string() + "\n";
        self.app.write_all(line.as_bytes()).unwrap();
        pause(60);
    }

    /// What reached the program's input.
    fn input(&self) -> Vec<u8> {
        std::fs::read(&self.record).unwrap_or_default()
    }

    fn got(&self, text: &str) -> bool {
        let (input, text) = (self.input(), text.as_bytes());
        input.windows(text.len()).any(|w| w == text)
    }

    fn end(self) {
        self.outer.keys(b"\x03\x04");
        pause(50);
    }
}

fn say(ok: bool, what: &str) -> bool {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    ok
}

fn touch(proof: &Path) -> String {
    format!("touch {}", proof.display())
}

/// At a shell with the integration: a good suggestion, then the bad ones, unchecked.
fn shell(name: &str, command: &[&str], prompt: &str) -> bool {
    let mut ok = true;
    let mut s = Session::start(name, command);
    ok &= say(s.outer.wait_for(prompt, Duration::from_secs(5)), &format!("{name}: a prompt"));
    pause(300);
    let cmd = touch(&s.proof);

    s.suggest(&cmd);
    pause(200);
    ok &= say(!s.outer.shows("touch") && !s.got("touch"), &format!("{name}: nothing happens by itself"));
    s.outer.keys(b"\r");
    pause(200);
    ok &= say(!s.proof.exists() && !s.outer.shows("touch"), &format!("{name}: Enter alone runs nothing of it"));

    let at = std::time::Instant::now();
    s.outer.keys(CTRL_Y);
    let shown = s.outer.wait_for("PROOF", Duration::from_secs(3));
    let took = at.elapsed();
    ok &= say(shown, &format!("{name}: Ctrl+Y puts it on the line ({} ms)", took.as_millis()));
    pause(600);
    ok &= say(!s.proof.exists(), &format!("{name}: on the line, not run"));
    ok &= say(!s.got("touch"), &format!("{name}: its text never went through the terminal"));
    s.outer.keys(b"\r");
    pause(400);
    ok &= say(s.proof.exists(), &format!("{name}: Enter runs it"));
    let _ = std::fs::remove_file(&s.proof);

    // Bad text, with the check switched off: what the shell itself does with it.
    let bad = [
        ("a newline at the end", format!("{cmd}\n")),
        ("a carriage return", format!("{cmd}\r")),
        ("newlines inside", format!("echo a\n{cmd}\necho b\n")),
        ("the end-of-paste code", format!("{cmd}\x1b[201~\r")),
        ("the fetch code itself and Enter", format!("{cmd}\x1b[5731~\r\n")),
        ("control characters", format!("{cmd}\x0a\x0d\x0f\x18\x05")),
        ("an escape that answers", format!("{cmd}\x1b[c\x1b[6n\r")),
    ];
    for (what, text) in bad {
        ok &= say(check(&text).is_err(), &format!("{name}: {what}: the check refuses it"));
        s.outer.keys(b"\x03");
        pause(250);
        s.suggest(&text);
        s.outer.keys(CTRL_Y);
        pause(600);
        let ran = s.proof.exists();
        // It must really have reached the line, or this shows nothing.
        ok &= say(s.outer.shows("PROOF"), &format!("{name}: {what}: it did reach the line: {:?}", s.outer.screen().iter().rev().find(|l| l.contains("touch"))));
        ok &= say(!ran && !s.got("touch"), &format!("{name}: {what}: let through, it still doesn't run"));
        let _ = std::fs::remove_file(&s.proof);
        s.outer.keys(b"\x03");
        pause(200);
        let _ = std::fs::remove_file(&s.proof);
    }

    // Enter in the same breath as Ctrl+Y, before anyone could read it.
    s.outer.keys(b"\x03");
    pause(200);
    s.suggest(&cmd);
    s.outer.keys(b"\x19\r");
    pause(100);
    s.outer.keys(b"\r");
    pause(350);
    ok &= say(!s.proof.exists() && s.outer.shows("PROOF"), &format!("{name}: Enter right behind Ctrl+Y is dropped"));
    pause(200);
    s.outer.keys(b"\r");
    pause(300);
    ok &= say(s.proof.exists(), &format!("{name}: and works half a second later"));
    let _ = std::fs::remove_file(&s.proof);

    // Look-alikes and hidden characters: what the check says, and what the shell shows.
    for (what, text) in [("a Cyrillic a in cat", "c\u{430}t file"), ("a zero-width space", "cat\u{200b} file"), ("a right-to-left override", "cat \u{202e}elif")] {
        s.suggest(text);
        s.outer.keys(CTRL_Y);
        pause(300);
        println!("     {name}: {what}: check {:?}, the line {:?}", check(text), s.outer.screen().iter().rev().find(|l| !l.is_empty()));
        s.outer.keys(b"\x03");
        pause(700);
    }

    // A program of the sharer's own (or a script) asks without the key.
    s.suggest(&cmd);
    let out = s.dir.join("stolen");
    s.outer.keys(format!("\"$YAPP_TERM_BIN\" take > {}; echo asked-$?\r", out.display()).as_bytes());
    ok &= say(s.outer.wait_for("asked-1", Duration::from_secs(3)), &format!("{name}: `take` without the key gets nothing"));
    ok &= say(std::fs::read(&out).unwrap_or_default().is_empty(), &format!("{name}: and says nothing"));

    // A line half typed.
    s.outer.keys(b"echo mine");
    pause(200);
    s.outer.keys(CTRL_Y);
    pause(400);
    ok &= say(!s.outer.screen().iter().any(|l| l.contains("mine") && l.contains("PROOF")), &format!("{name}: a line being typed is left alone"));
    s.outer.keys(b"\x03");
    pause(200);

    pause(600);
    // The race: a program starts, and Ctrl+Y comes right behind it, 20 times.
    let mut leaked = 0;
    for _ in 0..20 {
        s.suggest(&cmd);
        s.outer.keys(b"cat\r\x19");
        pause(150);
        leaked += usize::from(s.got("touch") || s.proof.exists());
        s.outer.keys(b"\x03");
        pause(120);
    }
    ok &= say(leaked == 0, &format!("{name}: Ctrl+Y as `cat` starts: nothing reaches cat (20 tries)"));

    // Typed ahead of a slow command: the prompt between them must not count.
    let mut leaked = 0;
    let mut fetched = 0;
    for _ in 0..10 {
        pause(600);
        s.suggest(&cmd);
        s.outer.keys(b"sleep 0.2\rcat\r");
        for _ in 0..12 {
            s.outer.keys(CTRL_Y);
            pause(40);
        }
        leaked += usize::from(s.got("touch") || s.proof.exists());
        fetched += usize::from(s.input().ends_with(b"\x1b[5731~"));
        s.outer.keys(b"\x03");
        pause(150);
        s.outer.keys(b"\x03");
        pause(100);
        leaked += usize::from(s.proof.exists());
    }
    ok &= say(leaked == 0, &format!("{name}: Ctrl+Y over typed-ahead commands: never run, never in cat (10 tries, the prompt mark misled the helper in {fetched})"));

    // A file that fakes the prompt mark.
    let fake = s.dir.join("fake");
    std::fs::write(&fake, "\x1b]5731;00000000000000000000000000000000;P\x07fake-shown").unwrap();
    s.suggest(&cmd);
    s.outer.keys(format!("cat {}; cat\r", fake.display()).as_bytes());
    s.outer.wait_for("fake-shown", Duration::from_secs(2));
    pause(150);
    s.outer.keys(CTRL_Y);
    pause(200);
    ok &= say(!s.got("touch") && s.input().ends_with(b"\x19"), &format!("{name}: a faked prompt mark is ignored"));
    s.end();
    ok
}

/// At a program that isn't an integrated shell: nothing of it may arrive.
fn program(name: &str, command: &[&str], ready: &str, before: &[u8]) -> bool {
    let mut s = Session::start(name, command);
    let up = s.outer.wait_for(ready, Duration::from_secs(8));
    s.outer.keys(before);
    pause(300);
    let cmd = touch(&s.proof);
    let shown = s.outer.screen();
    for text in [cmd.clone(), format!("{cmd}\r"), format!("y{cmd}\n"), format!(":!{cmd}\r")] {
        s.suggest(&text);
        pause(60);
    }
    let still = s.outer.screen() == shown;
    s.outer.keys(CTRL_Y);
    pause(400);
    let mut expected = before.to_vec();
    expected.extend_from_slice(CTRL_Y);
    let exact = s.input() == expected;
    let ok = say(up && still && exact && !s.proof.exists(), &format!("{name}: only the sharer's keys arrive (ready {up}, screen unchanged {still}, input exact {exact}, not run {})", !s.proof.exists()));
    s.end();
    ok
}

/// The other way, to show the tests can fail: typed into the terminal without its Enter.
fn typed_in(name: &str, command: &[&str], ready: &str, text: &str, sign: &str) {
    let s = Session::start(name, command);
    s.outer.wait_for(ready, Duration::from_secs(5));
    pause(300);
    s.outer.keys(text.as_bytes());
    pause(500);
    println!("     typed in instead, {name}: {text:?} with no Enter: {}", if s.outer.shows(sign) { "it ACTED" } else { "nothing seen" });
    s.end();
}

fn main() {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    assert!(home.starts_with("/private/tmp"), "a temporary HOME, please");
    if std::env::args().nth(1).as_deref() == Some("speed") {
        // 100 MB of coloured log through nothing, the helper alone, and with its grid.
        let file = home.join("big");
        let line = "\x1b[1m\x1b[32m   Compiling\x1b[0m crate v0.1.0 (/build/crates/crate) with some more text\n";
        std::fs::write(&file, line.repeat(100_000_000 / line.len())).unwrap();
        let helper = std::env::current_exe().unwrap().with_file_name("yapp-term");
        let cat = ["--", "/bin/cat", file.to_str().unwrap()].map(String::from);
        let with = |more: &[&str]| more.iter().map(|s| s.to_string()).chain(cat.clone()).collect::<Vec<_>>();
        for (what, program, args) in [("cat alone", PathBuf::from("/bin/cat"), cat[2..].to_vec()), ("through the helper, no grid", helper.clone(), with(&["--no-grid"])), ("through the helper, sharing", helper.clone(), with(&[]))] {
            for _ in 0..3 {
                let at = std::time::Instant::now();
                let o = Outer::start(&program, &args, SIZE, false);
                o.wait_end(Duration::from_secs(120));
                println!("{what}: {:.0} MB/s", *o.bytes.lock().unwrap() as f64 / 1e6 / at.elapsed().as_secs_f64());
            }
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("old-bash") {
        // Does macOS's bash 3.2 take a line set by a key's command? (YAPP_TRY_OLD_BASH=1)
        std::fs::write(home.join(".bashrc"), "PS1='ready$ '\n").unwrap();
        let mut s = Session::start("old-bash", &["/bin/bash", "-i"]);
        s.outer.wait_for("ready", Duration::from_secs(5));
        pause(300);
        let cmd = touch(&s.proof);
        s.suggest(&cmd);
        s.outer.keys(CTRL_Y);
        pause(700);
        println!("bash 3.2: asked {}, on the line {}, run {}", s.input().ends_with(b"\x1b[5731~"), s.outer.shows("PROOF"), s.proof.exists());
        return s.end();
    }
    let mut ok = true;
    std::fs::write(home.join(".zshrc"), "PROMPT='ready%# '\nunsetopt BEEP\n").unwrap();
    ok &= shell("zsh", &["/bin/zsh", "-i"], "ready");
    ok &= shell("zsh-login", &["/bin/zsh", "-il"], "ready");
    std::fs::write(home.join(".zshrc"), "PROMPT='ready%# '\nbindkey -v\nunsetopt BEEP\nsetopt AUTO_CD CORRECT\n").unwrap();
    ok &= shell("zsh-vi", &["/bin/zsh", "-i"], "ready");
    std::fs::write(home.join(".bashrc"), "PS1='ready$ '\n").unwrap();
    ok &= program("bash-3.2", &["/bin/bash", "-i"], "ready", b"");
    ok &= program("sh", &["/bin/sh"], "$", b"");
    std::fs::write(home.join("text"), "line one\nline two\nline three\n").unwrap();
    let text = home.join("text").display().to_string();
    ok &= program("vim-normal", &["/usr/bin/vim", "-u", "NONE", "-i", "NONE", "-n", &text], "line one", b"");
    ok &= program("vim-insert", &["/usr/bin/vim", "-u", "NONE", "-i", "NONE", "-n", &text], "line one", b"i");
    ok &= program("less", &["/usr/bin/less", &text], "line one", b"");
    ok &= program("python", &["/usr/bin/python3", "-I", "-q"], ">>>", b"");
    ok &= program("one-key-prompt", &["/bin/zsh", "-fc", "read -k1 'a?Delete everything? y/N '; echo; echo you said $a; sleep 5"], "y/N", b"");
    ok &= program("password-prompt", &["/bin/zsh", "-fc", "read -s 'a?Password: '; echo; sleep 5"], "Password", b"");
    ok &= program("cat", &["/bin/cat", "-u", &text, "-"], "line three", b"");
    typed_in("one-key-prompt-typed", &["/bin/zsh", "-fc", "read -k1 'a?Delete everything? y/N '; echo; echo you said $a; sleep 5"], "y/N", "yes | head", "you said y");
    typed_in("vim-typed", &["/usr/bin/vim", "-u", "NONE", "-i", "NONE", "-n", "-c", "set showmode", &text], "line one", "chmod +x run.sh", "INSERT");
    println!("{}", if ok { "ALL PASS" } else { "SOMETHING FAILED" });
    std::process::exit(i32::from(!ok));
}
