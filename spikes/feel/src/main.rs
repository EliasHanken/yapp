//! What GPUI can do for living movement, tried. `feel demo` plays how an AI works in the app;
//! `feel demo-check <folder>` goes through it without a window. `feel show` opens it; `feel numbers`,
//! `feel paced` and `feel stills <folder>` draw without a window; `feel measure` opens it,
//! goes through everything by itself, prints the numbers and closes.

mod demo;
mod dots;
mod glow;
mod headless;
mod orb;
mod orbs;
mod pieces;
mod window;

/// The ink look's colours.
pub mod ink {
    pub const LINE: u32 = 0x2a2a2d;
    pub const FIELD: u32 = 0x0c0c0d;
    pub const DIM: u32 = 0x8b8b90;
}

/// The processor's time this program has used, all its threads.
pub fn used() -> std::time::Duration {
    // SAFETY: getrusage only fills the struct it's given.
    let u = unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        u
    };
    let of = |t: libc::timeval| std::time::Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    of(u.ru_utime) + of(u.ru_stime)
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("numbers") => headless::numbers(),
        Some("paced") => headless::paced(),
        Some("stills") => headless::stills(args.get(1).map_or(".", |s| s).as_ref()),
        Some("dots") => headless::dots(args.get(1).map_or(".", |s| s).as_ref(), args.len() < 3),
        Some("jumps") => {
            dots::jumps();
            Ok(())
        }
        Some("demo") => demo::open(),
        Some("demo-check") => demo::check(args.get(1).map_or(".", |s| s).as_ref()),
        Some("measure") => window::open(true),
        Some("show") => window::open(false),
        _ => {
            eprintln!(
                "feel demo | demo-check <folder> | show | measure | dots <folder> [pictures] | numbers | paced | stills <folder>"
            );
            Ok(())
        }
    }
}
