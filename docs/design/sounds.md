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
3. **No startle.** Every note has a smooth attack (8–30 ms raised-cosine ramp, never a
   click), the ring's first note ramps over 30 ms, and the app fades the ring in over its
   first two loops. Abrupt onsets, not loudness, are what trigger a startle.
4. **Musical, soft, warm.** One mallet-on-glass timbre with a strong fundamental: no
   square waves, no buzz, no high whistles. Notes stay between 330 Hz and 1.2 kHz, with
   upper partials up to about 5 kHz so the sounds carry on laptop speakers and for people
   with high-frequency hearing loss, without sounding shrill.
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
down; someone else joining plays its last two notes. Mute and deafen use their own
interval (E–B, a fourth) so they read as "controls", not "people".

The timbre (`tools/sounds/synth.py`) is four sine partials: the fundamental, a copy 4
cents sharp (a slow shimmer), the 2nd and the 4th, the upper two dying away faster than
the fundamental. It sounds like a soft mallet on a glass bar.

## The set

| Sound | For | Character |
|---|---|---|
| `ring_incoming` | Someone is calling you. Loops while it rings. | The motif twice: A–D–F#, then an answering D–F#. |
| `ring_outgoing` | You are calling; it's ringing on their side. Loops. | One soft, low A+D chord per loop. Patient, clearly not the incoming ring. |
| `join_self` | You joined voice or a call. | A–D–F# up, quick. |
| `leave_self` | You left voice, or your call ended. | F#–D–A down, slower, darker. |
| `join_other` | Someone joined your call (one per burst). | D–F# up, lighter. |
| `leave_other` | Someone left your call. | F#–D down. |
| `mute` | You muted your microphone. | Short damped step down a fourth (E–B). |
| `unmute` | You unmuted. | The same step up, a little brighter. |
| `deafen` | You deafened. | Mute's step plus a third note an octave down. |
| `undeafen` | You undeafened. | Deafen reversed. |
| `call_ended` | Someone declined your call, or nobody answered it. | Two low, slow notes down (B–F#), below the motif. |
| `message` | A mention or DM while YAPP isn't focused. | A quiet high A–D pair, like a glass tapped twice. |

### The ring over time

A ring that repeats every 2–3 s for half a minute is where most apps get annoying. The
app plays `ring_incoming` on this schedule (the preview page has a button that does the
same):

| Since the ring started | Loop period | Level |
|---|---|---|
| 0–15 s | 3.0 s (1.45 s sound, 1.55 s rest) | 0 dB (the first two loops fade in: −6, −3 dB) |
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
| You join voice or a call (or move rooms) | `join_self` |
| You leave | `leave_self` |
| Someone joins or leaves your call | `join_other` / `leave_other`, one per burst (1.2 s), never in the 1.5 s after your own join (those people were already there) |
| You mute, unmute, deafen, undeafen | `mute` / `unmute` / `deafen` / `undeafen` (deafen wins when both change) |
| Someone declines while you're still alone in your call; nobody answered in 30 s | `call_ended` |
| A direct message (in a conversation you haven't muted) or a mention, while YAPP isn't the focused window | `message`, one per burst |

- Opening the app plays nothing: the first state it sees is the baseline.
- **Do Not Disturb** silences `ring_incoming` and `message` (things that come to you
  unasked); the ring card still shows. Going Do Not Disturb stops a ring already going.
  Your own actions still sound.
- **Settings → This device → Sounds**: on or off, a volume (Quiet, Low, Medium, Full:
  25/50/75/100, applied squared so the steps sound even), and on/off for four groups
  (calls, people in your call, your voice, messages). Kept per device.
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
  ring −18 (it has to reach you across a room); outgoing ring −23; message −26.
- **Peaks:** at most −1 dBTP (true peak, 4× oversampled). In practice every sound peaks
  between −6 and −16 dBFS, so there is room to raise the whole set if it proves too quiet.
- **Edges:** each file starts and ends on an exact zero sample, and nothing reaches a tenth
  of its peak in the first or last millisecond (no clicks).
- **Total size:** 522 KiB for 12 files.

Measured by `generate.py` (no sound was played to check these):

| Sound | Length | Loudness | Sample peak | True peak | First / last sample | Clicks |
|---|---|---|---|---|---|---|
| `ring_incoming` | 1450 ms | -18.0 LUFS | -6.4 dBFS | -6.4 dBTP | 0 / 0 | none |
| `ring_outgoing` | 700 ms | -23.0 LUFS | -9.5 dBFS | -9.5 dBTP | 0 / 0 | none |
| `join_self` | 440 ms | -20.0 LUFS | -9.2 dBFS | -9.2 dBTP | 0 / 0 | none |
| `leave_self` | 460 ms | -20.0 LUFS | -9.3 dBFS | -9.3 dBTP | 0 / 0 | none |
| `join_other` | 320 ms | -22.0 LUFS | -11.3 dBFS | -11.3 dBTP | 0 / 0 | none |
| `leave_other` | 320 ms | -22.0 LUFS | -11.6 dBFS | -11.6 dBTP | 0 / 0 | none |
| `mute` | 200 ms | -20.0 LUFS | -8.5 dBFS | -8.5 dBTP | 0 / 0 | none |
| `unmute` | 200 ms | -20.0 LUFS | -8.9 dBFS | -8.9 dBTP | 0 / 0 | none |
| `deafen` | 300 ms | -20.0 LUFS | -8.7 dBFS | -8.7 dBTP | 0 / 0 | none |
| `undeafen` | 300 ms | -20.0 LUFS | -9.1 dBFS | -9.1 dBTP | 0 / 0 | none |
| `call_ended` | 560 ms | -21.0 LUFS | -9.8 dBFS | -9.8 dBTP | 0 / 0 | none |
| `message` | 310 ms | -26.0 LUFS | -15.5 dBFS | -15.5 dBTP | 0 / 0 | none |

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
