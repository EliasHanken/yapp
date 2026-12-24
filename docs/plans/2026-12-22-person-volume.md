# How loud each person is, and deafening for everyone, 2026-12-22

The founder's request: change the volume of one person, mute them for yourself, and as a
host mute and deafen people, with permissions. Slice 1 is built with this plan. Slice 2 is a
plan only. *(To verify)* marks what was read in LiveKit 1.14's code and not run.

## Slice 1: only for you

**What you get.** In the menu of someone in voice (their row in a room, their tile or camera
in a call, and More on their card while you share a call): a **Volume** slider from 0 to
200 % with a mark at 100, and **Mute for me**. It works the same in voice channels,
temporary rooms and calls in conversations. Nobody is told, so it needs no permission. (The
media server knows whose voice it doesn't send you, as it does when you deafen.)

| Choice | Why, and its weak spot |
|---|---|
| It comes after "Everyone equally loud" (`crates/media-livekit/src/even/`), in the same place in playout | Before it, evening out would undo it. It's before the mix, so echo cancellation knows what is played |
| Percent is the gain itself: 50 % is −6 dB, 200 % is +6 dB, with a limiter | Simple to say, and the same as a share's volume. The lower end of the slider does more per step than the upper |
| A change goes over 10 ms | No click, and still at once |
| Silent for you (muted, or 0 %) isn't received either | It saves their data. It uses the pause that deafening uses, a tenth of a second after they've faded out, never unsubscribing, so unmuting is quick |
| Nobody plays before your volume is on them, and whom you muted or blocked is known before the call hears anyone | A track plays from its first packet, before the app hears of it: on a busy computer someone muted was heard for a moment as they joined or came back. Weak spot: the first moment of someone who already talks as you join is lost, as long as the app takes to get to them (`crates/media-livekit/src/arriving.rs`) |
| Muted for you, they get no speaking ring | A ring says "you could be hearing this". A lit ring in silence looks like broken sound. Weak spot: you don't see that they're talking to you, so the sign beside them stays |
| Moving the slider unmutes them | You move it to hear a difference |
| Kept per person in the account's cache on this device (`voice.person_volumes`) | Signing out deletes it. Weak spot: your laptop doesn't know what you chose on your desktop |
| Someone you've blocked is muted for you, until you choose otherwise | Their messages are folded and their camera hidden, so hearing them was the odd one out. The sign says "Blocked: muted for you". What you choose while they're blocked is kept apart, so unblocking brings back what they had before. The list of blocks is your account's; the choice is this device's, as every volume is. Weak spot: it isn't a ban. They still hear you, and aren't told |
| It's about their voice only | The sound of a share gets a slider of its own under this one, in the same group of the menu |

**When a share's sound joins** (`feat/share-sound`): `apply` in `call.rs` no longer has the
`if was != controls.deafened` block, and `share_sounds.deafen(…)` sits inside it there. Keep
that call, beside `own_volumes.deafen(…)`. `OwnVolumes` touches voices only (`always_heard`), so
moving someone's volume must never resume a share sound of theirs that is paused.

## Slice 2: Deafen for everyone (not built)

**What it's for.** Someone mustn't hear for a while: the guesser in a round of a party game, or
the next guest of an event. For someone who's away and sends an echo, Mute for everyone is
already enough. That makes this the rarer tool, and it should wait until games or events ask.

**In the menu:** "Deafen for everyone", a page of times like the mute's: 5 minutes, 15 minutes,
1 hour. Not a day: keeping someone in a silent room that long is what a time-out is for.
Deafened always means muted too, as when you deafen yourself. Lifting it lifts both.

**How it holds.** The media server stops sending, whatever their app does:

- `voice_mutes` gains `deafened boolean`. `authz::MediaRights` gains `hear`, off while that row
  runs, and `speak` is off with it. `until`, the clock and `hold_to` work as for a mute.
- `MediaBackend::restrict` and the pass take `hear` and set LiveKit's `canSubscribe` from it.
- `may_send` in `media/livekit.rs` gives up when `can_subscribe` isn't true, so today's
  15-second check would skip a deafened person. It must read both, and compare both.

| What they receive | What happens |
|---|---|
| Voices, a share's picture and sound, cameras, data tracks | All stop: `canSubscribe` is all or nothing. Allowed again, LiveKit brings them back by itself *(to verify)* |
| A shared terminal | It travels as data packets, which that right doesn't cover *(to verify)*. Our server takes them off the list of watchers, as a time-out does |
| What they share or show themselves | Goes on, as with a mute |
| The room's text | Goes on. In a game, the host knows this |

**How they're told.** The voice bar says "Deafened by Mira until 17:05. You can't hear or see
others here, and they can't hear you." So `voice.rights` gains who did it, which today's mute
should say too (`voice_mutes.by_user` has it; the app says "a moderator"). Everyone in the
room sees the mark and its words. An app without `voice.deafen.v1` couldn't explain the
silence, so its person can't be deafened, as such an app isn't moved either.

**Limits:** never yourself, an app's bot, someone above you, or anyone in a conversation's call.
Audited as `voice_deafened` and `voice_undeafened`, with the length.

**Who may: one switch with muting**, "Mute and deafen people for everyone". Both are the same
kind of trust, both end by themselves, and there are 18 switches already. Weak spot: a
workspace can't give someone the mute without the other. Look again if one asks for that.

**What changes for the roles work** (`feat/custom-roles`), exactly:

1. No new `Power` and no new switch: `mute_people` opens `MuteInVoice`, which covers both. The
   plan there says so already. Only the switch's words change, when this ships.
2. `roles_matrix.rs` gains two doors, deafen and undeafen, both behind `MuteInVoice`.
3. `MediaRights` gains `hear`. It comes from `voice_mutes` alone, **never from a channel's
   uses**: there's no "who may hear" beside speak, share and camera. Who may see the room may hear it.
4. Nothing for slice 1: a volume and a mute of your own are never a switch.

**Mute everyone else**, for a room's host, falls out: one request with a room and a length,
which does today's mute for each person there whom `may_on` allows, and skips those above. The
same menu then has "Unmute everyone". Weak spot: a mute holds in the whole workspace, so it
follows them to other rooms until it ends. So 15 minutes is the only length offered for it.

| # | What | Size |
|---|---|---|
| 2a | Trial against a real LiveKit: subscriptions off and on, what comes back, packets | small |
| 2b | Server: column, rights, pass and check, audit, who did it, threat model T84 | the largest |
| 2c | App: menu page, voice bar, marks | small |
| 2d | Mute everyone else | small |

**Stop if** 2a shows that pictures or voices don't come back without joining again.
