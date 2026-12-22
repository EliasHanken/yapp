# Voice messages

Founder's pick, 2026-12-22. Our code was read on main at e324f46f; outside facts are linked.
**To verify** marks what was not checked. It ends with what this shares with
[side talk](2026-12-22-side-talk.md) and the [soundboard](2026-12-22-soundboard.md).

## What you do and see

1. **Hold** the microphone button beside Send and talk, or **press** it once to record
   hands-free. A bar replaces the text box: time, live level, Stop, Delete.
2. Let go, or press Stop. **Nothing is sent yet.** You get the waveform, Play, Delete and
   Send. Text you had typed goes along as the caption.
3. Send. For your Undo Send time it can be taken back, and it hasn't left your device.

```
Writing   [▶ 0:24 ▁▃▆▂▅▇▃▁▂▅▃]  [Delete]  [Send to Bo]
Reading   Ada  14:02   (▶) ▁▃▆▂▅▇▃▁▂▅▃  0:24   1×  •
```

Click the waveform to jump, and 1× for 1.5× and 2×, with the voice's pitch kept. The dot, which
only you see, means not played yet. Starting one stops another.

**Goals:** as quick as typing, and the same on every OS. **Left out:** transcripts (they belong
with private captions), editing, voice messages from bots.
**A failure if** one is ever sent by letting go of a button, or a recording is lost silently.

## Today

| Piece | What's there | So |
|---|---|---|
| Microphone outside a call | `mic_test/streams.rs` opens it with cpal; `noise/monitor.rs` runs a call's own noise suppression and gain on it. `meter()` throws the result away | Recording is a third user of that chain, not a new one |
| Files | `attachments.rs` (server): up to 25 MB, the type decided from the bytes, only images shown inline | A voice message is an attachment with a duration and a waveform |
| Sending from memory | `feat/quick-capture`: `upload_bytes`, and `pictures.rs` holds, then uploads, with undo | Reuse it, widened from pictures to any file. Undo Send itself is text only |
| Playing | `sounds/output.rs`: whole short WAVs of ours | Needs a player that decodes as it goes, seeks and changes speed |
| Opus | No crate in `Cargo.lock`, but the libwebrtc we ship has the whole codec: its headers, and `opus_encode` and `opus_decode` in the macOS library | No new dependency |

## Format

**Ogg Opus, mono, 48 kHz, 32 kbit/s: about 245 KB a minute**, 2 % of it the container.
Longest 5 minutes, 1.2 MB. Xiph's page has [24 kbit/s reaching full band for speech][opus],
so 32 leaves room.

**Every OS should play it with what's in the tree**, since YAPP decodes it itself. The codec was
seen in the macOS library. For Windows and Linux, how the same release is built says it is there
too ([third_party/README.md](../../third_party/README.md), Platforms); the build stops if it
isn't, and CI runs the codec's tests on both. Saved to disk it's an ordinary `.ogg`.

| Way | Verdict |
|---|---|
| **Opus from our libwebrtc**, through a small bridge in `third_party/webrtc-sys` | **Picked.** Nothing new to ship; one more patch to carry when LiveKit is updated |
| The `opus` crate | The fallback if a platform's library hides the codec. New dependency, needs a yes |
| WAV | 5.8 MB a minute |
| Each OS's own codec | Three sets of code, and nothing to count on in Linux |

## How it works

- **`crates/ogg-opus`** (new, no codec inside): writes and reads the container
  ([RFC 7845][ogg]), adding up the packets' real length. Server and app both use it.
  It reads strangers' files, so it's bounded and fuzzed.
- **`media-livekit/src/clips/`**: `recorder` (the monitor's chain into Opus) and `player`
  (decodes a little ahead of the speakers; seeking restarts 80 ms early, as the RFC advises;
  faster by `tempo`, our own WSOLA, which keeps the pitch). Neither opens a device or has a
  thread: the desktop app's `voice_message/` does.
- **Protocol, `voice_messages.v1`:** the upload takes `voice=<64 levels>`; `AttachmentDto` gains
  `voice: {duration_ms, waveform}`. The levels go as 64 hex digits, 0 to f. The server works out
  the duration and refuses anything that isn't one mono Opus stream of at most 5 minutes and
  1.5 MB. The waveform is the sender's word, and only a drawing. An older app shows
  "Voice message.ogg", a file it can save; on an older server the button is hidden.
- **Who may:** whoever may post there, by the same `can_post` and gate as any file, so time-outs,
  slow mode, lockdowns, blocks and message requests hold without new rules. One per message.

## Privacy, limits and the other states

- **The microphone** opens on your press and closes at Stop or 5 minutes. It's open only while
  you can see the recording in a window that shows: a dialog or page over it, closing, hiding or
  minimizing the window, a screen lock, sleep and another user's turn all stop it and keep what
  was said. The recording stays in memory. Quitting or signing out asks first, then drops it.
- **Playing** a message goes on while you read elsewhere, with a line on top that says so. It
  stops when the window closes, the screen locks, the computer sleeps or switches users, at
  sign-out, and when the message goes, you lose its channel or you block who sent it.
- **In a call**, while you record, the call can't hear you and is silent for you too, and the bar
  says so: nobody's voice ends up in a recording they didn't agree to. Playing in
  a call must go through the call's own mixer, or your microphone picks it up (shared piece B).
- **Offline:** you can record and listen; Send waits for you, and nothing sends itself later.
- **Abuse:** the word filter can't hear. A report keeps only a file's name and size today
  (`reports/store.rs`), so an admin couldn't judge one from a private conversation. Reporting a
  voice message therefore gives the reviewers a copy, kept as long as the report.
- **Storage:** a thousand 20-second messages a day is about 80 MB a day, 30 GB a year. Deleted
  with the message; in the account export as files are now.
- **Accessibility:** both ways to record work from the keyboard, so nothing needs a long hold.
  Screen readers hear "Voice message from Ada, 24 seconds, not played". The caption includes
  people who can't hear it.

## Slices

| # | What | Size |
|---|---|---|
| 1 | The Opus bridge, `ogg-opus`, encode and decode tested on all three systems | 1 day |
| 2 | Server: check, store, protocol, threat-model row | 1 day |
| 3 | Recorder and the composer's bar: record, listen, send, undo | 1 day |
| 4 | Player in messages: waveform, seek, the unplayed dot, speed | 1 day |
| 5 | Playing during a call without turning your microphone off (piece B) | half a day |
| 6 | The copy in reports; before strangers join | half a day |

Tests feed the recorder generated sound; none opens a microphone.

**Slice 3 as built, where the plan left it open:**
- One voice message at a time in the whole app. It belongs to the channel or thread it was begun
  in: going elsewhere stops the recording and keeps it there.
- Undo Send holds it in the app's memory, before any upload, rather than in the outbox as text.
  Whatever goes wrong brings it back to the composer with its caption, to try again.
- It goes without files or a GIF, and can't be scheduled.
- A call is kept quiet on this device only (client-core's `call/quiet.rs`): your own mute and
  deafen aren't touched and nothing goes to the server, so others don't see you as muted or
  deafened. What you change meanwhile, or another room you join or are moved to, counts once
  it's over. Listening to your own recording turns only your microphone off. In a call the
  microphone opens 150 ms after your press, while the call's last sound fades.
- The missed call sound is the price, with headphones too. Look again when people ask for it, or
  when the recorder can cancel echo.
- A window wholly behind another app's counts as out of sight. Where the system doesn't say that
  a window is covered, or that the screen locks (Linux), only the other rules hold.
- When a recording ends by itself, Play has the keyboard, so an Enter meant for Stop sends
  nothing. One left in another channel, or in one you lost, can be deleted from anywhere:
  recording again asks.
- The first time, macOS asks about the microphone. Until it's answered nothing opens, no call
  goes quiet and no time runs; Stop, Escape and Delete end the wait, and so does going out of
  sight. Allowed, it records, unless the button was let go meanwhile, as answering with the
  mouse takes: then it asks for another press. A no is said with where to change it, as for the
  camera. Windows and Linux have no such question: there the microphone opens or fails, and a no
  from the system is told in the same words where we can tell it from other failures.
- A microphone that gives nothing at all for 5 seconds, not even silence, is closed. One that
  hangs in opening is given up after 6 seconds, or 1 second after Stop; opened, it has as long
  again for its first sound. One that hangs in closing isn't waited for beyond 2 seconds. If
  recording itself fails, what was said before is kept where it can be. Each time the call hears
  you again, and a line says what happened; if you deleted it, only that the microphone didn't
  close, if it didn't. What still opens later records nothing and is closed at once. One that
  never closes may keep the system's microphone light on until you quit; no other recording
  starts while one is stuck.
- What the system ends (Quit in the Dock's menu, shutting down) can't ask first.

**Slice 4 as built, where the plan left it open:**
- One thing plays at a time in the whole app, your unsent recording included. Recording stops
  it, and while you record nothing starts. The next voice message doesn't start by itself.
- It's downloaded when you press Play, not before, and kept as any file is. The download can be
  stopped. One that fails says so, to try again; one that is damaged says that instead, and can
  be saved. A packet that fails to decode plays as silence of the length it states.
- Stopping keeps your place until you quit. The dot goes when the first of it sounds. Dot and
  speed are this device's: another device of yours still shows the dot. Look again if people
  use two at once and mind it; it would need the server to store that you listened.
- Our own time-stretching rather than a new dependency: 200 lines, good for speech, less so for
  music at 2×.
- **In a call** your microphone is off to the call while one plays and for 300 ms after, while
  its last sound is in the air, and the message says so. It costs you being heard meanwhile;
  piece B removes that.
- However playing ends, your microphone comes back: also when the speakers take no sound for 3
  seconds, never finish opening, or playing itself fails. Time asleep doesn't count.
- A jump and a stop fade within 5 ms, so they don't click.
- No more than the size limit is downloaded, whatever size the server states.
- **Not solved here:** the file of a voice message that's deleted, whose sender you block or whose
  channel you lose stays on your disk until you sign out, as every downloaded file does. It stops
  playing, but isn't removed. That is a task of its own, for all files.
- Keys: Space on a message plays it, Left and Right on the waveform move five seconds, Home and
  End go to its ends. Moving in one that's stopped doesn't play it.
- An app that didn't know voice messages kept them as plain files. Once updated (cache v35) it
  fetches the channels that hold one again.

## What the three plans share, and the order

| | Piece | Voice messages | Soundboard | Side talk |
|---|---|---|---|---|
| A | Opus files: bridge, container, server check | makes it | uses it | |
| B | **Our own sound inside the call's mixer**, as one more source in `PlayoutMixer` (`playout_processing.cpp`, from #365), so echo cancellation knows about it | makes it | needs it | |
| C | A volume per person after the leveller, where #365 left room for it | | turning sounds down | quieter room while someone talks aside |
| D | "May they speak now?": `voice/rights.rs` on `feat/voice-host` covers time-outs, mutes, lockdowns | | asks it | asks it |

**Order: voice messages, then the soundboard, then side talk.** The soundboard is mostly A and B
used again. Side talk shares least, needs `voice.host.v1` finished in the app, and has the one
open technical risk; its first slice, a half-day trial, can run any time. #365 is merged. `feat/voice-host` must
land before the other two start, and `feat/quick-capture` before slice 3 here.

## Questions for the founder

1. **Should the sender see that you've played it?** (a) No, only you see the dot. (b) Yes, for
   everyone. (c) Each person chooses. *Pick: (a)*, calm and private. It costs "did you hear it?"
   messages; (b) or (c) is about a day more and a new thing we store about people.
2. **Soundboard before side talk?** Your list has them the other way round. (a) Soundboard
   first. (b) Your order. *Pick: (a)*, for the reuse above. It costs waiting about four
   days longer for side talk.

**Decided here:** 5 minutes, 32 kbit/s, never sent by letting go, in memory only.

[opus]: https://wiki.xiph.org/Opus_Recommended_Settings
[ogg]: https://www.rfc-editor.org/rfc/rfc7845
