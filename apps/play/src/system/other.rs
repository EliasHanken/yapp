//! Windows and Linux: their walls come in slice 2 of the plan. Until then no game runs there.

use yapp_box_game::link::End;

pub fn wall() -> Result<(), String> {
    Err("no wall for this system yet".into())
}

pub fn memory() -> u64 {
    0
}

pub fn leave(end: End) -> ! {
    std::process::exit(end.code())
}
