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

1. In a voice room, open **Sounds** from the call buttons and click one, or type and press Enter.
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
  or record one with the voice-message recorder. The app makes the Opus file. We'll read Ogg Opus
  and WAV ourselves; **nothing in the tree reads MP3** (question 1).
- **Who may add:** those who may add emoji (`Power::ManageEmoji`: owner and admins today;
  "Add emoji and stickers" in the roles plan). Whoever added a sound can delete it.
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
- Whoever added a sound can remove it as long as they're in the workspace, but not rename it
  once they may not add any more: a name is something new for everyone to read.
- "One at a time" holds until the sound playing is over, by the length the server read. Leaving
  and coming back doesn't start a room's minute over.
- A press counts for 10 seconds even when it's refused, or trying would be free. Only having had
  to wait for someone else's sound gives the turn back, once in those 10 seconds.
- The frame carries no time, so an app measures "over a second late" from when it came. If
  connections that catch up turn out to play old sounds, the frame needs the server's time.
- `soundboard.v1` is in `SERVER_ONLY_FEATURES` until slice 2: no app names it before it can
  even a sound out and mute it.

**Tests:** a full-scale square wave and a whisper-quiet clip end at the same loudness; two presses
at once give one sound; someone muted for everyone is refused; a blocked pair gets no frame.

## Questions for the founder

1. **May people add MP3 files?** Most sounds people have are MP3. (a) Yes, with the `symphonia`
   crate (MPL-2.0, a licence we already allow; its size in the app isn't measured). (b) Only WAV, Ogg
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
