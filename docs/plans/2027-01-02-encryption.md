# Calls and messages that only the people in them can open

**Status: a plan, 2 January 2027. Nothing is decided or built.** For
[#1381](https://github.com/EliasHanken/yapp/issues/1381). Our code was read on `main` at `1f179dbc8`.

How sure something is, in every section: **Read** is in the code or in a document that's linked. **Concluded** is what
follows from it, and could be wrong. **To be tried** is what nobody knows before a test. Nothing was measured for this plan.

## The first page

**What people get.** A call between friends, or in a group chat, that only the computers in it can open. Our server carries
it and can't listen, and neither can whoever breaks into it, or runs it. Later the same for their messages. Everyone can check
that it's really the other person: both read the same number aloud, once.

**What it costs them.** In private calls, hardly anything: our own sound work goes on as it is. In private messages more, as
the server can't help with what it can't read:

| Stops in an encrypted conversation | What there is instead |
|---|---|
| Someone new, or your new computer, reading what was written before | Your other computer hands over the old messages, or a recovery key does. Someone new in a group starts from then on |
| Getting your old messages back when your only computer is lost | Only with a recovery key you kept. We can't help |
| Send later with your computer off | It goes out when one of your computers is on |
| A moderator or admin looking by themselves | They see what somebody reports, and nothing else |
| Searching on the server | Your own computer searches what it has |
| An older YAPP in the conversation | It says "Update YAPP to read this" |
| Reading it on the page that YAPP gets for phones | The page says that it's locked, and where it opens: on your computer, and later in the app on your phone |

Bots, agents, webhooks and AI tools aren't in private conversations today, so nobody loses them there.

**What stays as it is:** voice rooms and channels in a workspace. A room where bots play, moderators work and anyone may
come in tomorrow is another thing than a talk between friends.

**What the server still knows:** who talks with whom, when, for how long and how much.

### Questions only Elias can answer

| | Question | My pick |
|---|---|---|
| 1 | Which calls? | **Calls between friends and in group chats.** Workspace rooms stay as they are, and get a plan of their own if anyone asks |
| 2 | A switch, or always? | **A switch while it's being tried, then always on for those calls.** A switch that stays is one people forget |
| 3 | May we add a library for the keys? It's the first one in YAPP that everything hangs on | **Yes, OpenMLS**, used for calls and later for messages. We never make up our own |
| 4 | Someone's app is too old: open the call for everyone, or leave them out? | **Leave them out until they update**, and say so. If old apps can open a call, so can a dishonest server |
| 5 | Messages: every private conversation, or those where people choose it? | **Where they choose it**, at first. It takes away more than it does in calls, and can't be undone for what's been written |
| 6 | What may it be called before somebody outside has checked it, and is there money for a check? | **"Locked calls (trial)"**, and never "end-to-end encrypted". A check of the calls is perhaps 50,000 to 125,000 dollars. Ask three for a price once slice 3 works, and ask for a grant before that |

**The order:** a short test on the Mac, then a key for every computer, locked calls between two, group calls, the check,
and only then messages.

## 1. Calls: what LiveKit gives us

**Read.** LiveKit's encryption is in the copy we ship, on Windows, Mac and Linux alike (`third_party/webrtc-sys/build.rs`),
and we don't use it. It locks each piece of sound or picture after the encoder, and opens it before the decoder
([the code at our version](https://github.com/webrtc-sdk/webrtc/blob/a6e4448/api/crypto/frame_crypto_transformer.cc)). One
cipher, AES-GCM with 128-bit keys. A key for all or one for each person. 30 bytes more for each piece, so about 12 kbit/s for
a voice. Without a key nothing is sent, so it doesn't fall back to open.

| Our part | | Why |
|---|---|---|
| Strong noise removal, echo, evening out, voices from their tiles, soundboard | Works | They work before the encoder or after the decoder (read: `noise/`, `even/`, `third_party/README.md`) |
| Mixing and switching between the direct and the server's way | Works | The gate sits after the decoder (read: `direct/gate.rs`) |
| Sharper shares, camera layers, hardware encoders, repair packets | Works | Locked after the encoder; what the server needs to pick a layer stays open. There's a workaround for Intel's encoder in it (read). To be tried with ours |
| Speaking lights | Works | They go by a loudness number that travels beside the sound (read: LiveKit's `buffer_base.go`) |
| Captions, clips as planned | Works | On your own computer (read: their plans) |
| A shared terminal | Works, with a check | Its packets are locked too. But the SDK doesn't tell our app whether one came locked (read: `RoomEvent::DataReceived`) |
| Direct calls | With a change | A connection of our own, that LiveKit's setting doesn't reach (read: `direct/path.rs`). The same lock can be put on it with the same key (concluded) |
| Redundancy for lost sound | With a change | The SDK turns it off with encryption (read: `local_participant.rs:68`). LiveKit's server can pass it on (read: [1.14, `wrappedreceiver.go`](https://github.com/livekit/livekit/blob/v1.14.0/pkg/rtc/wrappedreceiver.go)), so one line in our copy may do (to be tried) |
| Joining in an instant | A little slower | The microphone is announced after joining and no longer with it (read: `room/mod.rs:688`), and the key has to arrive |
| Bots that play music, agents that listen | Not touched | Bots play only in voice rooms, and none of ours can hear (read: [their plan](2026-12-30-bots-that-speak.md)) |
| Recording on the server | Can't be built | There is none |

**Four holes that are ours to close.** All read in the code; that they're dangerous is concluded.

1. **A track marked "not encrypted" is simply played** (`e2ee/manager.rs:147`), and so is a terminal's packet. In a locked
   call the app must refuse both.
2. **Old sound can be played again** while the key stays the same. Nothing looks at whether a piece came before. Every change
   of who is in the call brings a new key, and our own C++ beside LiveKit's can refuse what it has seen.
3. **The usual settings are for passwords.** A broken piece makes the app try 16 more keys, each with 100,000 rounds of
   arithmetic, so a server could keep a computer busy. Our settings: no further tries, and the quick way to make a key (HKDF).
4. **A new track begins with key number 0**, whatever the call is at by then. So we set the number ourselves before its first
   sound.

**Delay and processor** (concluded, not measured): no delay anybody hears, and little work, as processors have AES built in.

## 2. Where the key comes from

Where this plan says computer, a phone with YAPP's own app counts too, once there is one. A browser never does (section 6).

**The main idea.** We use **MLS** ([RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html)), the open standard for just this:
a group agrees on a key through a server that can't read it, and gets a new one whenever somebody comes or goes. Discord's
calls do it that way too, [published](https://daveprotocol.com/) and
[checked by Trail of Bits](https://discord.com/blog/meet-dave-e2ee-for-audio-video). Where we'd differ from theirs, and why, is
at the end of this section.

**Who has what**

| | Where it is | What for |
|---|---|---|
| A key for each computer | Made on it. Kept where the sign-in is kept today: Keychain, Windows' Credential Manager, Linux' Secret Service | Says "this is Ada's laptop" |
| A key that vouches | On each of the person's computers, handed from one to the next, never to us | Says "this laptop is Ada's too", so that friends check once for each person |
| The person's main key | Made on their first computer. Once they've kept their **recovery key**, only as a copy on our server that nothing else opens | Says which vouching key is the right one. It's what friends compare |
| The call's key | Only in memory, new as soon as someone comes or goes | From it, each person in the call gets one for what they send |

**A call, step by step.** Ada calls Bo. Her app makes a group with only herself in it. Bo picks up, and his app sends its
public key through our server. Ada's app looks whether that's the Bo it knows, takes him in, and sends him what only his
computer can open. Now both apps work out the same key, and each sends. Our server has carried a few messages and can't open
the one that counts.

- **Someone comes:** one app takes them in, and everybody changes to a new key. They can't open what was said before.
- **Someone leaves:** likewise, and they can't open what comes after. For a few seconds both keys work, or sound would be cut.
  In Discord's design someone who left could open what's said for about two seconds more, but their server sends them nothing
  by then. We'd have about the same.
- **Your second computer:** a person has one place in a call already, so taking it over is one leaving and one coming.

**Is it really them?** Each friend has a number, long enough not to be guessed, and a picture of it to scan. Both see the
same one. Read it aloud once, or compare it side by side, and press **It's them**. Our server can't change it without the
number changing. [Signal does it this way](https://signal.org/blog/safety-number-updates/), with 60 digits. A few words or
emoji would be nicer, but short ones need a protocol of their own to be safe, and we don't make those up.

### When a laptop is stolen

Each computer can vouch for a new one. So whoever has Bo's open laptop can too, until Bo signs it out. What then?

| | Signing out the stolen one | What friends see | The weak side |
|---|---|---|---|
| **One key on every computer.** Signal hands each linked device the person's own key ([read in its code](https://github.com/signalapp/Signal-Android/blob/main/lib/libsignal-service/src/main/protowire/Provisioning.proto)), and removing a device there only tells the server | The key stays as it is | Nothing | A thief who took a copy of the key keeps it. Only the server stands between them and one more device (concluded) |
| **The same, and the key is changed each time** | A new key | "Bo's key is new", at every lost laptop. Soon nobody reads it any more | That habit is just what a dishonest server needs |
| **A key for each device and none for the person.** Discord | Ends that sign-in. There's no way to call back a key by itself | Each of Bo's devices has to be compared by itself | A new laptop looks like a stranger |
| **Two keys**, as in [Matrix](https://spec.matrix.org/v1.18/client-server-api/#cross-signing) | The vouching key is replaced, and the main key signs the new one | Nothing. The number stays | Bo needs the recovery key for it |

**My pick is two keys.** It's the only one in which a stolen laptop is really shut out and friends aren't troubled. So:

1. Bo signs the laptop out on another computer. From then on it gets no new message and no call, recovery key or not.
2. YAPP asks for the recovery key, opens the main key with it for a moment, and makes a new vouching key.
3. Bo sees all the computers and ticks those that are really Bo's. A thief may have added one.
4. Friends' apps take the new vouching key, as the main key signed it, and from then on refuse the old one.

- **Without the recovery key**, step 1 still works. But to shut the thief out for good the main key must be new, and friends
  see "Bo's key is new". The app says so before Bo decides.
- **Until someone has kept a recovery key**, the main key stays on the computer it was made on. If that's the one that's
  stolen, it's a new main key too.
- **The thief can't shut Bo out** the same way: for that they'd need the recovery key, or the computer that still has the
  main key.
- **What's left:** a dishonest server that works with the thief can hold the news back from a friend. Keys are numbered and
  apps never go back to an older one, so it works only until Bo's app and the friend's next speak (concluded).

**What it changes in this plan:** the recovery key comes with slice 1 and not with slice 6, where it also opens old messages.
People are asked to keep it at their first locked call, and may say "later".

### What a dishonest server could try

| It tries | What happens |
|---|---|
| **To give out a false key for Bo**, and sit in between | If Ada has met Bo before: "Bo's key is new. Bo may have lost everything, or it's somebody else", and the call waits for a yes. **If it's the very first time, only the number shows it.** So until someone compared it, the app says "not checked yet", and never that it's sure |
| **To add a computer to Bo's**, and listen along | Bo's vouching key hasn't signed it, so nobody lets it in, and Bo's other computers say that one wants to join |
| **To put a hidden listener in the call** | The list of who hears comes from the keys, not from the server. Whoever holds a key is on the screen |
| **To leave somebody out** | In a call it's seen at once: the person isn't there, and their app says so. It can always cut a line; it can't do it unseen |
| **To split a call in two**, with different people in each | Each half has another number for the call, and each shows who is in it. Seen only by those who compare |
| **To keep someone in who left** | They stay on the list as hearing, until an app has made the new key. If that doesn't come within a few seconds, we stop sending (concluded: must be designed with care, or a bad network looks the same) |
| **To say "his app is too old"**, and have the call opened | It isn't opened (question 4) |
| **To play something again, or put something in** | The holes in section 1 |
| **To hand out a changed page** to a phone's browser | The page never has a key, and never opens a locked conversation, so there's nothing in it to take. It could still **ask** for something. So YAPP never asks for a recovery key in a browser, and says so where it gives you yours |

**What this doesn't protect from:** somebody in the call who records it or hands on the key; someone in the call who works
with the server to imitate another in it (each has everyone's keys; [SFrame's standard](https://www.rfc-editor.org/rfc/rfc9605.html)
says the same of itself); a computer with something bad on it; and us, if we shipped a changed app. Against the last there's
open code and signed updates, and nothing more.

**Later, perhaps:** a public log of everyone's keys, in which each app checks its own, so a false key is found without anyone
comparing numbers. [MLS's own guide](https://www.rfc-editor.org/rfc/rfc9750.html) recommends one. It's a big piece of its own.

### Where we'd differ from Discord's design

Read in full, [version 1.1.4](https://github.com/discord/dave-protocol/blob/main/protocol.md).

| Discord | Here | Why |
|---|---|---|
| The server says who comes into a call, and the apps take in whoever it announced. A false key shows only to those who compare | An app takes in only a computer that its person's vouching key vouches for | Comparing once then holds for every later call, and for all of a person's computers |
| Each device has a key of its own. One that stays is a choice in the settings; otherwise it's new for each call | Keys that stay, for everyone | A check should last. The price: a friend's app can tell which of your computers you call from |
| While it was new, an old app in the call opened it for everyone | Never | Question 4 |
| It runs in browsers, with a warning that they protect keys less well | Not in a browser | Section 6 |

**What we'd take over:** each piece of sound is opened only once, which closes hole 2. The group begins anew when only one is
left in it. An app that gets something it can't open asks to be taken out and in again. And its makers name their own open
points, as we should: a person in the call who knows how can send different things to different people, and the server can
put in silence.

## 3. Messages

Begin with conversations between two, then group chats, which have ten people at most. The same keys, the same number to
compare, the same library: each computer of each person is a member of the group. Our server keeps the locked messages and
hands them out in order.

| | |
|---|---|
| **Several computers** | Each is a member. What you write on one, the others can open |
| **A new computer** | One of your others says yes, by a code on both screens. From then on it gets everything new |
| **Old messages on it** | Handed over by your other computer, or from a copy on our server that only your **recovery key** opens. Without either it starts empty |
| **A lost computer** | Sign it out on another one (section 2). The next message has a new key. What was on it stays on it |
| **Your only computer is lost** | With your recovery key you get the old messages back, and your friends see nothing. Without it they're gone, and your friends are told that your key is new |
| **A message the server holds back** | Messages are counted for each sender, so a gap is seen and said. If the last one is missing, nobody can tell it from a bad network (read: RFC 9750, 8.1.4) |
| **The server comes back from a backup** | Its order of things is older than the computers'. Such a group has to begin anew, by itself (concluded, and needs a test of its own) |

**One thing to be honest about:** YAPP keeps messages on your computer without a lock of its own (threat model, T8).
Encrypting what the server has doesn't change that. Closing it belongs to the same work.

### The library: candidates, for a yes of Elias's

| | [OpenMLS](https://github.com/openmls/openmls) | [mls-rs](https://github.com/awslabs/mls-rs) | [Wire's core-crypto](https://github.com/wireapp/core-crypto) |
|---|---|---|---|
| Licence | MIT, fits | Apache-2.0 or MIT, fits | GPL-3.0, not on our list (ADR-0001) |
| From | Phoenix R&D and CE Labs | Amazon's labs | Wire |
| Newest | 0.10.0, 22 December 2026 | 0.58.2, 19 December 2026 | 12.0.0, 14 December 2026 |
| Checked by somebody outside | **Yes**, by [SRLabs in 2026](https://blog.openmls.tech/posts/2026-05-27-independent-audit/): eight findings, one of them high. Seven put right, a low one still open when it came out | **No.** Its own page says not yet | Not looked into, because of the licence |
| Size, as it's downloaded | 828 kB | 289 kB | |

**My pick is OpenMLS**, for the check. Two warnings, both read. SRLabs didn't check the part that does the arithmetic, nor
the one that saves the keys: those we choose and answer for. And its version is still below 1.0, with 0.9 in August and 0.10
in December, so updates will take work. What it adds to our app is **to be tried**. Discord's own library is MIT
too, but C++ and made for their calls: one to read, not to build in.

## 4. What stops working, and what can move to your computer

For encrypted **conversations**. Calls lose only what section 1 says.

| Today on the server | In an encrypted conversation |
|---|---|
| Search | **Moves.** The app already searches what it keeps. It would have to keep all of it |
| Pictures, videos, files, voice messages | **Move.** Locked before they're sent. Your computer makes the small preview and checks what it gets; the server can't check the type any more, so the app must |
| Mentions and replies in Activity, and what a notification says | **Move.** Your own app reads the message and decides. An app that's closed can't tell you anything |
| Send later | **Partly.** When one of your computers is on |
| Forwarding | **Moves.** Your app copies it. Out of an encrypted conversation, it asks first |
| Reactions, edits, deleting, polls | **Move**, as small locked messages. A poll's count is then only as honest as the apps |
| Reminders, saved messages, pins | Stay. The server keeps which message, and not what's in it |
| Link cards | They're only in workspaces today. If ever: made by the sender's computer, as one made by yours would tell the website that you read it |
| Word filter | Only in workspaces. Can't be |
| Reports | **Change.** Your app sends the moderator what you report. That it's real is your word at first; a proof is possible and comes later |
| Bots, webhooks, agents, AI tools | Aren't in private conversations. If one ever is, it's a member with a key, on the list, and it can read everything from then on |
| What a new member can read | Nothing from before. Somebody can hand it over, and everyone sees that they did |
| Download my data | The server can only give what's locked. Your app adds the rest |

## 5. What the server still sees

- **Who** is in a conversation or a call, and who they block, and know.
- **When**, for how long, and from which network address.
- **How much:** the size of each message and file, and how many.
- **In a call:** who sends a microphone, a camera or a share, and how large it is; who is muted; how loud each one is at any
  moment; the first byte of each piece of sound, and the first few bytes of a picture.
- **Names:** of people, group chats and files, unless we lock file names too. My pick: yes for files, no for group names at
  first.

**Even the sizes tell something.** The pieces of sound get longer and shorter with what is said. Researchers could
[recognise known phrases](https://www.rfc-editor.org/rfc/rfc6562.html) in other voice systems that way. Making them all
equally long costs bandwidth. My pick: leave it, and say so.

**The direct way** tells the other person your address, as today, and our server nothing new.

## 6. Older apps, and how people see it

- The server tells each app what the others can do. **But an app never opens a locked call because the server says so.**
- **An older app rings as usual**, and when it joins it reads "Update YAPP to join this call". The others read "Bo's YAPP is
  too old for a locked call".
- **If they must talk now**, somebody can start an open call on purpose. It says so the whole time, to everyone.
- **A conversation that was locked once stays locked.** There's no way back, or a server could take it.
- **How it looks:** a small lock beside the name of the call or conversation, with one of three words: **Locked**, **Locked,
  not checked yet**, **Open**. Nothing else gets a lock, not even as decoration. Pressing it shows who can hear or read, each
  one's computers, and the number.
- A group chat is as good as its least checked person. So the lock says "2 of 4 checked".
- **A group's name stays readable for the server**, and a name can say a lot. So where a locked group gets its name or a new
  one, it says: "The name isn't locked. Whoever runs the server can read it." The same stands behind the lock, with the rest
  that isn't locked: who is in it, and when something is written.

### On a phone

Since 2 January YAPP is to come to phones ([#988](https://github.com/EliasHanken/yapp/issues/988)): first as a page that the
server hands out, later as an app. **The page can't keep this plan's promise.** The server that mustn't be able to read along
would send the very code that opens the messages, and could send other code tomorrow.

| | On the page | In the app |
|---|---|---|
| A key of its own | Never. It's a sign-in without a key, and "My computers" says so | Yes. Another of your computers lets it in, by a code on both screens |
| A locked conversation | It's in the list, with its lock. Opened, it says: "This conversation is locked. It opens in YAPP on your computer", and later "or in the app on your phone". No preview, and nothing to write in | Opens |
| A locked call | It can't join. It says so, and where it can | Joins |
| A notification | "Something new in YAPP". Not who, and not where | The app may open the message on the phone and say who. What it shows is the person's choice |

- **The app has to bring its own code.** One that only shows our page in a frame would be the page again, and gets no key.
- **Apple and Google** carry the notifications, and see that one came and when.
- **To be looked at with the app:** OpenMLS's own page says it's built for iPhones and Android, but not tested there.

## 7. What we may say, and the check

**Read.** The roadmap: nothing is called encrypted before an outside review. ADR-0009: the transport's encryption isn't
end-to-end, and we don't say it is.

| When | We may say |
|---|---|
| Now | "Calls are encrypted on the way to our server and from it. The server could listen" |
| While it's tried | "Locked calls (trial): made so that only the computers in the call can open them. Nobody outside YAPP has checked that yet" |
| After a check, with what it found put right and its report public | "End-to-end encrypted", for calls, from that version on. Not for messages, until they've had theirs |

**What a check costs** (concluded from others' numbers, none of them an offer to us):

- [A check of another Rust program built on MLS](https://www.nccgroup.com/research/public-report-xmtp-mls-implementation-review/):
  25 person-days, three people.
- Open-source projects paid about [74,000 dollars on average](https://docs.google.com/presentation/d/1odyEJOU25gqb7X9HEImchlmeMCLUCqLPwXDgL0_4wiM/export?format=pdf)
  (OSTIF, 2024).
- A well-known firm is said to take [about 25,000 dollars a week for each engineer](https://www.spark.money/tools/crypto-smart-contract-audit-cost-comparison)
  (second-hand).
- So two to five weeks of one engineer: **50,000 to 125,000 dollars**, and something more to look again after the mending.
  Messages would be another.

**Cheaper first steps:** publish this design and ask people who know MLS to read it; write a threat model that anyone can
attack; ask for a grant. NLnet gave its projects checks for a while, but
[takes no new ones for that](https://nlnet.nl/NGI0/review/) now. Others have to be asked, and that's for a person to do.

## 8. The slices

Each is useful alone, and the smallest comes first. No days are given: nobody has built any of this here yet.

| | Slice | What you have after it | Size |
|---|---|---|---|
| 0 | **The test on the Mac**, thrown away after | We know the delay, the processor's work, and whether redundancy can stay | Small |
| 1 | **A key for every computer**, the recovery key, and the number to compare | "My computers" shows each one, and every other one tells you if a new one signs in. A stolen one can be shut out. Friends can check each other before the first locked call. With an ADR and rows in the threat model | Medium |
| 2 | **Locked calls between two**, as a trial with a switch: voice, camera, shares, both ways | The first calls our server can't hear. The holes of section 1 closed, each with a test that fails without it | Large |
| 3 | **Group chats' calls**: coming, leaving, reconnecting, moving to another computer | The same for several | Medium |
| 4 | **Somebody outside checks it**, and it's on for everyone | We may say it | The money of question 6 |
| 5 | **Locked messages between two**, text only, with all your computers | Private writing, chosen for a conversation | Large |
| 6 | **Old messages on a new computer**, from another one or with the recovery key | Nobody loses everything with a laptop | Medium |
| 7 | **Files, pictures, voice messages, Activity, reports** | It feels like any other conversation | Large |
| 8 | **Group chats** | The same for up to ten people | Medium |
| 9 | **A check of the messages** | We may say it there too | |

**The tests that matter most:** a server of our own that lies. It swaps a key, adds a computer, slips in an open track, plays
old sound again, holds back a message, goes on naming a stolen laptop as Bo's, and calls an app old. Each lie must end in
what section 2 says. And a listener without a key, in every test of a call, who must never get a sound.

## To be tried

| What | How | How long a run takes |
|---|---|---|
| Delay and processor | Our mouth-to-ear test (`tests/mouth_to_ear.rs`) on a Mac, with and without encryption. It reads 48 to 49 ms today (`docs/benchmarks/voice.md`) | Minutes, after the build |
| Redundancy with encryption | The same with 5% loss, with and without the line in our copy | Minutes |
| Nothing goes out open: as a track begins, after a reconnect, as talking aside starts, as the key changes | A listener without a key, and a count of every piece that can be opened | Minutes |
| A voice in the place of one just gone | LiveKit's server has a switch for trouble with just that (`DisableTransceiverReuseForE2EE`) | Minutes |
| Shares from a Mac's chip, and from Intel's, AMD's and Nvidia's | One sends, one watches, a frame is compared | About an hour, needs those computers |
| How much later you're heard after joining | The same test's join times (`join_timeline`) | Minutes |
| What the library adds to the app | Build once with and once without it, compare the files and the list of what it brings | Under an hour, mostly the Mac's |

**Does one of them decide the plan?** No. That it's possible can be read in the code. The first two decide how slice 2 is
built. They'd need a yes for a branch that's thrown away, LiveKit's server on the Mac for tests, and about half an hour there.

## Not looked into

Discord's code, and the report of those who checked it. The text of its design was read in full, its blog only through a
summary. Of Signal and Matrix only what the links say: how Signal explains the loss of a device to its own users couldn't be
opened.

Workspace rooms with bots and moderators in them. Keys safe from tomorrow's quantum computers, for which MLS has no finished
standard that we read. The law on encryption and on reports in the countries people use YAPP in: that needs somebody who knows
it. How a phone's system keeps keys, and what its app may do in the background.
