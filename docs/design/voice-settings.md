# Voice settings

Settings → This device → Voice, in five sections, top to bottom:

| Section | What's there |
|---|---|
| Input | Microphone dropdown; the live input meter; "Check my mic" |
| Output | Speakers dropdown |
| Noise suppression | Off / Standard / Strong, one line on the chosen level, and in a call whether it runs ("Strong: on in this call") or what runs instead ("Strong: unavailable, using Standard", and why) |
| Mode | Open mic / Push to talk, a line on each, and the key |
| Advanced (folded) | Input sensitivity: Automatic or Manual |

## Components

- **Dropdown** (`src/dropdown.rs`, model in `src/dropdown/model.rs`): GPUI has no native
  select. A combo box showing the pick, opening a list box. Keys: ↑/↓ (open, then move),
  Home/End, Enter or Space (pick), Escape (close without picking; when closed, it goes on
  to close the dialog), Tab (close and move on), and typing jumps to the option starting
  with what you typed. While open, focus is on the list and its highlighted option is announced; it returns to
  the button after. The list follows [hover.md](hover.md): drawn only while open, in
  front of the page, blocking hover beneath but not the scroll wheel; the button stays
  lit while open.
- **Segmented control** (`src/segmented.rs`): a radio group in one strip.

## The microphone test

- The meter runs only while the Voice page is open; leaving the page or closing settings
  closes the microphone at once. Opening the page the first time is what makes the system
  ask for microphone permission.
- It uses cpal on the device you picked (matched by name; otherwise the system default,
  and the page says "Testing your system default microphone"). A call's audio goes through LiveKit's device module instead, which can't
  be listened to outside a room, so **the test hears the raw microphone**, before echo
  cancellation, noise suppression and gain. The page says so: "You'll hear your raw
  microphone; calls add noise suppression."
- It doesn't preview noise suppression yet. The check records, then plays, so the clip
  could be run through the chosen level offline in between, with no real-time limits.
  That needs `yapp-media-livekit` to offer it (its suppressors, resampler and gain are
  crate-private today), about a second of DeepFilterNet3 work for 5 s before playback,
  and Standard there would be libwebrtc's suppressor alone, not the call's whole chain.
  Worth doing as its own change.
- "Check my mic" records 5 s and plays it back on your speakers. It's off during a call,
  where the playback would go into the call; a check running when a call starts stops,
  and its recording is thrown away.
- The audio callbacks never lock or allocate: the level goes out through atomics, the
  recording through a bounded channel of fixed blocks, and playback is owned by the
  speakers' callback. Any sample format cpal offers is converted to `f32`.
- The meter is its own cached view, redrawn only when the level moves by half a decibel
  (so not at all in silence). The input sensitivity is read once as the page opens.
- A microphone the system won't give us returns silence rather than an error; after 3 s of
  pure silence the page points at the privacy settings.

## What's wired, and what isn't yet

- **Devices, mode, push-to-talk key:** wired, as before.
- **Noise suppression:** wired to client-core (`noise_suppression`,
  `set_noise_suppression`, `noise_suppression_active`): kept on this device, applied at
  once to a call that's up, and redrawn on `NoiseSuppressionChanged`. Outside a call
  nothing runs, so the page says nothing about it there; with it off, nothing either.
- **Input sensitivity:** kept per device in client-core (`InputSensitivity`), shown on
  the meter, and set by dragging its line or with the arrow keys. A line is saved once it
  stays put; picking Automatic saves at once and drops a line still waiting; closing the
  page saves one still waiting. Calls don't apply it yet, and the page says so: sending
  silence below the line needs a hook in the audio path. The noise suppression work added
  one (libwebrtc's capture post-processing hook), so applying it there comes next. The
  speaking ring still uses the engine's own -30 dBFS (after processing).
- **Echo cancellation and automatic gain:** not offered. Calls always run both; turning
  them off per device means passing audio options through client-core into the engine,
  which the noise suppression work has just reshaped. They join Advanced next.

## Not now: a voice EQ

The founder suggested an equaliser for your voice. We recommend leaving it for later:
noise suppression and automatic gain do most of what people reach for an EQ to fix, an EQ
set by ear on laptop speakers usually makes a voice worse for everyone else, and it would
sit in the same audio path the noise suppression work built. If it comes back, a few
presets ("Warmer", "Clearer") after that path exists are worth more than a full EQ.
