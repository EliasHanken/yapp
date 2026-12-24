//! The rules as YAPP calls them.

use std::cell::RefCell;

use crate::rules::Rules;
use crate::say::{Phase, Wish};

wit_bindgen::generate!({ path: "../../crates/box-game/wit", world: "rules" });

thread_local! {
    static RULES: RefCell<Rules> = RefCell::new(Rules::new(1));
}

struct Half;

impl Guest for Half {
    fn start(seed: u64) {
        std::panic::set_hook(Box::new(|why| log(&why.to_string())));
        RULES.set(Rules::new(seed));
    }

    fn step(_: Millis, what: Vec<Event>) -> Vec<Order> {
        RULES.with_borrow_mut(|rules| {
            for event in what {
                if let Event::Said(said) = event
                    && let Some(wish) = Wish::read(&said.what)
                {
                    rules.wish(wish);
                }
            }
            let mut orders = Vec::new();
            if rules.tick() {
                orders.push(Order::Finish(standings(rules.state().points)));
            }
            let state = rules.state();
            debug_assert!(state.phase != Phase::Waiting || state.points == [0, 0]);
            orders.push(Order::Show(Message {
                to: To::Everyone,
                what: state.write(),
            }));
            orders
        })
    }
}

/// The computer has no seat, so only yours is in it.
fn standings([mine, theirs]: [u8; 2]) -> Vec<Standing> {
    vec![Standing {
        seat: 0,
        place: if mine > theirs { 1 } else { 2 },
        points: i32::from(mine),
    }]
}

export!(Half);
