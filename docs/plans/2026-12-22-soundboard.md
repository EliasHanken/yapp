# Soundboard

Founder's pick, 2026-12-22: short sounds anyone in a call can play, fun for friends and
bearable for everyone else. Our code was read on main at e324f46f and on `feat/voice-host`
(unfinished). **To verify** marks what wasn't tried. It's built from pieces made for
[voice messages](2026-12-22-voice-messages.md#what-the-three-plans-share-and-the-order),
where the order of the three is explained.

## What you do and see

```
 Sounds in Friends                      [search]      Ada  ♪ Airhorn
 [Airhorn] [Drum roll] [Sad trombone]                 Bo   (speaking)
 [Bo's laugh] [+ Add]        next in 4 s
 ───────────────────────────────────────────
 Volume for me ▂▃▅▁   [ ] Mute all sounds
```

1. In a voice room, open **Play a sound…** in the call bar's More and click one, or type and press Enter.
2. Everyone in the call hears it, and sees who played what beside that person for 3 seconds.
3. **Too much?** "Mute all sounds" is right there, and "Mute Ada's sounds" is in Ada's menu.
   Nobody is told that you muted them.

**Goals:** a joke lands within half a second; whoever is annoyed fixes it in one click.
**Left out:** one-to-one and group calls (no workspace to own the sounds), songs, a shared library.
**A failure if** people leave calls because of it, or one sound is ever louder than the voices.

## Ways to build it

| Way | Verdict |
|---|---|
| **Our server says "Ada played this", and each app plays its own copy** | **Picked.** Muting, volume and loudness are decided by the listener; the server counts how often; no audio is sent |
| Mix it into the player's microphone | No. The listener can't mute it apart from the voice, noise suppression eats it, and "equally loud" would treat it as speech |
| A second track from the player | Any changed app could play anything, at any length and loudness |

The cost of the first: people hear it a moment apart, by their delay to the server.

## Bearable by design

| Rule | Value | Who holds it |
|---|---|---|
| Length | 5 s at most | Server, when it's added |
| How often, per person | One every 10 s | Server |
| How often, per room | One at a time, six a minute | Server |
| How loud | About 6 dB under the voices, which #365 evens out to −22 dBFS, with peaks held at −10 | Each listener's app, measured from the sound itself, so a file made loud plays no louder |
| Your own | Volume (down only), mute all, mute one person | Your device; kept there |
| Deafened | Silent | Your app |

**Who may play:** whoever may speak in the room now (`voice/rights.rs`), so someone timed out,
muted for everyone or caught in a lockdown can't. Someone who has only muted themselves can.
When custom roles come, a channel's "speak" covers it.
Between two people with a **block**, neither hears the other's sounds.
**Workspace:** owner and admins can turn the soundboard off (question 3).

## How it works

- **The sounds** belong to a workspace, like custom emoji (`custom_emoji.rs`): a name, an optional
  emoji, who added it. At most 30. Ogg Opus, mono, 64 kbit/s: 40 KB for 5 seconds, so a workspace
  takes about 1.2 MB. The server checks format and real length with `crates/ogg-opus`.
- **Protocol, `soundboard.v1`:** list, add, rename and delete under
  `/v1/workspaces/{id}/sounds`; `POST /v1/voice/sound {sound_id}` from the device holding the
  seat, for a sound of that room's workspace; the frame `voice.sound {channel_id, by, sound_id}`
  goes only to devices holding a seat there that know the feature, as voice pings do. Older apps
  hear nothing. Limits are counted before anything is looked up.
- **App:** fetches the sounds on joining a room, not when one is played. A sound that comes over a
  second late is shown and not played.
- **Playing goes through the call's own mixer** (piece B): `PlayoutMixer` gets a source of ours.
  YAPP's own cues use a separate output (`sounds/output.rs`), which echo cancellation knows
  nothing about. Fine for a blip, but a soundboard over speakers would come back through every
  microphone. **To verify:** that the mixer runs when you're alone in a room; if not, that one case
  uses the separate output.

## Adding sounds, and the rights to them

- **Add** by picking a file, cutting out up to 5 seconds and hearing it at the loudness others will;
  or record one with the voice-message recorder. The app makes the Opus file. We read Ogg Opus
  and WAV ourselves, MP3 and Ogg Vorbis with `symphonia` (question 1).
- **Who may add:** those who may add emoji (`Power::ManageEmoji`: owner and admins today;
  "Add emoji and stickers" in the roles plan). Whoever added a sound can delete it while
  they may add them.
  *As built on custom roles:* the switch reads "Add emoji, stickers and sounds", and as with
  those it changes your own and those of people below you; whoever manages the workspace, any.
  Someone who may not add them any more can't delete theirs either.
- **Rights:** most famous clips belong to someone. When adding: "I made this, or I'm allowed to
  share it here", unticked, with the adder's name kept on the sound. YAPP ships only a few of
  its own, made by `tools/sounds`.
- **Taking down:** every sound has **Report**, to the server's admins through the report queue we
  have, and they can remove it. EU law requires hosting services to have such a way to give notice
  ([Regulation 2022/2065, article 16][dsa]). A sound removed stops at once and leaves people's
  devices the next time their app reads the list. This isn't legal advice: have a lawyer look
  before strangers join the public server.

## Privacy, accessibility, offline

- Who played what is shown in the call and **not stored**. Adding and deleting is in the audit log.
- Only members can list or fetch the sounds. "It's my voice" is one of the reasons in Report.
- **Sudden noise is hard on some people**, so "Mute all sounds" is kept between calls, and
  Settings › Sounds has it too. The name beside the player is the version for those who can't
  hear; screen readers hear "Ada played Airhorn" only if turned on, or it would talk over the call.
- Offline or reconnecting: the panel is greyed out.

## Slices

| # | What | Size |
|---|---|---|
| 1 | Server: sounds, checks, limits, frame, threat-model row | 1 day |
| 2 | Playing in a call: fetch, loudness, piece B, mute all, mute one | 1 day |
| 3 | The panel, who played what, keyboard | 1 day |
| 4 | Adding: cut, hear, record, rights line; Report; our starter sounds | 1 day |

It needs slice 1 of voice messages (piece A), and piece B from its slice 5, or builds B itself.
**Slice 1 as built, where the plan left it open** (`crates/protocol/src/soundboard.rs` has the
routes):
- The switch is `soundboard` on a workspace, its owner's and admins'. Off stops playing; the
  sounds stay, and can be added and tidied up before it's turned on.
- A sound may be 64 KB, a little over the 40 of 5 seconds at 64 kbit/s, as a short one can go
  over its rate. Its emoji is a standard one: a custom one could be removed under it.
- Whoever added a sound can rename and remove it as long as they may add them; once they've
  lost that right, they can do neither (see "Who may add" above).
- "One at a time" holds until the sound playing is over, by the length the server read. Leaving
  and coming back doesn't start a room's minute over.
- A press counts for 10 seconds even when it's refused, or trying would be free. Only having had
  to wait for someone else's sound gives the turn back, once in those 10 seconds.
- The frame carries no time, so an app measures "over a second late" from when it came. If
  connections that catch up turn out to play old sounds, the frame needs the server's time.
- No app names `soundboard.v1` before it can even a sound out and mute it: slice 2.

**Slice 2 as built:**
- The core (`crates/client-core/src/soundboard.rs`) decides what plays: it keeps the files of
  your call's workspace in memory, only while you're in the call and want to hear any. The
  engine (`crates/media-livekit/src/soundboard/`) decides how.
- Every sound is measured where it's loud, as voices are, and brought to -28 dBFS: 6 dB under
  what voices are evened to. One that's mostly peak, such as a clap, stops at a peak of
  -10 dBFS and is quieter, and so is one with a short burst in something quieter: no 50 ms
  block it's measured in is more than 3 dB over the rest's -28. A burst that's shorter, or
  falls across two blocks, is louder than that for its moment, up to the same peak.
  Frequencies aren't weighed, so a shrill sound seems louder
  at the same number. Your volume only goes down from there.
- "Over a second late" goes for all of it until the call is given the sound: fetching it, and
  waiting for a call that is still connecting.
- It goes into the call's mix through a source of our own there (`PlayoutSourceSlot`,
  `third_party/README.md`).
- **Alone in a room the mixer doesn't run,** as libwebrtc plays out only while it receives a
  track. The app then plays the sound on the speakers itself, as voice messages do. Someone in
  the room without a microphone doesn't make a track, so echo isn't cancelled between the two
  of you then. A sound playing as the last person leaves is cut off.
- A sound stops when you turn sounds off, deafen, start recording a voice message, mute or
  block its player, or leave; when its player leaves or is put out; when the next one
  starts; and when it's removed.
- "Mute all" and the volume are in Settings › Sounds, muting one person in their menu while
  they're in your call. All are kept on the device, and nobody is told.
- To check with real speakers: that a sound doesn't come back through the microphone, and
  that the first one in a call, where nobody has spoken yet, does no harm. It may move the
  mix to 48 kHz, which would have echo cancellation start over.

**Slice 3 as built** (`apps/desktop-gpui/src/soundboard.rs`):
- **Play a sound…** is in the call bar's More, on ⌘⇧P (Ctrl+Shift+P; ⌘⇧S shares your screen),
  and in ⌘K as "Play a sound to your call". From elsewhere in the app the last two go to the
  call first. Where the workspace has sounds off, in a conversation's call and on an older
  server it's in none of them. The panel hangs from More, and gives the keys back to it.
- The panel is a list, not the grid drawn above: names are never cut, and ↑ ↓ Enter work as
  in the app's other lists. The keys stay in the search field, and the panel stays open for
  the next sound. Escape, a click elsewhere or leaving the call closes it.
- While another sound plays, for 10 seconds after your own and while reconnecting, the list is
  grey, with "Next in 4 s" at the top. The app works that out itself; the server decides.
- Someone who may not speak sees why in place of the list, and can still turn sounds down or
  off: they hear them too.
- Who played what shows for 3 seconds beside them: on their tile, in the folded call and in
  the voice list. It shows with sounds off or deafened too, but not of someone you've muted
  or blocked. A screen reader reads it with the person, and never speaks up by itself.
- Not built: announcing each sound to screen readers for those who want it. It needs a
  setting of its own.
- An Enter held too long on it in ⌘K plays nothing: it counts once, as everywhere in the app
  (`keys/held.rs`). On Linux with X11 that's tested, not tried on a real one.

**Slice 4, its first part as built** (`apps/desktop-gpui/src/running/sounds.rs`,
`crates/media-livekit/src/soundboard/original.rs`). Recording one, Report and our starter sounds
are its second part.
- **Run › Sounds**, beside Emoji, for whoever may add emoji or manages the workspace: the switch,
  and the sounds with who added each. Hearing one there is for you alone, on your speakers, as
  loud as everyone else hears it; a call you're in doesn't hear you until the last of it has left
  the speakers. Changing one is its name and emoji. Deleting asks first, as with emoji: there's no undo, as the server keeps
  no copy.
- **Adding is a page inside Sounds** ("[‹] Sounds / Add a sound"), not a window of its own.
  "Add a sound…" in the call's panel leads there.
- **Files:** WAV (8 to 32 bits), Ogg Vorbis (both up to 8 channels, 8 to 192 kHz), MP3, and Ogg
  Opus of one or two channels, up to 64 MB and 5 minutes. Anything else is turned down in words
  that say what it is.
- **MP3 and Vorbis** (`soundboard/elsewhere/`) go through `symphonia`'s two decoders and its MP3
  frame reader, in the app only; the server takes our own Ogg Opus and nothing else. Tags,
  at the start or the end, are stepped over, not read; Ogg pages go through our own reader.
  Decoding has its own thread: a panic there is a damaged file, not a crash to report, and after
  20 seconds it's given up. An MP3 that was cut off plays
  what is there; an Ogg file must be whole, as with Opus.
- **The part** is where it starts and how long it is, in tenths of a second: two sliders, the
  first over the file's drawing. In a file of minutes the pointer is coarse; the keys aren't:
  Page Up and Page Down go a tenth of the file (half a second to ten), and a second of the
  length. Where the file doesn't go on for as long as the part is, a later start cuts from its
  front, and an earlier one gives that back.
- **Another file** that can't be used changes nothing: the one there is stays, as it was cut, and
  the reason is said under the button, which is off while a file is being read.
- **What is sent** is always a file the app makes of that part: nothing of the original's name or
  tags is in it. The name offered is the file's, to change before it's added. With another file it
  becomes that one's, unless you typed one.
- **Leaving one half made** asks once, whichever way: Back, Cancel, Escape, a click outside.
  While it's being sent that gives it up. With the emoji picker open, Escape closes only that.
- The emoji is picked in the picker reactions use, with standard ones only: one of the
  workspace's own could be deleted under the sound.

**To walk on screen,** in both themes and in the narrowest window (560 points):
1. In a voice room with sounds on: ⌘⇧P, type part of a name, Enter. The name shows beside you
   for 3 seconds, and the count at the top runs down from 10.
2. ↑ ↓ past the end of a list long enough to scroll; Tab to the volume and "Mute all"; Escape,
   and typing goes on in the message box.
3. More › Play a sound…, with the mouse and with the keys only. A click elsewhere closes it, and
   so does one on More, which then shows its menu.
4. From a text channel: ⌘⇧P goes to the call. With a share enlarged, the panel opens upwards
   from the bar under it.
5. The other person's name shows on their tile, with the call folded, in the voice list and
   on their camera.
6. Turn the soundboard off as an admin while someone has the panel open: the panel goes, and
   its row in More.
7. Mute someone as a moderator: their panel says why, with the volume still there.
8. A right-click on someone, then the arrow keys and Enter, in the voice list.
9. Run › Sounds as the owner: turn it on, Add a sound…, choose a WAV, and with the keys only move
   both sliders, hear it, name it, pick an emoji, tick the line, add. It's in the list, and in the
   call's panel.
10. The same from "Add a sound…" in the call's panel, with someone else in the call: they hear
    neither the sound you try nor you while it plays.
11. Leave one half made, each way out; Escape with the emoji picker open; and unmute in a call
    while you try one.
12. A photo renamed `.wav`, a file of ten minutes: each says why not, and after a good
    file, that one stays with its part.
13. Add one from an MP3 out of your music, with a cover, and one from an `.ogg` another program
    made: each begins where it does in a music player.
14. Hear one in the list, and in a call: as loud both times. Change its name, then delete it while
    someone has the panel open.

The app picks files by itself with `YAPP_TEST_PICK=/a.wav:/b.mp3` (docs/running.md): one of them
each time it's asked, in turn. With `YAPP_TEST_MICROPHONE=1` too nothing is heard, and the rest
goes as it does with speakers.

**Tests:** a full-scale square wave and a whisper-quiet clip end at the same loudness; two presses
at once give one sound; someone muted for everyone is refused; a blocked pair gets no frame.

**Accepted, as it's rare:** while nobody else in the call sends sound, one you play goes to your
speakers past the call's mixer, so without headphones your open microphone picks it up, and
someone listening without a microphone hears it that way, also with sounds off, or with yours
muted or blocked.
Accepted too: when the last call is still being left as the next begins, and someone has only
just arrived there, a sound played in that moment can be cut off.

## Questions for the founder

1. **May people add MP3 files?** *Answered 2026-12-24: (a), Ogg Vorbis too.* Most sounds people
   have are MP3. (a) Yes, with the `symphonia` crate (MPL-2.0, a licence we already allow). (b) Only WAV, Ogg
   Opus and recording. *Pick: (a)*, or adding will feel broken. It costs a dependency that reads
   strangers' files, on the adder's own device only.
2. **Who may add sounds?** (a) Those who may add emoji: owner and admins until custom roles come.
   (b) Every member. *Pick: (a)*, for the rights and the taste. In a small group of friends it
   costs asking the owner.
3. **Where is it on from the start?** (a) New workspaces from the Friends and Gaming templates, as
   with "everyone may move people"; off elsewhere, a switch for admins. (b) Everywhere. (c) Nowhere.
   *Pick: (a)*. Existing workspaces must turn it on, so some won't notice it.

**Decided here:** the limits in the table, 30 sounds, workspace rooms only.

[dsa]: https://eur-lex.europa.eu/legal-content/EN/TXT/HTML/?uri=CELEX:32022R2065
