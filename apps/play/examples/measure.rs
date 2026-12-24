//! What a game takes in the box, for the numbers in ADR-0019:
//!
//! `cargo run --release -p yapp-play --example measure -- BOX GAME`
//!
//! BOX is the built `yapp-play`, and GAME a file that `yapp-play-pack` made. It plays for ten
//! seconds of the game's time as fast as it can, with nobody at the keys.
#![allow(clippy::unwrap_used)]

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::time::Instant;

use yapp_box_game::link::{Ask, Draw, Happened, MAX_TELL, Open, Table, Tell, length, packed};
use yapp_box_game::package::Package;
use yapp_box_game::pieces::{Game, RULES};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = std::fs::read(&args[1]).unwrap();
    println!("the game's file: {} KB", file.len() / 1024);
    let game = Game::read(&Package::read(file, &RULES).unwrap()).unwrap();

    let started = Instant::now();
    let mut program = Command::new(&args[0])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = program.stdin.take().unwrap();
    let mut from = program.stdout.take().unwrap();
    let mut hear = || {
        let mut head = [0; 4];
        from.read_exact(&mut head).unwrap();
        let mut body = vec![0; length(head, MAX_TELL).unwrap()];
        from.read_exact(&mut body).unwrap();
        (body.len(), Tell::read(&body).unwrap())
    };
    let ms = |since: Instant| since.elapsed().as_secs_f64() * 1e3;
    hear();
    println!("the program with its wall up: {:.1} ms", ms(started));

    let opening = Instant::now();
    let open = Open {
        rules: game.rules,
        screen: game.screen,
        ticks: game.note.ticks,
        seeds: [7, 7],
        table: Table {
            name: "Ada".into(),
            dark: true,
            calm: false,
        },
    };
    to.write_all(&packed(&Ask::Open(open))).unwrap();
    assert_eq!(hear().1, Tell::Opened);
    println!("compiling and starting the game: {:.1} ms", ms(opening));

    let mut took = Vec::new();
    let mut largest = 0;
    let press = |down| Happened::Control { number: 2, down };
    for n in 0..600 {
        let happened = match n {
            0 => vec![press(true), press(false)],
            _ => vec![],
        };
        let draw = Draw {
            passed: 17,
            happened,
        };
        let asked = Instant::now();
        to.write_all(&packed(&Ask::Draw(draw))).unwrap();
        largest = largest.max(hear().0);
        took.push(ms(asked));
    }
    took.sort_by(f64::total_cmp);
    let at = |part: f64| took[(part * (took.len() - 1) as f64) as usize];
    println!(
        "a picture, there and back: {:.2} ms, slowest 5 % over {:.2} ms, slowest {:.2} ms",
        at(0.5),
        at(0.95),
        at(1.0)
    );
    println!("the largest picture: {largest} bytes");
    let id = program.id().to_string();
    let ps = Command::new("ps").args(["-o", "rss=", "-p", &id]).output();
    let kb = String::from_utf8(ps.unwrap().stdout).unwrap();
    println!("memory: {} MB", kb.trim().parse::<u32>().unwrap() / 1024);
    drop(to);
    program.wait().unwrap();
}
