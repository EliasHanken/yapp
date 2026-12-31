# Voice settings

Settings → This device → Voice, in six sections, top to bottom:

| Section | What's there |
|---|---|
| Input | Microphone dropdown; the live input meter; "Test my mic" |
| Output | Speakers dropdown; "Make everyone equally loud" (on by default): "Turns quiet people up and loud people down, only for you. Shared screens and YAPP's own sounds stay as they are."; "Quieter while people talk" (on by default): "The sound of a screen someone shares steps back while anyone you hear talks, and comes back when they stop. Only for you." |
| Noise suppression | Off / Standard / Strong, one line on the chosen level and the delay it adds ("Adds about 30 ms of delay", from `NoiseSuppression::added_delay`, checked against the measured chains), and in a call whether it runs ("Strong: on in this call") or what runs instead, and why ("Strong couldn't keep up on this computer, using Standard. It tries again in a while.") |
| Mode | Open mic / Push to talk, a line on each, and the key |
| Calls | "Leave when I'm alone" and "Keep the call in view" (both on by default), "Ask how a call was" |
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
  and the page says "Testing your system default microphone"). Both the microphone and
  the speakers are opened at 48 kHz when they offer it.
- **"Test my mic"** plays you yourself, live, as others will hear you (issue #110). The
  button becomes **Stop**, and stops at once. Leaving the page, changing the microphone or
  speakers, closing settings or a call starting stops it too.
- What you hear goes through **the call's own chain** (`yapp_media_livekit::monitor`). A
  call's device module can't be listened to outside a room, so the microphone runs through
  libwebrtc's audio processing, switched by the same `Chain` a call sets on its track,
  then the call's own `CaptureNoise`, steered by the call's own `CallNoise`. Picking
  another preset while it runs changes what you hear at once. The hint says what you're
  hearing ("You're hearing yourself as others will, with Strong noise suppression"), and
  Standard while Strong falls back. Echo cancellation is left out: there's no far end to
  cancel, and with headphones no echo.
- **Delay added**, measured by `the_added_delay_stays_low` with 480- and 512-frame
  callbacks: Off 1–10 ms, Standard 7–16 ms, Strong 31–40 ms (30.7 and 40.0 ms, measured
  2026-12-21 for Fast voice slice 4; 41–50 ms before it). Strong's own 30 ms is DFN3's,
  which a call adds too. On top of that come the
  devices' own buffers, which the tests can't measure (no devices there): that's for a
  check by ear. Playback never lets itself fall more than 20 ms behind; older audio is
  skipped.
- **Speakers would howl**: the microphone hears them, and the gain control lifts it
  again. The speakers' name decides. Headphones play at full volume. Speakers (built in,
  HDMI, DisplayPort) play nothing, with the note "Use headphones to hear yourself". A name
  that says neither (a USB headset, an interface) plays at a fifth of the volume, with the
  note.
- **The meter shows what others would hear** (issue #150), test or not: the level after
  the same chain, through the preset you picked (`yapp_media_livekit::meter`, the
  monitor's chain without speakers), switched as you pick another. What the microphone
  itself hears is drawn faintly behind it, so you see how much the suppression takes
  out. The input sensitivity line is read against what others would hear. The chain
  costs as much as in a call, and runs only while the page is open. If it can't be made
  (a microphone at a rate that isn't whole 10 ms frames), the meter shows the microphone
  as it is.
- The audio callbacks never lock or allocate (a test counts the microphone's side): the
  level goes out through atomics, and the monitor's two sides meet in a lock-free queue.
  Any sample format cpal offers is converted to `f32`.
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
- **Make everyone equally loud:** wired to client-core (`even_voices`,
  `set_even_voices`): kept on this device, on by default, applied at once to a call
  that's up. How it works and its numbers: `crates/media-livekit/src/even/`. It never
  touches shared screens' sound or the app's own sounds, and stores nothing about
  anyone.
- **Quieter while people talk:** wired to client-core (`quieter_shares`,
  `set_quieter_shares`): kept on this device, on by default, applied at once to a call
  that's up. The menu of a share you watch has it too, under the share's volume. How it
  works and its numbers: `crates/media-livekit/src/quieter.rs`.
- **Keep the call in view:** wired to client-core (`keeps_call_in_view`): kept on this device,
  on by default. The screen you watch, or else the camera of whoever talks
  (`call_in_view/whose_camera.rs`), lies in the corner of the messages while you read
  something else, and beside Docs, For you, Events, Friends and message requests, which make
  room for it (`call_in_view.rs`, #1026). X there is for one call only.
- **Leave when I'm alone:** wired to client-core (`leaves_when_alone`,
  `set_leaves_when_alone`): kept on this device, on by default. You leave a call two
  minutes after the others have left, or after ten if nobody came. For the last 30
  seconds your bar says so and offers Stay, in the place of everything else it says of
  the call; Stay holds until someone has come and gone. While your connection is down the
  time stands still. Afterwards a line in the bar's place says that you left and why,
  until OK or the next call. The clock is `crates/client-core/src/alone.rs`.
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
