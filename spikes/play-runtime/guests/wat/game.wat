;; The spike's "game": bouncing sprites and a Game of Life grid, written by hand so that
;; slice 0 needs no WebAssembly toolchain on the Mac. It is a core module; build.rs also
;; wraps it into a component (game.component.wat). The line marked MEMORY is replaced:
;; a core module owns and exports its memory, a component's core module imports it (the
;; canonical ABI needs the memory before the module that calls the imports exists).
;;
;; Memory, 32 pages (2 MiB):
;;   0x010000  sprite state, 16 bytes each: x, y, vx, vy (f32)
;;   0x080000  draw list, 20 bytes each: x, y, w, h (f32), colour (u32)
;;   0x100000  life grid A, 256 x 256 bytes
;;   0x110000  life grid B
(module
  (import "host" "draw" (func $draw (param f32 f32 f32 f32 i32)))
  (import "host" "draw-list" (func $draw_list (param i32 i32)))
  ;;MEMORY;;
  (global $n (mut i32) (i32.const 0))
  (global $seed (mut i32) (i32.const 0x9E3779B9))
  (global $cur (mut i32) (i32.const 0x100000))
  (global $nxt (mut i32) (i32.const 0x110000))

  ;; xorshift32; the top 24 bits as a float in [0, 1).
  (func $rand (result f32)
    (local $s i32)
    (local.set $s (global.get $seed))
    (local.set $s (i32.xor (local.get $s) (i32.shl (local.get $s) (i32.const 13))))
    (local.set $s (i32.xor (local.get $s) (i32.shr_u (local.get $s) (i32.const 17))))
    (local.set $s (i32.xor (local.get $s) (i32.shl (local.get $s) (i32.const 5))))
    (global.set $seed (local.get $s))
    (f32.mul
      (f32.convert_i32_u (i32.shr_u (local.get $s) (i32.const 8)))
      (f32.const 5.9604645e-8)))

  ;; Place `count` sprites on a 1280 x 720 stage, each with a speed up to 200 px/s.
  (func (export "init") (param $count i32)
    (local $i i32) (local $p i32)
    (global.set $n (local.get $count))
    (local.set $p (i32.const 0x10000))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $count)))
        (f32.store (local.get $p) (f32.mul (call $rand) (f32.const 1264)))
        (f32.store offset=4 (local.get $p) (f32.mul (call $rand) (f32.const 704)))
        (f32.store offset=8 (local.get $p)
          (f32.sub (f32.mul (call $rand) (f32.const 400)) (f32.const 200)))
        (f32.store offset=12 (local.get $p)
          (f32.sub (f32.mul (call $rand) (f32.const 400)) (f32.const 200)))
        (local.set $p (i32.add (local.get $p) (i32.const 16)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next))))

  ;; One frame: move every sprite, bounce it off the edges, and draw it. `mode` 0 calls
  ;; the host once per sprite; `mode` 1 writes a draw list and hands it over in one call.
  ;; Returns the number of sprites drawn.
  (func (export "frame") (param $dt f32) (param $mode i32) (result i32)
    (local $i i32) (local $p i32) (local $q i32)
    (local $x f32) (local $y f32) (local $vx f32) (local $vy f32) (local $colour i32)
    (local.set $p (i32.const 0x10000))
    (local.set $q (i32.const 0x80000))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (global.get $n)))
        (local.set $vx (f32.load offset=8 (local.get $p)))
        (local.set $vy (f32.load offset=12 (local.get $p)))
        (local.set $x
          (f32.add (f32.load (local.get $p)) (f32.mul (local.get $vx) (local.get $dt))))
        (local.set $y
          (f32.add (f32.load offset=4 (local.get $p)) (f32.mul (local.get $vy) (local.get $dt))))
        (if (i32.or (f32.lt (local.get $x) (f32.const 0)) (f32.gt (local.get $x) (f32.const 1264)))
          (then
            (local.set $vx (f32.neg (local.get $vx)))
            (local.set $x (f32.min (f32.max (local.get $x) (f32.const 0)) (f32.const 1264)))))
        (if (i32.or (f32.lt (local.get $y) (f32.const 0)) (f32.gt (local.get $y) (f32.const 704)))
          (then
            (local.set $vy (f32.neg (local.get $vy)))
            (local.set $y (f32.min (f32.max (local.get $y) (f32.const 0)) (f32.const 704)))))
        (f32.store (local.get $p) (local.get $x))
        (f32.store offset=4 (local.get $p) (local.get $y))
        (f32.store offset=8 (local.get $p) (local.get $vx))
        (f32.store offset=12 (local.get $p) (local.get $vy))
        (local.set $colour
          (i32.or (i32.mul (i32.add (local.get $i) (i32.const 1)) (i32.const 0x9E3779B1))
                  (i32.const 0xFF000000)))
        (if (local.get $mode)
          (then
            (f32.store (local.get $q) (local.get $x))
            (f32.store offset=4 (local.get $q) (local.get $y))
            (f32.store offset=8 (local.get $q) (f32.const 16))
            (f32.store offset=12 (local.get $q) (f32.const 16))
            (i32.store offset=16 (local.get $q) (local.get $colour))
            (local.set $q (i32.add (local.get $q) (i32.const 20))))
          (else
            (call $draw (local.get $x) (local.get $y) (f32.const 16) (f32.const 16)
                        (local.get $colour))))
        (local.set $p (i32.add (local.get $p) (i32.const 16)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (if (local.get $mode)
      (then (call $draw_list (i32.const 0x80000) (global.get $n))))
    (global.get $n))

  ;; A heavier step than the sprites, to tell a compiler from an interpreter: Conway's
  ;; Game of Life on a 256 x 256 torus, about a third alive at the start.
  (func (export "life-init")
    (local $i i32)
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (i32.const 65536)))
        (i32.store8 (i32.add (global.get $cur) (local.get $i))
          (f32.lt (call $rand) (f32.const 0.35)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next))))

  (func $cell (param $x i32) (param $y i32) (result i32)
    (i32.load8_u
      (i32.add (global.get $cur)
        (i32.or (i32.shl (i32.and (local.get $y) (i32.const 255)) (i32.const 8))
                (i32.and (local.get $x) (i32.const 255))))))

  ;; One generation. Returns the number of live cells.
  (func (export "life-step") (result i32)
    (local $x i32) (local $y i32) (local $c i32) (local $next i32) (local $live i32) (local $t i32)
    (block $rows_done
      (loop $rows
        (br_if $rows_done (i32.ge_u (local.get $y) (i32.const 256)))
        (local.set $x (i32.const 0))
        (block $cols_done
          (loop $cols
            (br_if $cols_done (i32.ge_u (local.get $x) (i32.const 256)))
            (local.set $c
              (i32.add
                (i32.add
                  (i32.add
                    (call $cell (i32.sub (local.get $x) (i32.const 1)) (i32.sub (local.get $y) (i32.const 1)))
                    (call $cell (local.get $x) (i32.sub (local.get $y) (i32.const 1))))
                  (i32.add
                    (call $cell (i32.add (local.get $x) (i32.const 1)) (i32.sub (local.get $y) (i32.const 1)))
                    (call $cell (i32.sub (local.get $x) (i32.const 1)) (local.get $y))))
                (i32.add
                  (i32.add
                    (call $cell (i32.add (local.get $x) (i32.const 1)) (local.get $y))
                    (call $cell (i32.sub (local.get $x) (i32.const 1)) (i32.add (local.get $y) (i32.const 1))))
                  (i32.add
                    (call $cell (local.get $x) (i32.add (local.get $y) (i32.const 1)))
                    (call $cell (i32.add (local.get $x) (i32.const 1)) (i32.add (local.get $y) (i32.const 1)))))))
            (local.set $next
              (i32.or
                (i32.eq (local.get $c) (i32.const 3))
                (i32.and (call $cell (local.get $x) (local.get $y))
                         (i32.eq (local.get $c) (i32.const 2)))))
            (i32.store8
              (i32.add (global.get $nxt)
                (i32.or (i32.shl (local.get $y) (i32.const 8)) (local.get $x)))
              (local.get $next))
            (local.set $live (i32.add (local.get $live) (local.get $next)))
            (local.set $x (i32.add (local.get $x) (i32.const 1)))
            (br $cols)))
        (local.set $y (i32.add (local.get $y) (i32.const 1)))
        (br $rows)))
    (local.set $t (global.get $cur))
    (global.set $cur (global.get $nxt))
    (global.set $nxt (local.get $t))
    (local.get $live)))
