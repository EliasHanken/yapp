use std::cell::Cell;

use crate::wrong;

wit_bindgen::generate!({ path: "../../../../crates/box-game/wit", world: "rules" });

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

    fn step(_: Millis, _: Vec<Event>) -> Vec<Order> {
        let to_all = |length| Message {
            to: To::Everyone,
            what: vec![0; length],
        };
        match SEED.get() {
            2 => wrong::go_on_and_on(),
            3 => wrong::take_memory(),
            4 => return vec![Order::Tell(to_all(16 * 1024 + 1))],
            5 => return vec![Order::Show(to_all(4 * 1024 + 1))],
            // Each is small enough, and all together they aren't.
            6 => return vec![Order::Tell(to_all(16 * 1024)); 100],
            // For seats where nobody sits.
            7 => {
                let what = vec![0; 8];
                let to = To::One(9);
                return vec![Order::Tell(Message { to, what })];
            }
            _ => {}
        }
        vec![]
    }
}

export!(Half);
