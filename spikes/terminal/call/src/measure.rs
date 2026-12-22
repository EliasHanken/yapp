//! A shared terminal all the way: a program in the helper, the sharer's app side, LiveKit,
//! and viewers' screens.
use std::io::{BufRead, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use yapp_term_spike::grid::Size;
use yapp_term_spike::outer::Outer;
use yapp_term_spike::view::{Took, View};

use crate::room::{Person, allow_data, pass, percentiles};

/// Scenario: what to run, how the sharer types meanwhile (keys, every so many ms), for how
/// many seconds.
struct Scenario {
    command: Vec<String>,
    keys: Option<(Vec<&'static [u8]>, u64)>,
    seconds: u64,
}

fn scenario(name: &str, home: &str) -> Scenario {
    let py = |code: &str| vec!["/usr/bin/python3".into(), "-I".into(), "-c".into(), code.to_owned()];
    let zsh = || vec!["/bin/zsh".to_owned(), "-i".into()];
    let log = |lines: u32, every: &str| {
        py(&format!(
            "import time,sys\nfor i in range({lines}):\n  c=(i*7919)%997\n  sys.stdout.write('\\x1b[1m\\x1b[32m   Compiling\\x1b[0m crate-%d v0.%d.%d (/build/crates/crate-%d)\\r\\n'%(i,c%40,c%9,c) if i%6 else '\\x1b[1m\\x1b[33mwarning\\x1b[0m\\x1b[1m: unused variable: `value_%d`\\x1b[0m --> src/module_%d/file.rs:%d:%d\\r\\n'%(c,i%50,c,i%80))\n  {every}\nsys.stdout.flush()"
        ))
    };
    let htop = |hz: f32| {
        py(&format!(
            "import time,sys,random\nr=random.Random(1)\nw=sys.stdout.write\nw('\\x1b[?1049h\\x1b[?25l')\nfor t in range(int(20*{hz})):\n  w('\\x1b[H')\n  for c in range(8):\n    n=r.randrange(40)\n    w('\\x1b[36m%3d\\x1b[39m\\x1b[1m[\\x1b[32m%s\\x1b[31m%s\\x1b[90m%s%5.1f%%\\x1b[39m]\\x1b[m\\x1b[K\\r\\n'%(c,'|'*n,'|'*(n//5),' '*(50-n-n//5),n*2.4))\n  w('\\x1b[30;42m  PID USER       PRI  NI  VIRT   RES S CPU%% MEM%%   TIME+  Command\\x1b[K\\x1b[m\\r\\n')\n  for p in range(30):\n    w('%5d \\x1b[90mtester \\x1b[m     20   0 \\x1b[36m%4d\\x1b[mM \\x1b[36m%4d\\x1b[mM %s %4.1f  0.%d  0:%02d.%02d /usr/bin/program-%d \\x1b[32m--worker\\x1b[m\\x1b[K%s'%(1000+p*7,r.randrange(9999),r.randrange(999),'SR'[r.random()<.1],r.random()*90,r.randrange(9),t%60,r.randrange(99),p,'\\r\\n' if p<29 else ''))\n  sys.stdout.flush()\n  time.sleep(1/{hz})\nw('\\x1b[?25h\\x1b[?1049l')\nsys.stdout.flush()"
        ))
    };
    match name {
        "idle" => Scenario { command: zsh(), keys: None, seconds: 20 },
        "typing" => Scenario { command: zsh(), keys: Some((vec![b"e", b"c", b"h", b"o", b" ", b"h", b"i", b"\r"], 150)), seconds: 20 },
        "log" => Scenario { command: log(10_000, "time.sleep(0.002) if i%1==0 else None; sys.stdout.flush()"), keys: None, seconds: 60 },
        "log-fast" => Scenario { command: log(400_000, "pass"), keys: None, seconds: 60 },
        "log-short" => Scenario { command: log(900, "time.sleep(0.02); sys.stdout.flush()"), keys: None, seconds: 60 },
        "htop" => Scenario { command: htop(1.0 / 1.5), keys: None, seconds: 60 },
        "htop-10" => Scenario { command: htop(10.0), keys: None, seconds: 60 },
        "vim" => {
            let text: String = (0..5000).map(|i| format!("fn function_{i}(value: u32) -> Option<u32> {{ if value > {} {{ return Some(value * {}); }} None }} // note {i}\n", i * 3, i % 97)).collect();
            std::fs::write(format!("{home}/code.rs"), text).unwrap();
            let command = ["/usr/bin/vim", "-u", "NONE", "-i", "NONE", "-n", "-N", "-c", "syntax on", "-c", "set number", &format!("{home}/code.rs")].map(String::from).to_vec();
            Scenario { command, keys: Some((vec![b"\x05", b"\x05", b"\x05", b"j", b"j", b"\x06"], 100)), seconds: 20 }
        }
        "delay" => Scenario {
            command: py("import time,sys\nfor i in range(300):\n  sys.stdout.write('step %d @%d@\\r\\n'%(i,time.time_ns()))\n  sys.stdout.flush()\n  time.sleep(0.0973)"),
            keys: None,
            seconds: 60,
        },
        "delay-one-row" => Scenario {
            command: py("import time,sys\nfor i in range(300):\n  sys.stdout.write('\\rstep %d @%d@'%(i,time.time_ns()))\n  sys.stdout.flush()\n  time.sleep(0.0973)"),
            keys: None,
            seconds: 60,
        },
        "flood" => Scenario { command: py("import time,sys\ne=time.time()+15\ni=0\nwhile time.time()<e:\n  sys.stdout.write('%d all work and no play\\r\\n'%i*200); i+=1\nsys.stdout.write('the end\\r\\n')\nsys.stdout.flush()"), keys: None, seconds: 60 },
        other => panic!("no scenario {other}"),
    }
}

fn ns() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
}

/// The newest `@time@` in `text`.
fn stamp(text: &str) -> Option<u128> {
    text.split('@').filter_map(|s| s.parse().ok()).filter(|n: &u128| *n > 1_000_000_000_000_000_000).max()
}

/// A viewer's screen fed by the call; `asks` hears of a gap.
fn viewer(asks: impl Fn() + Send + 'static, delays: Arc<Mutex<Vec<f64>>>) -> (Arc<Mutex<View>>, Arc<Mutex<Vec<(Instant, Took)>>>, impl FnMut(Option<String>, Vec<u8>) + Send) {
    let view = Arc::new(Mutex::new(View::default()));
    let log = Arc::new(Mutex::new(Vec::new()));
    let (v, l) = (view.clone(), log.clone());
    let mut newest = 0;
    let mut asked: Option<Instant> = None;
    let on = move |from: Option<String>, packet: Vec<u8>| {
        if from.as_deref() != Some("anna") {
            return;
        }
        let mut v = v.lock().unwrap();
        let took = v.take(&packet);
        if took == Took::Current && let Some(at) = stamp(&v.text().join(" ")) && at > newest {
            newest = at;
            delays.lock().unwrap().push((ns() - at) as f64 / 1e6);
        }
        if took == Took::Gap && asked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            asked = Some(Instant::now());
            asks();
        }
        l.lock().unwrap().push((Instant::now(), took));
    };
    (view, log, on)
}

fn fresh(app: &UnixStream) {
    let _ = (&*app).write_all(b"{\"fresh\":true}\n");
}

pub async fn run(name: &str) -> Result<()> {
    // `typing:40` freezes Dan for 40 s rather than 8.
    let (name, freeze) = name.split_once(':').map_or((name, 8), |(n, f)| (n, f.parse().unwrap()));
    let home = std::env::var("HOME")?;
    anyhow::ensure!(home.starts_with("/private/tmp"), "a temporary HOME, please");
    std::fs::write(format!("{home}/.zshrc"), "PROMPT='ready%# '\nunsetopt BEEP\n")?;
    let socket = PathBuf::from(format!("{home}/app"));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    let size = Size { cols: 120, rows: 40 };
    let mut sc = scenario(name, &home);
    sc.seconds = sc.seconds.max(freeze + 12);

    let anna = Person::join(&pass("anna")).await?;
    let app: Arc<Mutex<Option<UnixStream>>> = Arc::default();
    let delays = Arc::new(Mutex::new(Vec::new()));
    let ask = |app: Arc<Mutex<Option<UnixStream>>>| move || if let Some(a) = &*app.lock().unwrap() { fresh(a) };
    let (ben_view, ben_log, on) = viewer(ask(app.clone()), delays.clone());
    let ben = Person::join_with(&pass("ben"), on).await?;
    let (cara_view, cara_log, on) = viewer(ask(app.clone()), Arc::default());
    let cara = Person::join_with(&pass("cara"), on).await?;
    // A viewer in its own process, to be frozen for a while.
    let mut dan = tokio::process::Command::new(std::env::current_exe()?)
        .args(["view", &pass("dan")])
        .stdout(std::process::Stdio::piped())
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    allow_data("anna", true).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let helper = std::env::current_exe()?.with_file_name("yapp-term");
    let stats = format!("{home}/stats");
    let mut args: Vec<String> = vec!["--app".into(), socket.display().to_string(), "--stats".into(), stats.clone(), "--".into()];
    args.extend(sc.command);
    let began = Instant::now();
    let outer = Outer::run(&helper, &args, size);
    let (stream, _) = listener.accept()?;
    *app.lock().unwrap() = Some(stream.try_clone()?);

    let watching: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(vec!["ben"]));
    let at_app = Arc::new(Mutex::new(Vec::new()));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(256);
    let a = at_app.clone();
    std::thread::spawn(move || {
        let mut stream = stream;
        let (mut len, mut newest) = ([0; 4], 0);
        while stream.read_exact(&mut len).is_ok() {
            let mut packet = vec![0; u32::from_be_bytes(len) as usize];
            if stream.read_exact(&mut packet).is_err() {
                break;
            }
            if let Some(at) = stamp(&String::from_utf8_lossy(&packet)) && at > newest {
                newest = at;
                a.lock().unwrap().push((ns() - at) as f64 / 1e6);
            }
            if tx.blocking_send(packet).is_err() {
                break;
            }
        }
    });
    let w = watching.clone();
    let anna = Arc::new(anna);
    let sender = anna.clone();
    let sending = tokio::spawn(async move {
        let mut errors = 0;
        while let Some(packet) = rx.recv().await {
            let to = w.lock().unwrap().clone();
            errors += usize::from(sender.send(packet, &to).await.is_err());
        }
        errors
    });

    // Cara watches late; Dan watches from 1 s, is frozen from 3 s to 11 s.
    let (app2, w2, cl) = (app.clone(), watching.clone(), cara_log.clone());
    let late = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(4)).await;
        let at = Instant::now();
        w2.lock().unwrap().push("cara");
        if let Some(a) = &*app2.lock().unwrap() { fresh(a) }
        for _ in 0..3000 {
            if let Some(t) = cl.lock().unwrap().iter().find(|(_, t)| *t == Took::Current) {
                return (t.0 - at).as_secs_f64() * 1e3;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        f64::NAN
    });
    let pid = dan.id().unwrap() as i32;
    let (app3, w3) = (app.clone(), watching.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        w3.lock().unwrap().push("dan");
        if let Some(a) = &*app3.lock().unwrap() { fresh(a) }
        tokio::time::sleep(Duration::from_secs(2)).await;
        unsafe { libc::kill(pid, libc::SIGSTOP) };
        tokio::time::sleep(Duration::from_secs(freeze)).await;
        unsafe { libc::kill(pid, libc::SIGCONT) };
    });
    let (app4, dan_out) = (app.clone(), dan.stdout.take().unwrap());
    let dan_lines = Arc::new(Mutex::new(Vec::<(f64, String)>::new()));
    let dl = dan_lines.clone();
    tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;
        let mut lines = tokio::io::BufReader::new(dan_out).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if l == "gap" && let Some(a) = &*app4.lock().unwrap() { fresh(a) }
            dl.lock().unwrap().push((began.elapsed().as_secs_f64(), l));
        }
    });

    let end = began + Duration::from_secs(sc.seconds);
    let mut i = 0;
    let mut quit = false;
    while Instant::now() < end {
        if let Some((keys, every)) = &sc.keys {
            outer.keys(keys[i % keys.len()]);
            i += 1;
            tokio::time::sleep(Duration::from_millis(*every)).await;
        } else {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if outer.done.lock().unwrap().is_some() {
            quit = true;
            break;
        }
    }
    let ran = began.elapsed().as_secs_f64();
    // Compare once the screen is still, before the program is ended.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let truth = outer.screen();
    let same = |v: &Arc<Mutex<View>>| v.lock().unwrap().text() == truth;
    let (ben_same, cara_same) = (same(&ben_view), same(&cara_view));
    let _ = dan.stdin.take().unwrap();
    if !quit {
        for keys in [&b"\x03"[..], b"\x1b", b":q!\r", b"\x03", b"exit\r"] {
            outer.keys(keys);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        outer.wait_end(Duration::from_secs(3));
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    let s: serde_json::Value = serde_json::from_slice(&std::fs::read(&stats)?)?;
    let f = |k: &str| s[k].as_f64().unwrap_or(0.0);
    println!("== {name}: ran {ran:.1} s");
    println!("   helper: {:.2}% of a core, {:.1} MB most memory", 100.0 * f("cpu_s") / f("wall_s"), f("rss_mb"));
    println!("   terminal output {:.1} KB/s ({:.0} KB); sent {:.2} KB/s ({:.0} KB), {:.1} updates/s, {:.0} packets", f("raw") / ran / 1e3, f("raw") / 1e3, f("sent") / ran / 1e3, f("sent") / 1e3, f("updates") / ran, f("packets"));
    let gaps = |l: &Arc<Mutex<Vec<(Instant, Took)>>>| l.lock().unwrap().iter().filter(|(_, t)| *t == Took::Gap).count();
    let (kept, skipped) = { let v = ben_view.lock().unwrap(); (v.scrollback.len(), v.skipped) };
    println!("   ben: screen equal {ben_same}, gaps {}, scrollback {kept} lines, skipped {skipped}", gaps(&ben_log));
    if name == "log-short" {
        let v = ben_view.lock().unwrap();
        let all: Vec<String> = v.scrollback.iter().map(|r| r.text()).chain(v.text()).filter(|l| !l.is_empty()).collect();
        let numbers = all.iter().filter(|l| l.contains("Compiling")).count();
        println!("   every line reached ben: {} lines, {numbers} of 750 compiling, first {:?}", all.len(), all.first());
    }
    if let Ok(ms) = late.await {
        println!("   cara, late: whole screen {ms:.1} ms after asking, equal at the end {cara_same}, gaps {}", gaps(&cara_log));
    }
    println!("   dan, frozen {freeze} s: {:?}", dan_lines.lock().unwrap());
    if !delays.lock().unwrap().is_empty() {
        println!("   output to the app: {:?} ms", percentiles(at_app.lock().unwrap().clone()));
        println!("   output to ben's screen: {:?} ms", percentiles(delays.lock().unwrap().clone()));
    }
    for p in [&ben, &cara] {
        p.room.close().await.ok();
    }
    anna.room.close().await.ok();
    drop(outer);
    *app.lock().unwrap() = None;
    println!("   send errors {}", tokio::time::timeout(Duration::from_secs(1), sending).await.map(|e| e.unwrap_or(0)).unwrap_or(0));
    dan.kill().await.ok();
    Ok(())
}

/// Says `gap` when an update is missing, and what it ended with.
pub async fn view(token: &str) -> Result<()> {
    let (view, log, on) = viewer(|| println!("gap"), Arc::default());
    let me = Person::join_with(token, on).await?;
    let l = log.clone();
    tokio::spawn(async move {
        let mut was = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let now = Instant::now();
            if now - was > Duration::from_secs(4) {
                println!("awake again");
                let from = l.lock().unwrap().len();
                for _ in 0..1000 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    if l.lock().unwrap()[from..].iter().any(|(_, t)| *t == Took::Current) {
                        println!("current after {} ms", now.elapsed().as_millis());
                        break;
                    }
                }
            }
            was = Instant::now();
        }
    });
    let done = tokio::task::spawn_blocking(|| std::io::stdin().lock().lines().next());
    let _ = done.await;
    let (n, text) = { let v = view.lock().unwrap(); (v.n, v.text()) };
    println!("n {n} last row {:?}, events {:?}", text.iter().rev().find(|l| !l.is_empty()), me.seen.lock().unwrap().other.iter().map(|o| o.1.clone()).filter(|n| n.contains("onnect")).collect::<Vec<_>>());
    me.room.close().await.ok();
    Ok(())
}
