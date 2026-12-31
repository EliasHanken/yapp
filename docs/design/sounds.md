# Sounds

YAPP's sounds should be easy to recognise after a day and still pleasant after a month.
This is the starter set: synthesized by our own script, so anyone can change and rebuild
it, and so we can replace it later (for example with a set made in a DAW) without
touching the app.

- Listen: open [`sounds-preview.html`](sounds-preview.html) in a browser.
- Rebuild: `python3 tools/sounds/generate.py` (standard library only). It writes
  `apps/desktop-gpui/assets/sounds/*.wav`, the preview page, and prints the measurements
  below. `--check` fails if a committed file differs from what the script makes.
- Tests: `cd tools/sounds && python3 -m unittest`.

## Principles

What the research below agrees on, and what we take from it.

1. **Silence is the default.** Sound only for things that happen to you while you may not
   be looking (a call, someone joining, a mention while the app is in the background) or
   that confirm an action with no other feedback at the moment you need it (mute while
   talking). Never for ordinary clicks or typing. Every sound can be turned off.
2. **The more often it plays, the quieter and shorter it is.** UI blips are 200–460 ms;
   the message sound is the quietest of all. The ring is the only long, loud one, and it
   plays only when someone actively calls you.
3. **Crisp, not startling.** Each note starts with a mallet's hit: a 2.5 ms attack and a
   few milliseconds of noise in the presence range. That is defined, but never a
   one-sample click; nothing reaches a tenth of its peak in the first half millisecond.
   Startle comes from a sudden rise to a *loud* level. Our sounds are quiet (−18 to
   −26 LUFS), and the app fades the ring in over its first two loops.
4. **Warm body, clear edge, nothing piercing.** One wooden-mallet timbre (marimba-like),
   with fundamentals between 165 and 590 Hz, so most energy sits in the 150–400 Hz body.
   Short-lived upper harmonics and the hit give presence (2–5 kHz). The family EQ dips
   6–10 kHz and softens the air above. Energy spread across harmonics also helps people
   with high-frequency hearing loss and small laptop speakers. No square waves, no buzz,
   no beating partials.
5. **Tell them apart by rhythm and direction first.** Up means arriving or turning on;
   down means leaving or turning off. Different sounds have different numbers of notes
   and different registers, not just different pitches.
6. **Level-matched.** Every sound is normalized to a loudness target, so none jumps out.
7. **Never rely on sound alone.** Every sound has a visible counterpart in the app (the
   ring card, the participant list, the mute icon, the unread badge).

## The family

Everything is in **D major pentatonic** (D E F# A B), which has no semitone clashes: two
sounds that overlap still agree. The motif is the rising **A–D–F#**, a fourth then a major
third, played on one timbre. The ring states it; joining plays it up; leaving plays it
down; someone else joining plays its last two notes; being moved goes down and, after a
breath, up again. Mute and deafen use their own
interval (E–B, a fourth) so they read as "controls", not "people".

The timbre (`tools/sounds/synth.py`) is a wooden mallet. It has six harmonic partials
(1, 2, 3, 4, 6, 8) and a noise hit:
- **1:** the fundamental, the body.
- **2 and 3:** round it out.
- **4:** the marimba's tuned overtone, gone within tens of milliseconds, which reads as wood rather than metal.
- **6 and 8:** a short edge in the presence range, dying four to five times faster than the body.
- **The hit:** 6 ms of seeded noise, band-limited to 1.2–4.5 kHz, with a 1.5 ms ramp.

All partials are whole multiples, so nothing beats. Each note decays with a time
constant of a fifth of its length, so it rings out briefly.

**Revision, 2026-12-15.** The founder's feedback on the first set was "chimy", "almost
like a high-pass filter", "more crisp", "proper EQ". In response:
- The register moved down an octave, into the body range.
- The 4-cent shimmer partial went, and the long glassy ring-out became a short wooden one.
- The mallet hit was added.
- The family EQ below was added.

The band numbers (in the spectral balance table further down) show it:

| Band share, dB | First set: ring / join / message | Now: ring / join / message |
|---|---|---|
| Body (150–400 Hz) | −13 / −11 / −32 | **−1 / −1 / −9** |
| Mid (400 Hz–2 kHz) | 0 / 0 / 0 | −6 / −6 / −1 |
| Presence (2–5 kHz) | −27 / −28 / −17 | **−21 / −21 / −20** |
| Harsh (5–10 kHz) | −48 / −50 / −34 | −43 / −43 / −32 |
| Air (above 10 kHz) | −76 / −78 / −60 | −69 / −66 / −59 |

## EQ

Every sound runs through one **family EQ** after synthesis, then normalization
(`tools/sounds/eq.py`, Robert Bristow-Johnson's Audio EQ Cookbook biquads). A sound may
change a stage; it never adds one. To match it in a DAW, use a parametric EQ with these
settings:

| Stage | Type | Frequency | Gain | Q / slope | Why |
|---|---|---|---|---|---|
| Low cut | High-pass, 12 dB/oct | 80 Hz | | Q 0.71 | Rumble only; the body is untouched |
| Body | Peak | 250 Hz | +1.5 dB | Q 0.8 | Low-mid weight small speakers lose first |
| Presence | Peak | 3.2 kHz | +4 dB | Q 0.9 | Crispness, where the ear is most sensitive |
| De-harsh | Peak | 7.5 kHz | −3 dB | Q 1.4 | Where synthesized overtones pierce |
| Air | High shelf | 10 kHz | −2 dB | slope 0.7 | Softens anything that sizzles |

The per-sound changes:
- `ring_incoming`: de-harsh −4 dB, because it repeats.
- `message`: de-harsh −5 dB and its upper partials at 70%, because it is the highest sound.

**Spectral balance check.** `analysis.bands` measures each band's share of a sound's
energy, using 4th-order Butterworth band filters:
- rumble: below 80 Hz;
- low: 80–150 Hz;
- body: 150–400 Hz;
- mid: 400 Hz–2 kHz;
- presence: 2–5 kHz;
- harsh: 5–10 kHz;
- air: above 10 kHz.

The tests fail a sound that is:
- **thin:** body below −10 dB (−20 for `message`);
- **dull:** presence below −36 dB;
- **piercing:** 5–10 kHz above −30 dB;
- **rumbly:** below 80 Hz above −25 dB.

## The set

| Sound | For | Character |
|---|---|---|
| `ring_incoming` | Someone is calling you. Loops while it rings. | The motif twice on the wooden mallet: A–D–F#, then an answering D–F#. |
| `ring_outgoing` | You are calling; it's ringing on their side. Loops. | One soft, low A+D chord per loop. Patient, clearly not the incoming ring. |
| `join_self` | You joined voice or a call. | A–D–F# up, quick. |
| `leave_self` | You left voice, or your call ended. | F#–D–A down, slower, darker. |
| `moved` | Someone moved you to another voice room. | D–A down, a breath, then D–F# up: out and in again. |
| `join_other` | Someone joined your call (one per burst). | D–F# up, lighter. |
| `leave_other` | Someone left your call. | F#–D down. |
| `mute` | You muted your microphone. | Short damped step down a fourth (E–B). |
| `unmute` | You unmuted. | The same step up, a little brighter. |
| `deafen` | You deafened. | Mute's step plus a third note an octave down. |
| `undeafen` | You undeafened. | Deafen reversed. |
| `call_ended` | Someone declined your call, or nobody answered it. | Two low, slow notes down (B–F#), below the motif. |
| `message` | A mention or DM while YAPP isn't focused. | A quiet A–D pair, like a wooden bar tapped twice. |

### The ring over time

A ring that repeats every 2–3 s for half a minute is where most apps get annoying. The
app plays `ring_incoming` on this schedule (the preview page has a button that does the
same):

| Since the ring started | Loop period | Level |
|---|---|---|
| 0–15 s | 3.0 s (1.35 s sound, 1.65 s rest) | 0 dB (the first two loops fade in: −6, −3 dB) |
| 15–30 s | 4.5 s | −3 dB |
| after 30 s | 6.0 s | −6 dB |

It stops at once on accept, decline or the call ending. The caller's `ring_outgoing` loops
every 3 s at a quieter level throughout: the caller is looking at the app already.

## In the app

`apps/desktop-gpui/src/sounds/` plays the set. What plays when:

| Moment | Sound |
|---|---|
| A call starts ringing you (any number of calls: one ring) | `ring_incoming`, looping; stops at once on answer, decline, or the call ending |
| You start a call in a conversation, alone in it | `ring_outgoing` once you've been alone for 1.5 s (a ring you answered can stop before the others show up), looping until someone joins, everyone declines, you leave, or 30 s from joining |
| You join voice or a call (or go to another room) | `join_self` |
| Someone moves you to another voice room | `moved`, instead of `join_self` |
| You leave | `leave_self` |
| Someone joins or leaves your call | `join_other` / `leave_other`, one per burst (1.2 s), never in the 1.5 s after your own join (those people were already there) |
| You mute, unmute, deafen, undeafen | `mute` / `unmute` / `deafen` / `undeafen` (deafen wins when both change) |
| Your call doesn't hear you since you asked a bot aloud, and nobody saw you let go (another window, the lock screen, ⌘) | `mute`, once, and outside YAPP a notification |
| Someone declines while you're still alone in your call; nobody answered in 30 s | `call_ended` |
| A direct message (in a conversation you haven't muted) or a mention, while YAPP isn't the focused window | `message`, one per burst |

- Opening the app doesn't announce what was already so: the voice room you're in and
  the people in it make no sound. A call that is ringing you when the app connects does
  ring, because you can still answer it.
- A network blip says nothing about people. While offline, who's in the call is
  unknown, so nobody "leaves", and the first snapshot after reconnecting is a fresh
  baseline. Someone who left meanwhile makes no sound.
- **Do Not Disturb** silences `ring_incoming`, `message` and `moved` (things that come to
  you unasked); the ring card and the notice of a move still show. Going Do Not Disturb stops a ring already going.
  Your own actions still sound.
- **Settings → This device → Sounds**: on or off, a volume (Quiet, Low, Medium, Full:
  25/50/75/100, applied squared so the steps sound even), and on/off for four groups
  (calls, people in your call, your voice, messages). Kept per device.
- **A move you can't hear.** When someone moves you while another app is in front,
  `moved` is what tells you before your microphone opens in the new room. If it can't be
  heard (sounds or "Your voice" off, volume at nothing, deafened, Do Not Disturb), you
  arrive muted and unmute yourself.
- **Speakers:** sounds go to the speakers picked for calls, found by name; when that
  pick isn't connected, or the name isn't found, the system default.
- The output stream opens only while something plays and closes 3 s after, so an idle
  app holds no audio device. `YAPP_SOUNDS=off` silences the app (development).
- Playback is [cpal](https://crates.io/crates/cpal) (Apache-2.0) with our own WAV reader
  and mixer: no decoders.

## Loudness and format

- **Format:** 48 kHz, 16-bit, mono WAV (PCM), TPDF-dithered with a fixed seed so rebuilds
  are byte-identical.
- **Loudness:** measured with ITU-R BS.1770 K-weighting and its gates, but over 100 ms
  blocks instead of 400 ms because most of these sounds are shorter than one 400 ms block.
  Targets: UI blips −20 LUFS; someone else joining or leaving −22; call ended −21; incoming
  ring −18 (it has to reach you across a room), as is being moved (your microphone opens
  soon after); outgoing ring −23; message −26.
- **Peaks:** at most −1 dBTP (true peak, 4× oversampled). In practice every sound peaks
  between −4 and −15 dBFS, so there is room to raise the whole set if it proves too quiet.
- **Edges:** each file starts and ends on an exact zero sample, and nothing reaches a tenth
  of its peak in the first or last half millisecond (no clicks).
- **Total size:** 583 KiB for 13 files.

Measured by `generate.py` (no sound was played to check these):

| Sound | Length | Loudness | Sample peak | True peak | First / last sample | Clicks |
|---|---|---|---|---|---|---|
| `ring_incoming` | 1350 ms | -18.0 LUFS | -3.8 dBFS | -3.8 dBTP | 0 / 0 | none |
| `ring_outgoing` | 580 ms | -23.0 LUFS | -7.5 dBFS | -7.5 dBTP | 0 / 0 | none |
| `join_self` | 430 ms | -20.0 LUFS | -6.7 dBFS | -6.7 dBTP | 0 / 0 | none |
| `leave_self` | 470 ms | -20.0 LUFS | -7.4 dBFS | -7.4 dBTP | 0 / 0 | none |
| `moved` | 690 ms | -18.0 LUFS | -3.6 dBFS | -3.6 dBTP | 0 / 0 | none |
| `join_other` | 330 ms | -22.0 LUFS | -8.6 dBFS | -8.6 dBTP | 0 / 0 | none |
| `leave_other` | 330 ms | -22.0 LUFS | -9.3 dBFS | -9.3 dBTP | 0 / 0 | none |
| `mute` | 230 ms | -20.0 LUFS | -7.5 dBFS | -7.5 dBTP | 0 / 0 | none |
| `unmute` | 230 ms | -20.0 LUFS | -7.9 dBFS | -7.9 dBTP | 0 / 0 | none |
| `deafen` | 330 ms | -20.0 LUFS | -8.0 dBFS | -8.0 dBTP | 0 / 0 | none |
| `undeafen` | 330 ms | -20.0 LUFS | -8.1 dBFS | -8.1 dBTP | 0 / 0 | none |
| `call_ended` | 570 ms | -21.0 LUFS | -7.3 dBFS | -7.3 dBTP | 0 / 0 | none |
| `message` | 340 ms | -26.0 LUFS | -14.2 dBFS | -14.2 dBTP | 0 / 0 | none |

Spectral balance: each band's share of the sound's energy, in dB.

| Sound | rumble | low | body | mid | presence | harsh | air |
|---|---|---|---|---|---|---|---|
| `ring_incoming` | -38 | -21 | -1 | -6 | -21 | -43 | -69 |
| `ring_outgoing` | -35 | -15 | -0 | -12 | -28 | -56 | -81 |
| `join_self` | -36 | -19 | -1 | -6 | -21 | -43 | -66 |
| `leave_self` | -34 | -16 | -1 | -9 | -26 | -46 | -68 |
| `moved` | -36 | -18 | -1 | -7 | -22 | -43 | -67 |
| `join_other` | -38 | -25 | -2 | -5 | -21 | -42 | -66 |
| `leave_other` | -38 | -23 | -1 | -7 | -24 | -45 | -67 |
| `mute` | -35 | -18 | -1 | -10 | -29 | -46 | -66 |
| `unmute` | -36 | -20 | -1 | -8 | -23 | -44 | -66 |
| `deafen` | -27 | -8 | -1 | -12 | -31 | -46 | -66 |
| `undeafen` | -29 | -11 | -1 | -9 | -23 | -45 | -66 |
| `call_ended` | -29 | -9 | -1 | -16 | -35 | -56 | -76 |
| `message` | -50 | -38 | -9 | -1 | -20 | -32 | -59 |

## Provenance

Every sound is synthesized from sine waves by `tools/sounds/`; no samples, recordings or
third-party sound files are used, and none were imitated. The set is part of YAPP under
the repository's licence. If a later set uses third-party material, it must be CC0 (or
otherwise allowed by ADR-0001) and credited here.

## Replacing the set

A new set (from Ableton, say) only has to keep the file names, the format above, and the
loudness targets. Run the files through the same measurements (`analysis.py` reads WAVs)
before committing them, and keep the ring under 2 s per loop.

## Sources

- Brewster, Wright, Edwards: [guidelines for creating earcons](https://www.dcs.gla.ac.uk/~stephen/earcon_guidelines.shtml)
  (timbre, register and rhythm first; pitches 125 Hz–5 kHz; notes no shorter than about
  80 ms, or 30 ms in one- or two-note earcons; accent the first note, lengthen the last;
  keep intensity in a narrow range). Also Brewster's
  [CHI '93 paper](https://www.dcs.gla.ac.uk/~stephen/papers/CHI93.PDF) and the
  [earcon](https://en.wikipedia.org/wiki/Earcon) overview (Blattner et al., 1989).
- Material Design: [applying sound to UI](https://m2.material.io/design/sound/applying-sound-to-ui.html)
  and [sound choreography](https://m2.material.io/design/sound/sound-choreography.html)
  (a hierarchy of sounds; frequent sounds shorter than rare ones; silence matters).
- Google: [earcons in conversation design](https://developers.google.com/assistant/conversation-design/earcons)
  (keep the set small and distinct; each earcon must be learned) and
  [Android earcon guidance](https://developer.android.com/design/ui/ai-glasses/guides/interaction/earcons)
  (don't mimic system sounds).
- Apple: [WWDC17 "Designing Sound"](https://developer.apple.com/videos/play/wwdc2017/803)
  (short notification sounds, no dead air, one source palette for a family, UI sounds much
  quieter than notifications, always let people turn them off) and the HIG on
  [playing audio](https://developer.apple.com/design/human-interface-guidelines/playing-audio).
- Microsoft: [Windows sound guidelines](https://learn.microsoft.com/en-us/windows/win32/uxguide/vis-sound)
  ("when in doubt, don't use sound"; loud or jarring sounds aren't needed for attention;
  never rely on sound alone) and the
  [Windows 11 sound redesign](https://news.microsoft.com/en-au/features/how-microsoft-is-cutting-through-the-noise-to-create-a-more-useful-beautiful-sound-world/)
  (softer, rounder sounds; one gentle and one urgent notification).
- Annoyance deserves as much design attention as urgency, especially for low-urgency
  alerts; pulse timing and sound type shape both (Marshall, Lee, Austria, "Alerts for
  in-vehicle information systems: annoyance, urgency, and appropriateness",
  [*Human Factors* 49(1), 2007](https://doi.org/10.1518/001872007779598145));
  amplitude envelopes with gentle decays are less annoying (McMaster MSc thesis on
  [alarm envelopes](https://macsphere.mcmaster.ca/bitstream/11375/24878/2/Sharmila%20MSc%20Thesis%20FINAL.pdf)).
  Repeated rings disrupt less over time but still cost attention
  ([*Noise and Health*, 2014](https://pubmed.ncbi.nlm.nih.gov/24583678/)).
- Datadog's [on-call sound design](https://www.datadoghq.com/blog/designing-on-call-sounds/)
  (short pulses, lower fundamentals with added harmonics carry better than high pure tones).
- Startle: the acoustic startle reflex depends on a fast rise to a loud level, and slower
  rise times reduce it ([Wikipedia overview](https://en.wikipedia.org/wiki/Startle_response),
  [review](https://www.ncbi.nlm.nih.gov/pmc/articles/PMC7075047/)).
- Hearing: age-related loss hits frequencies above about 2 kHz first
  ([Presbycusis](https://en.wikipedia.org/wiki/Presbycusis)), so we keep fundamentals low
  and spread energy across harmonics instead of using one high tone.
- Loudness: ITU-R [BS.1770](https://www.itu.int/rec/R-REC-BS.1770) (K-weighting, gating,
  true peak); game and mobile UI practice of about −16 to −18 LUFS for effects with peaks
  well under 0 dBFS ([Audiokinetic](https://blog.audiokinetic.com/en/loudness-and-frequency-response-on-popular-smart-phones/)).
  We sit lower (−18 to −26) because these play beside a call.
