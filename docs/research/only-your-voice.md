# Only your voice, and how good it sounds

*Research, 23 December 2026. [Slice 1](#slice-1-as-built) and [slice 2](#slice-2-as-built) were built on 24 December; slice 3 is planned for 0.0.6. "Today" below means before slice 1. Goal: everybody's voice comes through clear and alone by default, with no setting to find.*

**The short answer.** Noise suppression keeps speech, so other people pass through it. Then our own volume control lifts them in every pause, until they are almost as loud as the speaker. Turning that control down helps at once. A gate that knows the speaker's level then fixes most of the rest without a new model, except when the others are as loud at the microphone as the speaker. The same volume control is also what hurts a clean voice most.

**How it was measured.** Our own processing code ran on files: two sets of 17 scenes with other voices, in two simulated rooms, with different sentences. Two real voices (VoiceBank, CC BY 4.0) and one synthetic Norwegian voice speak; the others are synthetic. The gate was tuned on the first set and checked on the second, but with the same speakers. No real microphone, no echo, no lost packets. Nobody had listened when this was written. All of it needs a check on real recordings.

"Gap" below is how far the speaker is above the others in the speaker's pauses. Higher is better.

## Part 1. Only your voice

### 1. Why the others are heard

Main scene: a PC microphone 50 cm from the mouth, others 1.6 to 3 m away. Average of both sets, the two real voices.

| Others | Gap at the microphone | Gap for listeners today | With slices 1 and 2 (prototype, level known) |
| --- | --- | --- | --- |
| 2, 12 dB softer | 16 dB | 9 dB | 31 dB |
| 2, 6 dB softer | 11 dB | 7 dB | 20 dB |
| 1, just as loud | 9 dB | 7 dB | 12 dB |
| 2, just as loud | 6 dB | 4 dB | 6 dB |
| 4, just as loud | 3 dB | 4 dB | 3 dB |
| 2, just as loud, mic at 15 cm | 13 dB | 10 dB | 30 dB |

**Today a call often makes the room worse than the raw microphone does.** Step by step, averaged over all scenes with others (first set / second set):

| After | Others in pauses, dBFS | Gap |
| --- | --- | --- |
| Microphone | -33 / -31 | 9.4 / 8.2 |
| Strong (DeepFilterNet3) | -39 / -39 | 10.3 / 10.0 |
| + our volume control | -26 / -26 | 7.7 / 8.0 |
| + "everyone equally loud" at the listener | -25 / -26 | 5.4 / 6.4 |

Causes, in order:

1. **Volume control lifts the others.** After Strong we ran WebRTC's gain: up to 50 dB, starting at 15 dB. It listens for speech, and other people are speech. After a long pause the others sit at -23 dBFS and the speaker at -19. The listener's levelling (`even/leveller.rs`) learns from them too.
2. **The model is not made for it.** Strong takes only 1 to 2 dB more off the others than off the speaker. RNNoise and Standard do no better (gaps 8.5 to 10.6 dB).
3. **There is no gate.** The sensitivity line in Settings isn't used in calls (`input_sensitivity.rs` says so).
4. **Distance.** From 50 to 15 cm gives about 8 dB before any processing.
5. **A fallback on a busy PC** (`noise.rs`): more than three late frames in a second moves the call to RNNoise, which here damages more of the speaker's own voice (5 to 12 % of voiced frames, against 3 to 8 %). The gap stays the same, so this is not the main reason.

A PC microphone at 44.1 or 48 kHz gets Strong, by the code we read. Our settings text said Strong removes "voices in the room". That promised too much.

### 2. What we can do soon, without a new model

| Step | Gain, measured | Risk | Delay | Size |
| --- | --- | --- | --- | --- |
| **No gain of ours after Strong**; the listener's levelling still gives up to 12 dB | Gap +3.7 and +2.8 dB, from one setting; fixes the loud start (part 2) | A very quiet microphone (-40 dBFS) ends about 6 dB under the others | 0 | Very small |
| **Gain that starts at 0 and stops at 12 dB** | Gap +1.5 to +1.8 dB; fixes the loud start (part 2) | Very quiet microphones reach full level some seconds later | 0 | Very small |
| **Steady volume**: one slow level learned from the speaker, still in pauses | Gap +1.3 to +2.1 dB alone | Wrong if it learns from someone else | 0 | Small |
| **Near-voice gate** behind Strong: opens for the learned level, 0.8 s hold, turns down 14 dB, never mutes | With steady volume and a known level: gap 5.4 → 14.6 dB and 6.4 → 14.9 dB | A soft sentence is turned down | 0: Strong's 30 ms are the look-ahead | Medium |
| **A little raw voice under it**, 24 dB down | Damaged voice frames 5.3 → 2.8 % and 9.1 → 7.1 % against today; costs 0.3 to 0.4 dB of gap | Keyboards at most 24 dB down while talking; the model's PESQ goes from 3.17 to 3.05 ([our research](noise-suppression.md)) | 0 | Very small |
| Sensitivity line really applied, for those who set it | By hand only; -45 dBFS does nothing in these rooms | Cuts words if set too high | 0 | Small, the meter exists |
| Dryness (near voices echo less) as a second vote | Tells near from far well at 15 cm, hardly at 50 cm | Little help where we need it | 0 | Not first |

**The one real danger is a wrong level.** With the level assumed 10 dB too high, 20 to 22 % of the speaker's voice was turned down. So: start low and open, rise fast, remember the level for each microphone, fall quickly when someone keeps talking below it. Starting cold gives gaps of 9.0 and 13.6 dB, so the memory is worth having.

Where the others are as loud as the speaker at the microphone, the gate stays open. It does no harm there, and gives little.

### 3. What a better model could do

No candidate we found is free to ship, light, live and full-band at once.

| Candidate | Licence: code / weights | Size and speed | Other voices |
| --- | --- | --- | --- |
| [DPDFNet](https://github.com/ceva-ip/DPDFNet), 48 kHz | Apache-2.0 / Apache-2.0 | 2.6 M parameters, 10.5 MB, about 20 ms window | No claim. A better noise filter, not a voice picker |
| [HarmoChrono](https://github.com/vovanphuc/HarmoChrono), with voice sample | Apache-2.0 / **CC BY-NC-SA** | 5.4 ms per 10 ms on 4 desktop threads; 16 kHz | Keeps the enrolled voice; weaker for similar voices |
| [Inworld Voice Isolator](https://github.com/inworld-ai/voice-isolator) | Apache-2.0 / Apache-2.0 | 58 M parameters, 233 MB, 63 ms; slower than real time on 4 threads by HarmoChrono's estimate | Keeps the main speaker |
| [REAL-TSE baseline](https://github.com/REAL-TSE/wesep-real-tse), live version | Apache-2.0 / Apache-2.0, speaker part CC BY 4.0 | About 27 M parameters (secondary source), 16 kHz | Far from solved in real talk ([results](https://arxiv.org/abs/2607.15198)) |
| [WeSpeaker CAM++](https://huggingface.co/Wespeaker/wespeaker-voxceleb-campplus-LM) as a vote for the gate | Apache-2.0 / CC BY 4.0 by its docs | 29 MB, needs about 1 s of speech | Says who talks, removes nothing |

HarmoChrono's authors measured word errors with babble 2 dB under the voice: DeepFilterNet3 64.6 %, Inworld live 57.1 %, their own 44.9 %. It is their own test. None of these has been run in tract.

Commercial, only to compare: [Krisp](https://krisp.ai/pricing) sells background voice removal that runs on the device; the price is by contact and it needs a commercial licence. Discord's [Krisp FAQ](https://support.discord.com/hc/en-us/articles/360040843952-Krisp-FAQ) promises to remove sounds "that aren't human voices", not other people.

### 4. What the systems offer

- **Mac:** Voice Isolation is chosen by the person in Control Center, for apps on Apple's voice processing ([Apple](https://developer.apple.com/videos/play/wwdc2023/10235/)). Our capture doesn't use it. Moving would hand Apple our echo cancelling too.
- **Windows Voice Focus** needs an NPU and the maker's driver ([Microsoft](https://learn.microsoft.com/en-us/windows/ai/studio-effects/)). Where it exists it applies to every app, ours too.
- **Windows Voice Clarity** needs no NPU, but only covers apps that ask for communications mode. Ours doesn't seem to (read in WebRTC's public source, not checked in our build). It promises nothing about other voices.

Neither gives everyone the same quality. Not our way.

### 5. If we ever use a voice sample

A voiceprint that identifies a person is biometric data; the GDPR forbids processing it for that without a ground such as explicit consent ([Art. 4](https://gdpr-info.eu/art-4-gdpr/), [Art. 9](https://gdpr-info.eu/art-9-gdpr/)). So: off until asked for, made and kept on the device, never in the account, sync, logs, crash reports or backups we control, one button to delete, the recording thrown away at once, and only the person's own voice. Get legal advice before shipping. The gate in slice 2 stores only a loudness number for each microphone.

## Part 2. How good the voice sounds

### 1. Where a clean voice loses most

Clean voices at normal and quiet level, close to the microphone.

| Step | What happens |
| --- | --- |
| **Our volume control** | **The biggest fault.** A normal voice starts a call about 9 dB too loud, drops within two seconds to about 9 dB too soft (both levellers correct at once), and settles after 6 to 7 seconds of loud talk. Volume wanders 2.3 dB; after Strong alone it is 0.13 dB |
| **Opus at 64 kbit/s** | Takes 1.6 dB off 3.4 to 8 kHz, where consonants live. At 96 kbit/s: nothing |
| Strong | Under 1 dB for a normal voice. A soft voice loses 4 to 5 dB above 12 kHz and about 1.5 dB at 8 to 12 kHz. One soft word start lost 7 to 16 dB for 30 ms |
| Standard | More than Strong: 0.7 to 3.5 dB at 8 to 12 kHz |
| Jitter buffer | 30 to 37 ms, nothing filled in on a clean network (our earlier benchmark) |

The top is not cut off anywhere at 48 kHz.

### 2. What costs little

| Change | Gain | Cost | Risk |
| --- | --- | --- | --- |
| Volume from 0, slow, still in pauses | The first second right; no pumping | None | See part 1 |
| **Opus 96 kbit/s** | The 1.6 dB back; shape error 0.55 → 0.38 dB | Encoder **halves** its work (120 → 64 µs a frame). Network while talking: 124 → 195 kbit/s with our packet copies | Slow uplinks and big calls; must drop back when the network is tight |
| Opus 128 kbit/s | Error 0.38 → 0.31 dB | More network again | Not worth it by default |
| Opus "audio" mode at 64 | The 1.6 dB back too | None | Needs a change inside WebRTC. 96 does it by configuration |
| Complexity 10 | None measured | None | Not worth it |
| Pauses not sent (DTX) | Turning it off gains nothing measurable while talking | About double the average data in these files | Keep it on |
| High-pass | Already on, costs 0.1 dB | | Nothing to do |

Why 96: below about 72 kbit/s Opus in voice mode codes the lower band with its speech coder; above, it doesn't ([source](https://github.com/xiph/opus/blob/main/src/opus_encoder.c)). 80 may be enough; measure it first. For comparison, Discord channels go up to 96 without boosts ([docs](https://docs.discord.com/developers/resources/channel)), and the Opus standard recommends 28 to 40 kbit/s for full-band speech ([RFC 7587](https://datatracker.ietf.org/doc/html/rfc7587)). So expect a small gain, not a new voice.

### 3. Microphones under 48 kHz

Nothing above 8 kHz exists there, and no filter brings it back. Feeding them to Strong instead of RNNoise damages less voice (4 to 9 % of frames, against 6 to 14 %) with the resampler we already have.

### 4. Blind test, five minutes

Pairs of files made from the scenes above (not in the repository), on headphones, same volume throughout. Play A, B (and C), then A again, without knowing which is which.

1. `1-room`, `2-room`: which would you rather have in a call? Is any word missing?
2. `3-start`: which start is more pleasant?
3. `4-rate`: can you hear a difference at all? If not, 96 is not urgent.
4. `5-mix`: which voice sounds more natural?

**With someone else, five minutes:** a PC microphone, people talking around. Count to ten, stay silent for ten seconds, whisper a sentence, talk normally. Do it on today's version and on the new one, and record both if everyone in the room agrees.

## One list for both parts

**Do first (no new library, model or download)**

1. **Slice 1, stop lifting so much.** Built: see below. Helps every call from its first second.
2. **Slice 2, near-voice gate and steady volume** from one learned level for each microphone, with a little raw voice under it, on by default with Strong. The listener's levelling stops learning from what is far below the speaker. The sensitivity line works. The settings text tells the truth. Built: see below, and less than the prototype promised.
3. **Slice 3, Opus at 80 to 96 kbit/s**, with a fallback for tight networks. Low-rate microphones through Strong go with it.

**Good enough means** (after all three slices)

| Test | Today | Goal |
| --- | --- | --- |
| Gap, two others 6 dB softer, mic at 50 cm | 7 dB | at least 18 dB |
| Average gap, all scenes with others | 5.4 / 6.4 dB | at least 12 dB |
| Voiced frames damaged | 5.3 / 9.1 % | no more than today |
| Same, learned level 10 dB wrong | not relevant | at most 5 % after the first sentence (prototype: 20 to 22 %, so this is the work) |
| First second of a call against the settled level | +9 dB | within 3 dB |
| 3.4 to 8 kHz after Opus | -1.6 dB | within 0.5 dB |

**Needs a yes**

- Real recordings from a desk microphone in a busy room, with everyone in it agreeing. They are worth more than any model right now.
- A trial of DPDFNet's 48 kHz model (Apache-2.0, 10.5 MB; the larger one 14.9 MB) against DeepFilterNet3.
- Later: a voice-sample trial, when free weights exist or for the REAL-TSE baseline. Our own training is a bigger project.

**Not worth it now:** Krisp, Apple's or Windows' own filters, 128 kbit/s, complexity 10, DTX off, Inworld's model on ordinary PCs.

## Slice 1, as built

Three limits for the gain after Strong, each starting at 0 dB, and today's. All with the
listener's levelling after it; both sets of scenes, averaged, without the four-voice ones.

| | Before (15 to 50 dB) | Off | At most 6 dB | **At most 12 dB** |
| --- | --- | --- | --- | --- |
| Others, late in a long pause | -23.5 dBFS | -28.0 | -25.6 | **-24.9** |
| Gap, speaker over others in pauses | 5.5 dB | 8.7 | 7.7 | **7.2** |
| First second of an ordinary voice, against its settled level | +7.5 dB | -2.6 | -3.0 | **-3.0** |
| Very quiet voice (-40 dBFS), close and alone: how far under an ordinary one | 2 dB over | 5.8 under | 0.7 | **0.1** |
| The same on a desk at 50 cm, others in the room | 2.4 dB under | 14.3 | 8.8 | **4.3** |

**Chosen: at most 12 dB.** No limit meets every wish. On a desk Strong takes a few dB off
the voice too, so a very quiet microphone needs the most; 12 comes closest (we wanted 3),
and someone who can't be heard is worse than a room that's a bit loud. A lower aim for the
same gain (its headroom) was tried too and did no better on all three at once.

- **What it does for the people around you is small**: 1 to 2 dB on average, 3 to 4 dB for
  talk well under the speaker's (12 dB), nothing for talk as loud. The gate in slice 2 is
  what makes the difference.
- **What it costs:** a very quiet microphone takes about four seconds of talk to come up.
  In its first second it is about 11 dB softer than before.
- **Every preset now has the same gain, last in the chain.** Until now Off and Standard used
  the device module's own (WebRTC's older gain control, up to 12 dB, which also moves the
  system's microphone volume), and "Test my mic" used a third setting. Measured, Off and
  Standard settle where they did, within about 1 dB, and start about 5 dB softer. Changing
  the preset or falling back no longer changes the gain.
- **Voice messages** keep up to 20 dB, from 0: nobody's levelling comes after a recording's.
- **At the microphone's own rate too.** Calls run at 48 kHz at most, but "Test my mic", the
  meter and voice messages run at whatever the microphone gives, up to 96 kHz.
- **If part of the chain fails** (a bug, caught), only that part stops. When a suppressor
  does, WebRTC's takes over and the gain goes on, so a quiet voice doesn't drop. Only a
  failure in the gain itself stops the gain.
- **A system microphone volume the old gain had turned down stays down.** It could move that
  volume, and nothing puts it back after updating. We lift at most 12 dB, so when someone
  has a soft voice, it's worth asking them to look at their microphone's volume in the
  system's sound settings.
- Echo cancelling is unchanged. Nothing here was tried on a real microphone.

## Slice 2, as built

One level says how loud you usually are at each microphone: a whole number of dB, kept on
the device, never a voice sample. Two things follow from it.

- **A steady volume, with every preset.** You are turned up from that level (at most 12 dB
  in a call, 20 in a voice message), by the same amount in every pause. It takes the place
  of slice 1's gain.
- **With Strong, people further off are turned down**, by at most 12 dB, over about 30 ms,
  never to silence. Two things must both say it isn't you: it is well below your level, and
  it echoes as a voice across a room does. The echo is measured as how peaky the sound is
  once its tone is taken out; a room smooths those peaks. If either isn't sure, nothing is
  turned down. A little of the raw voice (24 dB down) goes under yours while you talk.

The listener's levelling no longer learns from talk more than 10 dB below the speaker.

### Measured

32 new scenes (two voices, two rooms) in which the speaker also whispers, talks softly,
turns away, laughs, moves, or shares the microphone with a second person, at a headset, a
desk and a laptop; and the older scenes. All through the listener's levelling. "Gap" is
the speaker over the others in the speaker's pauses.

| Gap in dB | Before | Slice 1 | Slice 2 | Slice 2, new microphone |
| --- | --- | --- | --- | --- |
| Headset, 4 cm | 55.3 | 55.0 | 56.5 | 56.6 |
| Headset, 10 cm | 15.9 | 19.9 | 25.1 | 26.3 |
| Desk, 15 cm | 11.0 | 13.3 | 15.9 | 15.7 |
| Desk, 50 cm, others 6 dB softer | 6.8 | 7.9 | 9.8 | 9.2 |
| Desk, 50 cm, others as loud | 3.0 | 3.7 | 3.5 | 4.1 |
| Laptop, 45 cm, others 6 dB softer | 7.3 | 8.5 | 10.9 | 10.2 |
| Laptop, 45 cm, others as loud | 3.6 | 4.4 | 4.2 | 4.8 |
| Laptop, 90 cm, others as loud | 1.6 | 2.3 | 1.9 | 2.7 |
| Two people sharing one microphone, others 6 dB softer | 6.4 | 7.7 | 9.0 | 8.1 |
| **All new scenes with others** | **12.3** | **13.6** | **15.2** | **15.3** |
| **All older scenes with others** | **5.5** | **7.1** | **9.9** | **9.5** |

| Own words more than 6 dB softer than the rest | Before | Slice 1 | Slice 2 | New microphone |
| --- | --- | --- | --- | --- |
| Alone: ordinary talk | 19.5 % | 3.0 % | 0.0 % | 1.0 % |
| Alone: whisper | 29.3 % | 4.5 % | 0.4 % | 1.1 % |
| With others: ordinary talk | 4.4 % | 0.6 % | 0.1 % | 0.1 % |
| With others: turned away, laughing, moved, second person | up to 0.5 % | up to 0.3 % | 0.1 to 0.5 % | up to 0.1 % |
| With others: soft talk | 0.0 % | 0.0 % | 1.3 % | 0.6 % |
| With others: **whisper** | 6.8 % | 2.4 % | **16.5 %** | 4.1 % |

It costs 0.006 ms for each 10 ms of sound (99 % of frames under 0.03 ms); the
model takes 0.3 to 1.

### Less than the prototype

The older scenes give 9.9 dB, where the prototype gave 14.6 to 14.9, and the goal of
12 dB (18 for others 6 dB softer at 50 cm) isn't met there. The prototype got there by
turning the speaker's own soft sentences down with the rest: its scenes had only ordinary
talk, so nothing showed it. One number sets the balance. At a desk with others 6 dB softer:

| How sure it must be | Gap | Own soft talk turned down |
| --- | --- | --- |
| **As built** | **9.8 dB** | **6.2 %** |
| A step bolder | 10.7 | 10.4 % |
| Two | 11.5 | 18.7 % |
| Three | 12.1 | 39.6 % |

Own words come first, so it is the most careful one.

### When the level is wrong

- **New microphone:** nothing is known, so nobody is turned down until you have talked, and
  the volume starts at 0 dB, as in slice 1. The first second is about 4.5 dB softer than
  the settled level (slice 1: 6).
- **Someone else speaks first:** they are taken for you after about 2 seconds of talk. When
  you talk, louder or closer, the level goes to you.
- **Known 18 dB too high** (the system's gain was turned down): right after about 12
  sentences, and nobody is turned down meanwhile.
- **Known 19 dB too low** (the gain was turned up): up to 12 dB too loud at first, within
  2 dB after about 8 sentences.
- **Nobody near talks for some minutes** (you listen and others talk, or the level kept is
  so wrong that you count as far away): your level is forgotten, for the next call too, and
  nobody is turned down until talk from near by is heard. The others aren't taken for you
  before as long again. With Off and Standard nothing tells how talk echoes, so there too
  others' talk is taken for yours only after those minutes.
- **After unmuting** everything is let through for 2 seconds: nobody opens a microphone for
  someone else. Also where capture stops while you're muted, as with real devices.
- **A default microphone the system doesn't name** (Windows): nothing is kept, each call
  learns afresh. The default can be asked for, but a call stays on the device it opened when
  the default changes, so its level could end up under another device's name.

### The line you set yourself

Input sensitivity on Manual now works in calls, "Test my mic" and voice messages.

- It judges what noise suppression left, before the volume. So it means the same however
  far you are turned up, and the meter shows what it judges.
- It belongs to the processor, not to the volume: a failure in the volume, a fallback of
  Strong, another preset, another microphone or a new connection doesn't take it away. If
  the line itself fails, silence goes out, and the app says your microphone dropped out.
- If the setting can't be read from disk, the line last known holds. If there is none, or
  what was kept is damaged, it's a line at -45 dB, not Automatic, and Settings shows that.
- **A line from 0.0.5 or before isn't taken over.** It was set on a meter that showed you
  turned up by 15 dB and more, and calls didn't keep to it. You're on Automatic, and
  Settings says why until you set anything.
- **A line that keeps you silent is said**, once in a call: after about two seconds of voice
  (some seconds of talk) with none let by; much later once it did let you by, as it may then
  be others who talk under it. In the voice bar, with "Change" and "Not now".
- Muting ends the 0.6 s it stays open after a word.
- While it's set, nobody is turned down by the echo: your line decides.

### Weak spots

- **A whisper while others talk** can go out up to 12 dB softer. Alone it is safe.
- **Others as loud at the microphone as you** stay as they were.
- The voices are few, the rooms simulated, whisper and laughter made from ordinary speech.
  Only real people in a real room can show how whispering, laughing and leaning back sound,
  and whether the others' softer voice is pleasant or odd.
