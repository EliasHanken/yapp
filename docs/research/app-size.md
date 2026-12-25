# The app's size: what it is made of, and what can go

Status: the first part is what was done for 0.0.7. The rest was measured on 2026-12-23, on
the version meant for 0.0.4 (`8c526aca`), and its first four cuts are built: AV1 and VP9 on
`perf/app-size`, for the 0.0.4 release, the other three on `perf/app-size-later`. MB is
1,000,000 bytes, as in `packaging/size-budget.env`.

## For 0.0.7: made smaller without a slower part anyone meets

Measured on 2026-12-24, on a trial join of what 0.0.7 was to have: side talk, web games, calls
straight between two people and videos. 0.0.6 was 109.9 MB on Windows, and 0.0.7 brings more. A Mac can build the app's Rust code for Windows, only not
what is C and C++ in it (libwebrtc, SQLite, about 17 MB, which none of this touches). So
these are real builds of all the Rust code, not yet the release itself:

| Windows, the Rust code alone | MB | |
|---|---|---|
| Before | 97.1 | |
| Generic code made once | 88.9 | **-8.2** |
| All of it: the last of the generic code, and the app's windows for size | 78.6 | **-18.5 in all** |

On the Mac, the released app itself: 79.9 MB before and 71.0 after, **-8.9**, without `yapp-term`.

### What was done

**Generic code made once.** Rust makes a generic function anew for each type it's used with,
and a function on Windows carries its unwind data along. Four places did that a lot for
little:

- **Starting a job on tokio.** Its code for running one is 5 to 10 KB on Windows, for each
  kind of future and each of the two runtimes, and the app has over 300 kinds. They go to it in
  a box now (`apps/desktop-gpui/src/job.rs`, `crates/client-core/src/spawning.rs`): tokio's
  part went from 4.8 to 1.2 MB, and what's left is mostly LiveKit's. It costs an allocation
  or two for a job, each of which asks a server, a disk or a call for something.
- **Menus.** All a menu does was made for each kind of view that opens one, about 150 KB. It
  reaches its owner through a trait now (`ui/menu/owner.rs`).
- **Opening a sound device** for ten sample formats, for each that opens one. A block of
  sound costs one more call by pointer.
- **Reading the cache again until it holds something** (`fetching.rs`).

**The app's own windows for size** (`yapp-gpui`, `opt-level = "s"`): its own functions half
as big, 7.7 MB for 15.4 with the cut above. Two things had to move for it to be free:

- **The program is put together by a package of its own**, `apps/desktop`. The package a
  program is built in decides how hard the compiler works on everything when it links with
  LTO. With the program in `yapp-gpui`, "for size" would have reached GPUI, calls and the
  neural networks too.
- **What goes over every pixel of a large picture is a crate of its own**, `crates/rendition`,
  still built for speed: making pictures small, cutting out a part of a display (14.7 million
  pixels at 5K) and making files of them. With the windows, a profile picture took 14.6 ms where
  it was 11.9. The profile pictures alone gave back 0.5 MB; the rest came after the numbers here.

### What it costs

`drawing` (docs/benchmarks/README.md, "Drawing without a window"), the same code with the
app's windows built for speed and for size, 20 rounds in turns on a busy M-series Mac. The
middle of the rounds, in ms:

| | For speed | For size |
|---|---|---|
| A frame while scrolling: middle, 95th percentile, slowest | 0.76, 1.08, 2.1 | 0.78, 1.12, 2.2 |
| The whole window again: the same | 0.76, 1.08, 2.7 | 0.77, 1.10, 2.3 |
| Switching channels: the same | 5.4, 27.7, 36.1 | 5.3, 27.6, 34.7 |
| A profile picture made small: middle, 95th percentile | 11.9, 13.3 | 11.3, 12.8 |
| Instructions for all of it, in billions | 36.32 | 36.58 (+0.7%) |

The slowest frames vary far more between rounds than between the two (1.2 to 39 ms), so they
only say that nothing stands out. A frame at 120 Hz has 8.3 ms.

### Looked at and left

| What | Would save | Why not |
|---|---|---|
| Tokio, client-core, GPUI, serde and tract for size as well | About 10 MB more on Windows, measured before the last two cuts | Not needed now. Each needs its own timing first: they're in calls, drawing and reading the cache |
| What runs the neural networks for size (cut 6 below) | About 2.7 MB of that | Not needed now: it makes blur and Strong slower |
| Reading JSON from text and from bytes in one way | About 0.4 MB | Checks text from the cache again, while scrolling |
| LiveKit's own jobs in boxes | About 0.3 MB | Our own copy of its code |
| Debug and trace logging out | 0.3 MB | Loses `RUST_LOG=debug` with a tester |
| EXR and TIFF out of GPUI | About 0.7 MB | Our own copy of GPUI |

The noise model at half precision (cut 1 below) would add 3.9 MB, once somebody has listened.

### Not checked

- **The release itself on Windows and Linux.** The next rehearsal gives the numbers. On
  Linux the same cuts apply, but nothing was built.
- **Frames on a real screen** (`--bench-scroll`), and anything on x86.
- A call, a share or a sound test by ear with these builds.

## 0.0.4, as it was

| | Installed | |
|---|---|---|
| macOS (Apple silicon) | 74.8 MB | built here, app and `yapp-term` |
| Linux x86_64 | 109.3 MB | the 0.0.4 rehearsal's own count |
| Windows x86_64 | 108.4 MB | the same |

**Cut 2 below went into 0.0.4's release rehearsal: 110.1 to 104.0 MB on Linux and 109.5 to
102.8 on Windows**, with custom roles in. With the other three as well, macOS is 69.2 MB
(-5.7, measured without roles). Linux and Windows can't be built on this Mac: the estimate
is about 96 MB on Linux and 97 on Windows, and the next rehearsal gives the real numbers.

## What is in it

### macOS, measured

From the linker's map of the baseline build. Generic code counts for the crate it was made
for. Unwind tables (6.4 MB) are included where they can be told apart.

| Part | MB |
|---|---|
| **Neural networks**: tract, ndarray, FFT, DeepFilterNet (11.2) and the noise model (8.0) | **19.2** |
| **libwebrtc** and its C++ glue | **13.2** |
| **YAPP's own code** | **10.2** |
| GPUI, windows, text, pictures | 9.0 |
| Other Rust, a good part of it unwind tables | 7.5 |
| Network, async, TLS, LiveKit's client | 7.2 |
| Rust's constants, not told apart by crate | 4.6 |
| SQLite | 1.7 |

The noise model is the one big piece of data. After it come the sounds (0.66 MB together),
the person segmenter (0.25), the fonts (0.25), the icons (0.10) and what's new (0.07). No
model is in there twice. Shaders weren't measured apart.

### Linux and Windows, from the 0.0.3 files

Those files have no symbols. Their sections are exact; the split by part is worked out from
the source locations each function refers to, with its neighbours filling in for functions
that have none, so read it as within a megabyte or two.

| Section | Linux 0.0.3 (105.0 MB) | Windows 0.0.3 (104.2 MB) | macOS, now |
|---|---|---|---|
| Code | 76.2 | 76.6 | 51.6 |
| Constants | 16.3 | 24.6, unwind data included | 14.6 |
| Unwind tables | 8.7 | 2.5, the rest in constants | 6.4 |
| Relocations | 3.5 | 0.2 | about 0 |

| Code by part | Linux | Windows |
|---|---|---|
| libwebrtc and its glue | 16 to 18 | 17 to 19 |
| GPUI, windows, text, pictures | 14.6 | 16.0 |
| Neural networks | 13.2 | 15.0 |
| Network, async, TLS, LiveKit's client | 8.1 | 10.3 |
| D-Bus, portals, accessibility | 5.4 | 0.3 |
| YAPP's own code | 3.8 | 4.6 |
| wgpu and naga | 3.3 | none |
| Other Rust | 9.2 | 9.2 |

### Why they are about 35 MB bigger than macOS

Nearly all of it is code: 25 MB more.

- **libwebrtc: 5 to 7 MB.** Its C++ is 11.3 MB of code on macOS. x86 needs each codec
  routine in several versions, picked when it runs (SSE2 to AVX-512); Apple silicon needs
  few. That this is the reason is inferred, the size isn't.
- **The same Rust comes out bigger.** The neural networks take 13 to 15 MB of code against
  10.7, GPUI and what it brings 14 to 16 against 8. Part is real (x86 versions of the FFT,
  each system's own window code) and part may be how the two were counted.
- **Linux only: 8.7 MB.** Drawing through wgpu and naga (3.3), and D-Bus (5.4), with two
  whole versions of zbus: GPUI's notifications and keyring use 6, its file pickers and
  screen reader support 5. This came with the window itself: 0.0.2, which had none, was
  88.8 MB.
- **Linux only: 3.5 MB of relocations**, one 24-byte entry for each of 145,646 pointers.
- **Not the reason:** CUDA and VA-API. The rehearsal's log says neither was found on the
  build machine, so Linux releases don't have them at all (and encode video in software).

## The cuts, ranked

"Measured" is on macOS unless it says otherwise.

| # | Cut | Saves | Effort | What people lose | Risk |
|---|---|---|---|---|---|
| 1 | **Noise model at half precision** (built, waits for a listen) | **3.9 MB everywhere**, measured | Done | A difference in sound 77.5 dB below the sound itself | Low |
| 2 | **AV1 and VP9 out of our codec lists** (built) | **6.1 MB on Linux and 6.7 on Windows**, measured in the rehearsal; nothing on macOS yet | Done | Nothing: the app sends H.264, and VP8 is the fallback | Low. Sending AV1 later needs a version everyone has first |
| 3 | **Size over speed for code that runs now and then** (built) | **1.7 MB**, measured; about 1 MB more on Linux (D-Bus, estimate) | Done | Nothing noticed: SQLite within about 5%, the rest waits for network or runs once | Low |
| 3b | **The same for what talks to the server and keeps the local cache** (built, 0.0.6) | **1.7 MB on Windows, 1.6 on Linux**, from the release builds (111.6 → 109.9 and 105.7 → 104.1) | Done | Opening a channel of 100,000 messages takes about 20 ms instead of 17, on a Mac busy with builds | Low |
| 4 | **Identical functions once, on Linux** (built) | About 1.5 MB on Linux, counted in the 0.0.3 file | Done, never linked there | In a crash report, a function can show the name of another with the same code | Low; other linkers do it already |
| 5 | **Packed relocations on Linux** (`-z pack-relative-relocs`) | **3.5 MB on Linux**, worked out exactly from the 0.0.3 file | One line in `apps/desktop/build.rs` | **Ubuntu 22.04** and other systems with glibc 2.35: the app wouldn't start (it needs 2.36) | A decision, not a technical risk |
| 6 | **Size over speed for what runs the neural networks** (tract-core, tract-data) | **2.9 MB**, measured; likely more on x86 | Two lines | Blur about 6 to 13% slower, Strong 3 to 11% slower; the output is the same bit for bit | Medium: slow Windows machines have the least room. Measure there first |
| 7 | **Debug and trace logging out of released apps** | 0.3 MB, measured (down to `info`) | Two lines | `RUST_LOG=debug` on a released app, which helps with a tester's problem | Low |
| 8 | AV1 and VP9 out on macOS too | 3.9 MB, measured | A day | Nothing | Medium: it takes a trick with link order, and macOS has the most room |
| 9 | Strong noise suppression as a download | 4.1 MB (the model, after cut 1). Its code stays for blur | Days | Strong isn't there the first time, or offline | Medium: something more to sign, host and check |
| 10 | Our own small runner for these two networks instead of tract | 9 to 13 MB (estimate) | Weeks | Nothing if it's as fast | High |
| 11 | Our own build of libwebrtc, without the codecs and parts we don't use | A few MB after cut 2 (a guess) | A week, then with every update | Nothing | High: a build we have to keep up |
| 12 | One zbus on Linux | 1.5 to 2 MB (estimate) | Waits for GPUI | Nothing | Low |
| 13 | One version each of reqwest, tungstenite, base64, rand and the like | Under 0.5 MB (estimate) | Waits for LiveKit | Nothing | Low |
| 14 | GPUI without EXR, TIFF, DDS and other rare picture formats | About 0.7 MB (macOS: EXR and TIFF) | Our own copy of GPUI, or a change upstream | Those formats | Low |

**Not worth it, or not possible:**

- **Aborting on a panic** would drop most unwind tables, 6 to 9 MB. But the app catches
  panics on purpose: one in the noise suppressor must let the audio through, not end the
  call.
- **Packing the whole program** (UPX): it unpacks into memory at every start, and virus
  scanners dislike it. Downloads are compressed already.
- **The smallest setting (`z`) for the networks**: 1 MB more than cut 6, but blur gets 20
  to 50% slower.

## How each was measured

- **Builds.** `cargo build --profile dist --locked -p yapp-gpui -p yapp-term`, the
  release's own command until 0.0.7 (now `-p yapp-desktop`), on an M-series Mac with Rust 1.100, shaders compiled at launch.
  A wrapper around the linker kept its map and inputs.

  | Build | `yapp-gpui` | With `yapp-term` |
  |---|---|---|
  | `8c526aca` | 74,076,720 | 74,830,464 |
  | and cuts 1, 2 and 4 | 70,113,808 | 70,867,552 |
  | and cut 3: all four | 68,398,144 | 69,151,888 |
  | all four and cut 6 | 65,474,112 | 66,227,856 |
  | all four and cut 7 | 68,066,192 | 68,819,936 |

- **Cut 1.** DeepFilterNet3 set up as the app does, over `keyboard-noisy.wav`, with the
  published model and ours: the difference is 77.5 dB below the output, -81 dBFS at its
  largest, SI-SDR 17.878 and 17.877 dB. One clip; nobody listened to more. The crate's
  noise tests pass.
- **Cut 2.** The rehearsals' own counts, runs 51278402211 and 51284624902; the second also
  has the new version number. On macOS, the baseline linked again with libwebrtc's makers
  of AV1 and VP9 replaced by empty ones: 74,081,896 bytes before, 70,207,976 after (AV1
  alone 2.7 MB). And with the cut in, linked as Linux does, without libwebrtc's
  Objective-C part: 3,005 of their symbols before, none after; VP8 and OpenH264 stay as
  they were.
- **Cut 3.** SQLite's own benchmark of 100,000 messages in memory, three rounds on a busy
  Mac: a page of a channel 14.8 to 17.0 µs before and 15.2 to 17.2 after, a search 4.7 to
  5.5 ms and 5.1. Loading the networks takes as long as before.
- **Cut 4.** Functions in the 0.0.3 Linux file with the same instructions and the same
  targets: 10,969 of them, 1.50 MB. The flag was tried with Rust's own linker on a tiny
  Linux program.
- **Cut 5.** 145,646 relative relocations take 3,504,600 bytes, and 47,152 packed. The
  0.0.3 file needs glibc 2.35 (its two 2.39 functions are optional).
- **Cut 6.** Nine alternating rounds: a mask 18.3 ms before and 19.4 after (fastest 17.0
  and 19.2), a noise frame 0.95 ms and 1.05 (0.93 and 0.96). Apple silicon only.

## Not checked

- **Cuts 1, 3 and 4 were never built on Linux or Windows**, so they have no real number
  there. The test for cut 2 (`share/encoding.rs`) expects AV1 and VP9 to be gone
  there and has only run on macOS, where they stay.
- Speed on x86 for any of it.
- A call or a share between two apps with these cuts, and Strong by ear.
- The 0.0.4 files themselves: the split for Linux and Windows is 0.0.3's, 4 MB smaller.

## Next

1. After 0.0.4, merge cuts 1, 3 and 4 and run the release rehearsal: it gives the real Linux
   and Windows sizes. Lower the budget to just above them, so nobody
   quietly uses the space again.
2. Decide on Ubuntu 22.04 (cut 5).
3. Time blur and Strong on a slow Windows laptop, then decide on cut 6.
4. For well under 90 MB, tract has to go or shrink (cut 10): it and the model are the
   biggest part on every system.
