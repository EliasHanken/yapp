//! Assembles the spike's test games from WebAssembly text into `OUT_DIR`.
//!
//! Every game exists twice: as a core module (what wasmi runs) and as a component (what
//! Wasmtime runs, as ADR-0019 plans). The component is the same core module, wrapped.

use std::fmt::Write as _;
use std::path::Path;

/// A core module that owns its memory.
const OWN_MEMORY: &str = r#"(memory (export "memory") 32)"#;
/// A component's core module gets its memory from the wrapper.
const IMPORTED_MEMORY: &str = r#"(import "env" "memory" (memory 32))"#;

/// Wraps the game's core module: its two imports come from the component's imports
/// (`draw`, and `draw-list` taking a list of sprites), its exports become the
/// component's.
const GAME_WRAPPER: &str = r#"(component
  (import "draw" (func $draw
    (param "x" f32) (param "y" f32) (param "w" f32) (param "h" f32) (param "colour" u32)))
  (import "draw-list" (func $draw-list
    (param "sprites" (list (tuple f32 f32 f32 f32 u32)))))
  (core module $mem (memory (export "memory") 32))
  (core instance $memory (instantiate $mem))
  (alias core export $memory "memory" (core memory $bytes))
  (core func $draw-lowered (canon lower (func $draw)))
  (core func $draw-list-lowered (canon lower (func $draw-list) (memory $bytes)))
  ;;CORE;;
  (core instance $game (instantiate $m
    (with "env" (instance (export "memory" (memory $bytes))))
    (with "host" (instance
      (export "draw" (func $draw-lowered))
      (export "draw-list" (func $draw-list-lowered))))))
  (alias core export $game "init" (core func $init))
  (alias core export $game "frame" (core func $frame))
  (alias core export $game "life-init" (core func $life-init))
  (alias core export $game "life-step" (core func $life-step))
  (func (export "init") (param "count" u32) (canon lift (core func $init)))
  (func (export "frame") (param "dt" f32) (param "mode" u32) (result u32)
    (canon lift (core func $frame)))
  (func (export "life-init") (canon lift (core func $life-init)))
  (func (export "life-step") (result u32) (canon lift (core func $life-step))))
"#;

/// Wraps a core module with no imports and one export, `run`.
const RUN_WRAPPER: &str = r#"(component
  ;;CORE;;
  (core instance $i (instantiate $m))
  (alias core export $i "run" (core func $run))
  (func (export "run") (canon lift (core func $run))))
"#;

/// Never returns.
const SPIN: &str = r#"(module (func (export "run") (loop $forever (br $forever))))"#;

/// Asks for 1 MiB more, for ever, and writes to each new page so the memory is real.
const GROW: &str = r#"(module
  (memory (export "memory") 1)
  (func (export "run")
    (local $pages i32)
    (loop $more
      (local.set $pages (memory.grow (i32.const 16)))
      (if (i32.eq (local.get $pages) (i32.const -1)) (then unreachable))
      (i32.store8 (i32.shl (local.get $pages) (i32.const 16)) (i32.const 1))
      (br $more))))"#;

/// Starts with 1 GiB of memory.
const BIG_MEMORY: &str = r#"(module (memory (export "memory") 16384) (func (export "run")))"#;

/// Calls itself for ever.
const RECURSE: &str = r#"(module
  (func $down (param $n i32) (result i32)
    (i32.add (call $down (i32.add (local.get $n) (i32.const 1))) (i32.const 1)))
  (func (export "run") (drop (call $down (i32.const 0)))))"#;

/// A core module that wants a WASI call the host doesn't offer.
const BAD_IMPORT_CORE: &str = r#"(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (func (export "run") (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)))))"#;

/// A component that wants a WASI interface the host doesn't offer.
const BAD_IMPORT_COMPONENT: &str = r#"(component
  (import "wasi:filesystem/preopens@0.2.0" (instance $preopens
    (export "count" (func (result u32)))))
  (core module $m
    (import "fs" "count" (func $count (result i32)))
    (func (export "run") (drop (call $count))))
  (alias export $preopens "count" (func $count-host))
  (core func $count (canon lower (func $count-host)))
  (core instance $i (instantiate $m (with "fs" (instance (export "count" (func $count))))))
  (alias core export $i "run" (core func $run))
  (func (export "run") (canon lift (core func $run))))"#;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=wat/game.wat");
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let out = Path::new(&out);

    let game = std::fs::read_to_string("wat/game.wat").expect("wat/game.wat");
    assemble(out, "game.core", &game.replace(";;MEMORY;;", OWN_MEMORY));
    let imported = game.replace(";;MEMORY;;", IMPORTED_MEMORY);
    assemble(out, "game.component", &wrap(GAME_WRAPPER, &imported));

    for (name, core) in [
        ("spin", SPIN),
        ("grow", GROW),
        ("big-memory", BIG_MEMORY),
        ("recurse", RECURSE),
    ] {
        assemble(out, &format!("{name}.core"), core);
        assemble(out, &format!("{name}.component"), &wrap(RUN_WRAPPER, core));
    }
    assemble(out, "bad-import.core", BAD_IMPORT_CORE);
    assemble(out, "bad-import.component", BAD_IMPORT_COMPONENT);

    let big = big_module(2000);
    assemble(out, "big.core", &big);
    assemble(out, "big.component", &wrap(RUN_WRAPPER, &big));
}

/// `wrapper` with the core module `core` in place of its `;;CORE;;` line.
fn wrap(wrapper: &str, core: &str) -> String {
    let start = core.find("(module").expect("a core module");
    let inner = format!("(core module $m{}", &core[start + "(module".len()..]);
    wrapper.replace(";;CORE;;", &inner)
}

fn assemble(out: &Path, name: &str, text: &str) {
    let bytes = wat::parse_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
    std::fs::write(out.join(format!("{name}.wasm")), bytes).expect("write");
}

/// A stand-in for a real game's code size: `functions` different functions of loops,
/// integer and float arithmetic and memory access, about 1 MiB of WebAssembly for 2,000.
/// It measures how long an engine takes to get a game of that size ready; `run` calls
/// into it so that an engine that translates lazily has to do some of the work too.
fn big_module(functions: u32) -> String {
    let mut text = String::from("(module\n  (memory (export \"memory\") 2)\n");
    let mut seed: u32 = 0x2545_F491;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for k in 0..functions {
        let _ = writeln!(
            text,
            "  (func $f{k} (param $a i32) (result i32)\n    (local $i i32) (local $acc i32) (local $f f32)\n    (local.set $acc (i32.const {}))\n    (block $done (loop $next\n      (br_if $done (i32.ge_u (local.get $i) (i32.const 4)))",
            next() as i32
        );
        for _ in 0..8 {
            let (c1, c2, c3) = (next() as i32, next() & 0xFFFC, next() % 31 + 1);
            let _ = writeln!(
                text,
                "      (local.set $acc (i32.add (i32.mul (local.get $acc) (i32.const {c1})) (i32.load (i32.and (i32.add (local.get $a) (local.get $i)) (i32.const 0xFFFC)))))\n      (i32.store (i32.const {c2}) (i32.xor (local.get $acc) (i32.rotl (local.get $acc) (i32.const {c3}))))\n      (local.set $f (f32.add (local.get $f) (f32.sqrt (f32.convert_i32_u (i32.shr_u (local.get $acc) (i32.const {c3}))))))"
            );
        }
        let _ = writeln!(
            text,
            "      (local.set $i (i32.add (local.get $i) (i32.const 1)))\n      (br $next)))"
        );
        // A short call chain, so the functions are reachable without deep recursion.
        if k % 8 != 0 {
            let _ = writeln!(
                text,
                "    (local.set $acc (i32.add (local.get $acc) (call $f{} (local.get $acc))))",
                k - 1
            );
        }
        let _ = writeln!(
            text,
            "    (i32.add (local.get $acc) (i32.trunc_sat_f32_s (local.get $f))))"
        );
    }
    let _ = writeln!(
        text,
        "  (func (export \"run\") (drop (call $f{} (i32.const 7)))))",
        functions - 1
    );
    text
}
