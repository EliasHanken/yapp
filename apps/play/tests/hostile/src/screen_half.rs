use std::cell::Cell;

use crate::wrong;

wit_bindgen::generate!({ path: "../../../../crates/box-game/wit", world: "screen" });

thread_local! {
    static SEED: Cell<u64> = const { Cell::new(0) };
}

struct Half;

impl Guest for Half {
    fn start(seed: u64) {
        SEED.set(seed);
        if seed == 1 {
            wrong::go_on_and_on();
        }
    }

    fn frame(_: Millis, what: Vec<Event>) -> Picture {
        let mut picture = Picture {
            changes: vec![],
            say: vec![],
            aloud: None,
        };
        match SEED.get() {
            2 => wrong::go_on_and_on(),
            3 => wrong::take_memory(),
            4 => {
                wrong::call_itself(1_000_000_000);
            }
            5 => panic!("on purpose"),
            6 => picture.changes = vec![layer(vec![block(1.0); 12_000])],
            7 => picture.changes = vec![layer(vec![text(&"long ".repeat(4_000_000))])],
            8 => {
                for _ in 0..1000 {
                    log("noise\n");
                }
                log(&"long ".repeat(100));
            }
            9 => {
                let odd = [f32::NAN, f32::INFINITY, -1.0, f32::MAX]
                    .map(block)
                    .to_vec();
                picture.changes = vec![layer(odd), layer(vec![text("two\nlines")])];
                picture.aloud = Some("two\nlines".into());
            }
            10 => picture.say = vec![vec![0; 1025]],
            11 => picture.say = vec![vec![]; 17],
            13 => picture.changes = (0..100).map(|_| layer(vec![])).collect(),
            // Counts what it was told, to be read from outside.
            12 => {
                let told = |e: &&Event| matches!(e, Event::Told(_));
                log(&format!("told {}", what.iter().filter(told).count()));
            }
            _ => picture.changes = vec![layer(vec![block(1.0)])],
        }
        picture
    }
}

fn layer(items: Vec<Item>) -> Change {
    Change {
        layer: 0,
        add: false,
        items,
    }
}

fn area(size: f32) -> Area {
    Area {
        x: 0.0,
        y: 0.0,
        w: size,
        h: size,
    }
}

fn block(size: f32) -> Item {
    Item::Block(Block {
        at: area(size),
        radius: 0.0,
        fill: Colour::Theme(Theme::Ink),
    })
}

fn text(words: &str) -> Item {
    Item::Text(Text {
        at: area(100.0),
        size: 16.0,
        bold: false,
        align: Align::Start,
        colour: Colour::Rgba(0xff),
        words: words.to_owned(),
    })
}

export!(Half);
