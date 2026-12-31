# Signed orders

The owner of an agent signs what they write to it, on their own device. The agent's computer
checks that before it does anything. So a stolen password, or a server that was broken into,
can't give an agent orders.

**State:** the format and the checks are a crate, `crates/agent-orders`. Nothing uses it yet:
the app doesn't sign and `yapp-agent` doesn't check. This page describes version 1.

## Who has which key

| Key | Kind | Where it is | What it signs |
|---|---|---|---|
| Device key | P-256 | In the chip of the owner's device. It can't be copied out | The day's certificate, after the owner proved to the device that it's them |
| Day key | ed25519 | In the app's memory, 12 hours at most | Orders |
| Agent key | ed25519 | On the agent's computer | What the agent says |

How the owner proves it differs: a finger on a Mac that has a sensor, the password on one that
hasn't, Windows Hello with a face, a finger or a PIN, and on Linux a PIN or nothing at all. Below,
**"proves it anew"** means whatever that device has. Where it has nothing, the key only shows that
the order comes from that device, and the app has to say so.

When an agent is connected, its computer keeps the device's public key and the app keeps the
agent's. Neither is ever taken from the server later.

One order goes like this:

1. The agent signs its message or question. The app checks it against the raw text that it then
   draws from, and only then shows it as the agent's.
2. The owner writes, and presses Send. The app signs the exact text, the files, the place, the
   time, and the hash of the last thing of the agent that was on the screen.
3. The order travels with the day's certificate. The agent's computer checks both.

## The format

What travels is **the signed bytes, then the signature of 64 bytes**. The bytes that were signed
are the ones that are read. Nothing is written anew to be checked, and there's no JSON to tidy.
More than 1,024 bytes are refused before they're read; the longest order has 761.

All numbers have the largest byte first. Times are whole seconds since 1970 (UTC) in 8 bytes.
Ids are the 16 bytes of the UUID, and never all zeros. Hashes are SHA-256, 32 bytes. "Optional"
is a byte 0, or a byte 1 and the value. A list is one byte with how many, then each.

**Place** (used below):

| Part | Bytes |
|---|---|
| The agent's account | 16 |
| Fingerprint of the agent's key | 32 |
| Fingerprint of the server | 32 |
| Workspace | 16 |
| Channel | 16 |
| Thread: the message it hangs from | optional, 16 |
| Message: the id that the sender's program gave it | 16 |

**Order**, signed by the day key:

| Part | Bytes |
|---|---|
| `yapp/agent-order/1` and a zero byte | 19 |
| Place | 129 or 145 |
| Hash of the text's UTF-8 bytes | 32 |
| Hash of each file with its name, in the order shown | list of 32, at most 10 |
| Hash of the last thing the agent said that was on the screen | optional, 32 |
| Hash of the message that this one answers. Without one, it answers nothing | optional, 32 |
| Issued | 8 |
| Expires, at most 10 minutes later | 8 |
| Random number that works once, never all zeros | 16 |
| Number of the order before it, from the same device to the same agent. Without one, it's the first | optional, 16 |
| Kind | 1 |
| Only for `take_over`: hash of all that was handed in. Only for `yes_small`: hash of the question | 32 |
| Id of the day key | 32 |

**The day's certificate**, signed by the device key:

| Part | Bytes |
|---|---|
| `yapp/agent-daykey/1` and a zero byte | 20 |
| The day's public key | 32 |
| Fingerprint of the device's key | 32 |
| Issued | 8 |
| Expires, at most 12 hours later | 8 |
| Kinds allowed, at least one, each once, lowest first | list of 1 |

**What the agent says**, signed by the agent key:

| Part | Bytes |
|---|---|
| `yapp/agent-said/1` and a zero byte | 18 |
| Place | 129 or 145 |
| 1 a message, 2 a question that a day key may say yes to, 3 a question that the owner proves anew for, 4 an aside | 1 |
| Hash of the text's UTF-8 bytes | 32 |
| Hash of each file with its name, in the order shown | list of 32, at most 10 |
| Issued | 8 |

An order names it by the SHA-256 of these signed bytes, without the signature. That goes for 1 to
3, which **count as the last thing said**. An aside has no such hash, so no order can name it.

| It counts | It's an aside |
|---|---|
| The answer to an order that was taken, and its result. If one before it is missing, that's said here | That an order was refused |
| Every question that waits for the owner's yes | How the work is going |
| That the agent lost track of what it said last | Everything that no checked order began, such as an answer to another member |

Without asides, anybody could spoil the owner's next order by getting the agent to answer them, and
each refusal would bring the next. The kind is signed, so a server can't turn one into the other.
An aside is never a question to say yes to. The agent's own words, asides or not, are never work
handed in to it either, as far as the server names the author truly.

**An aside can be held back, and nobody notices.** No order names it, so nothing shows that one is
gone. That's why a missing order is reported in the counted answer to the one that was taken, and
why the agent says once more in its next counted message which properly signed orders it refused.
A counted one that's held back shows at the owner's next order, which is then refused.

The app shows an aside, perhaps a little quieter, but never leaves it out. As the order doesn't say
whether the owner saw it, an aside must not ask the owner anything or offer them something. An owner
who wants to come back to one answers that message, and the order then covers it.

**A file** is named by the SHA-256 of these. The name decides what a system does with a file, so
it's covered too. It has to be written as the server keeps names (`clean_file_name`: no folders,
no hidden characters, at most 255 bytes). Another way of writing it is refused.

| Part | Bytes |
|---|---|
| `yapp/agent-file/1` and a zero byte | 18 |
| SHA-256 of what's in the file | 32 |
| The name, as UTF-8 | what's left |

**What was handed in**, for `take_over`, is named by the SHA-256 of these:

| Part | Bytes |
|---|---|
| `yapp/agent-handed-in/1` and a zero byte | 23 |
| The id that the server gave the message | 16 |
| The account that handed it in | 16 |
| Hash of the text's UTF-8 bytes | 32 |
| Hash of each file with its name, in the order shown | list of 32, at most 10 |

**The message that an order answers** is named in the same way, with `yapp/agent-answered/1` and a
zero byte (22 bytes) in place of the first line. So the same message handed in has another hash,
and neither passes for the other. An order of any kind can answer a message.

The agent's computer works both hashes out from what it received. The check takes the parts and
never a finished hash. If the message was edited or deleted since the owner saw it, the hash
differs and the order is refused.

**Being covered doesn't make it an order.** The message answered is material, as before, and not
the owner's words: only the order's own text stands in the owner's place. "Do this" says which
message is meant, and the agent reads it as somebody else's.

**The author's id proves only what the server says,** for both. Whoever wrote it doesn't sign. The
owner and the agent were told the same author, message, words and files; a server that lies to
both of them the same way isn't found out. So the owner says yes to the work as shown, and not
to a person.

**Kinds**

| Kind | Code | Signed by |
|---|---|---|
| `order` | `01` | Day key |
| `steer` | `02` | Day key |
| `take_over` | `03` | Day key |
| `yes_small` | `04` | Day key |
| `yes_big` | `81` | Only the device key, and the owner proves it anew |
| `policy` | `82` | Only the device key, and the owner proves it anew |
| `device_add` | `83` | Only the device key, and the owner proves it anew |

The last three have a code so that they can be refused by name. What they hold comes later.
A no, Stop, and taking a right away need no signature: safety doesn't wait for a key.

**Names of keys and servers** are the SHA-256 of a beginning and the value:

| Name | Beginning, with a zero byte after it | Value |
|---|---|---|
| Agent's key | `yapp/agent-key/1` | The public key, 32 bytes |
| Day key | `yapp/day-key/1` | The public key, 32 bytes |
| Device's key | `yapp/device-key/1` | The public key as `04`, x and y, 65 bytes |
| Server | `yapp/server-address/1` | Its address, such as `https://chat.example.org/` |

Both sides use the address that they connect to themselves, not a name the server gives. It's
written as `yapp-server-address` gives it: the scheme, the host in small letters, the port if it
isn't the usual one, and a slash. A path isn't part of it, so two servers under paths of one host
count as one.

Examples with every byte written down are in
[`crates/agent-orders/tests/examples.txt`](../../crates/agent-orders/tests/examples.txt). They
were made by a second, separate program with OpenSSL.

## Signatures

- **ed25519** (RFC 8032) for the day key and the agent key, over the bytes themselves.
- **ECDSA on P-256 with SHA-256** for the device key, as chips can do that and not ed25519.

For P-256 there are always two valid values of s. Only the lower one is taken, so that nobody
can turn a signature into a second one. Chips don't promise which they give:

| Where | What it gives |
|---|---|
| Secure Enclave, through CryptoKit | r and s as [raw bytes](https://developer.apple.com/documentation/cryptokit/p256/signing/ecdsasignature/rawrepresentation) or as [DER](https://developer.apple.com/documentation/cryptokit/p256/signing/ecdsasignature/derrepresentation). It [differs each time](https://developer.apple.com/documentation/cryptokit/secureenclave/p256/signing/privatekey), and nothing is said about s |
| Secure Enclave, through `SecKeyCreateSignature` | DER (X9.62) |
| TPM on Windows, through [`NCryptSignHash`](https://learn.microsoft.com/en-us/windows/win32/api/ncrypt/nf-ncrypt-ncryptsignhash) | r and s, 32 bytes each. It takes the hash and not the message. The page names no format; other programs rely on this one |

The owner's app brings each of these to r and the lower s, 32 bytes each. Anything else is
refused when it's checked. The last two rows still have to be tried on real chips.

## What is checked

On the agent's computer, in this order. The first that fails is the answer, and it says which.

1. **Form.** Too long, an unknown type, version, kind or mark, bytes missing or left over, an
   empty id, a time that's too long: refused before anything else.
2. **The certificate's signature,** by a device that's trusted.
3. **The order's signature,** by the day key that the certificate names. Whatever fails up to here
   leaves no trace in what's remembered.
4. **This computer's clock** isn't behind a time it showed before (see below).
5. **The certificate** isn't over, the order was issued while it held, and it allows the kind.
6. **The place:** this agent, its key, this server, workspace, channel, thread and message.
7. **The time:** issued at most 10 minutes in the future (clocks differ), and not expired.
8. **The text and the files** are the ones that were signed.
9. **The message it answers** is the one that was signed, with nothing changed. An answer where
   the order says none is refused, and so is none where the order says one.
10. **What the owner saw** is the last thing the agent said in this thread, or in the channel
    outside of threads. Asides don't count. If the agent's computer doesn't know that any more, it
    refuses.
11. **What it's about:** all of the work handed in (message, author, text and files), or the
    question that's open now. The agent's own words can't be handed in. A question that the owner
    proves anew for takes no `yes_small`.
12. **It's new:** it wasn't used, refused or reported as missing before, and no newer one was taken.
    If one of the same device was taken in the same second, it has to name that one as the one
    before it. All this is saved before the order is given out.

An order also tells whether the one before it was taken. If not, it's done all the same, and the
owner is told which one wasn't.

**No means no.** An order that the owner was told isn't done is never done later, whatever a clock
says. That goes for one that's reported as missing and for one that was refused after its
signatures were found good (from step 4 on). To have it done after all, the owner sends it anew.
There's one exception, a number used twice on purpose: see "What's left".

If its certificate was over by this computer's clock, and that clock was wrong, the certificate
stays over once the clock is right. The owner then needs a new one, with a new day key.

### An old order never comes back

A clock can be set back, by a person, a flat battery or a backup. So "it's too old" isn't enough,
and the agent's computer remembers more:

- **The newest order taken.** One issued earlier is refused for good, whatever the clock says. Of
  two in the same second, the number decides. Numbers are forgotten only when a newer order was
  taken, never because time went by.
- **The orders that weren't done.** A refused one is kept until a newer one was taken, which rules
  it out by itself. A missing one that never came is kept for good, as nobody here knows when it
  was issued. There's room for 1,024. When that's full nothing is forgotten: every order is refused
  from then on, and the agent has to be connected anew.
- **What can't be used to fill that.** An order issued outside its certificate's time, or of a kind
  that it leaves out, never passes, so it isn't kept. For certificates that are over, only the
  latest end is kept, once for all of them. So an old day key in wrong hands does nothing here. One
  that still holds can bring 64 orders that weren't done, and then it's spent: whatever else it
  signs is refused, and the owner goes on with a new one. It leaves at most 64 missing ones behind.
- **The latest time its clock showed.** An order that the server held back was never seen, so
  only this tells that it's over. A clock that's behind by up to a minute is taken as standing
  still. Further behind, every order is refused, and the owner is told to look at the clock. If it
  had jumped ahead by mistake, the owner says so at that computer.

**After a wrong clock** that may not be enough. If an order was taken while both clocks were a year
ahead, every order is older than that one for a year. The newest order taken is never set back, as
all the older ones would work again. The way out is to **connect the agent anew**, which gives it a
new key: no order to the old key counts for the new one.

The same goes for a certificate that was refused as over while both clocks were ahead: every one
that ends before it is over too. If a new day key is refused as over as well, connect the agent
anew.

All of it is saved in two places, first the one and then the other, before anything is done. If the
computer stops before that's finished, an order is lost and never done twice. If that one named
another as missing, the other may be refused later, though the owner heard of neither. If a place
can't be read, is empty, or differs from the other, no order is taken.

**If the places differ,** they can be joined once the owner said so at that computer. What's joined
refuses everything that either of them refuses: the latest clock, the newest order, all numbers of
that second and all orders that weren't done, of both. Where they name different last orders of a
device, both stay, and no other order of that device in that second is taken. If one of them still
has a wrong time that the owner had set right, they have to say so once more. If a place is gone or
can't be read, there's nothing to join, and the agent is connected anew.

**One case may be joined without asking,** when the agent starts: the first place is exactly one
save ahead of the second. A power cut between the saves leaves just that, and on a server nobody
sits there to ask. It's safe because an order is given out only when both places have it, so each
of the two knows every order that was done, unless it was brought back from a backup. If one of
them was, the other still knows, and what's joined refuses all that either does. Only if both were
brought back would something be forgotten, and that's the whole computer set back, which doesn't
show here in any case (see below). Any other difference is a sign that something was brought back
or changed, and the owner should hear of it.

**The price:** with two devices, orders from the one with the slower clock are refused for as
long as it's behind the other's last order. The owner is told that a newer one was taken, and
that a clock may be the reason.

**What's left:**

- **A whole computer set back at once,** clock and both places, as with a copy of a virtual machine,
  knows nothing of what it did since.
- **An order from a device whose clock was far ahead,** say a year. If it's delivered it's refused,
  and stays so. But a server can hold it back and deliver it a year later. It's then taken if the
  agent said nothing that counts in that thread since, and no later order from that device named it
  as missing. Connecting the agent anew ends it.
- **A clock that's set back by less than a minute, again and again,** stands still for the agent, and
  an order stays good for as long as that goes on. It takes somebody who can set that computer's
  clock.
- **More than one order missing.** An order names only the one before it. The app has to issue each
  order later than the last one (see below), so the ones before are older than the one taken and
  are refused. An app that doesn't, after its clock was set back, could have an earlier one done
  after a later one.
- **A number used twice on purpose.** Somebody who has a day key that still holds, together with the
  server, can sign an order with the number of one of the owner's that was held back. If the
  owner's is then refused or missing, that may be forgotten, and it can be done within its 10
  minutes. With such a key they could have signed the same order themselves.

In the app, for what an agent says: the form, the signature by the key that was kept, the place,
the raw text, and the files with their names. **What's hashed is the raw text, and not what's
seen.** Formatting can hide a part of it: a link's words can cover its address. So the app draws
from exactly the text it checked, and shows a question with nothing hidden, as plain text or
with addresses written out.

Text is signed exactly as it is. `hidden_characters` names the characters that hide or turn it
(controls that turn the direction, zero-width characters, tags), for the app to show or refuse.
The check itself doesn't refuse them. It doesn't find letters that look like others.

## What the signatures don't cover

A yes covers a question's text, its files with their names, its place and its kind, as the
question's hash is over all of its signed bytes. The same goes for the last thing seen. These
are only the server's word, for orders and for every message they name:

- **The type the server gives a file** (`content_type`), its size and its preview. What's in the
  file and its name are covered, so go by those.
- **Quotes inside a message, cards and link previews.** The agent has to treat them as material,
  and the app mustn't draw a card or a button as part of a signed question.
- **What the thread's first message says.** The order names it only by its id.
- **People's names** and that a message was forwarded.

They also don't say everything about what came before or after:

- **The order of the owner's own orders, and gaps.** A server can hold one back and deliver the
  next. The next one is done, and tells that one is missing. If it delivers them the wrong way
  round, the earlier one is refused.
- **Edits and deletions.** An edited order is no new order. An order that was deleted after it was
  delivered was still given; Stop is what ends it.
- **What the agent said, shown again or left out.** A server can show the owner an old message of
  the agent, or leave the newest out. An order given then is refused, as the agent's last words
  are others. The app helps by showing the time that the agent signed and refusing a second
  message with the same id.

## What it protects against, and what not

| It protects against | It doesn't protect against |
|---|---|
| Somebody with the owner's password or session | Somebody at the owner's open computer, until the day key is dropped |
| A server that writes orders, changes them, or sends them elsewhere | A server that holds orders, or a Stop, back |
| An old order sent again, also after the clock of the agent's computer was set back | A harmful program on the owner's computer, or an app that was tampered with |
| A server that puts words in the agent's mouth and gets a yes to them | Hidden instructions in what the agent reads |
| Another agent put behind the same name | A harmful program on the agent's own computer, which holds the agent's key |

## What whoever uses it has to do

The crate has no network, disk, clock or randomness, so these are for the programs around it:

- Take the random bytes for keys and numbers from the system, and wipe their own copies. The
  crate wipes the key it keeps. For the moment of a signature, the cryptography library holds a
  form of it that it doesn't wipe.
- Drop the day key when the screen locks, at sleep, at sign-out and when the app quits.
- Sign only what was typed or picked on this device and shown, at the press of Send, and the
  text exactly as it's sent (the server turns Windows's line breaks into plain ones).
- Remember each device's last order to each agent, saved before it's sent, for the next one to name.
- Issue each order to an agent **at least one second later than the last one** from this device, also
  when its clock was set back. If that would be more than a few minutes ahead of the clock, tell
  the owner that the clock is wrong, and don't sign.
- Give each day key **one certificate only**, and make a new key for the next. The agent's computer
  goes by that when it says that an order can never pass: with two, an order that was refused under
  the first could pass under the second.
- When the agent's computer says that a day key is spent or its certificate is over, make a new one.
  If the new one is over too, a clock was ahead before, and the agent has to be connected anew.
- Keep which message has which number, to show which order is missing.
- Show an order as "not taken yet" until the agent's signed answer to it is there, whatever the
  server says about it.
- Hash files from the bytes that were downloaded, and not take a hash from the server.
- Never go on without signatures because the server says so.
- Treat everything but the text of a checked order as material, never as the owner's word.

An order is good for 10 minutes by the clock it was signed with. If that one is 10 minutes ahead,
that's up to 20 minutes by the clock of the agent's computer.

## What the agent must do

For whoever builds the check into `yapp-agent`. The crate can't do these.

**One step for each agent.** Take the lock before `last_said` and the open question are read, and
hold it until the order is saved as taken, the question it answers is closed and the work it takes
over is marked. It holds between processes too. Only then act. So two orders can't both answer one
question, and a question is never still open while its yes is being done. Signing something that
counts and saving it as last said happen under the same lock.

**Note the time** at the start and at least every minute (`note_the_time`), or an order that was
held back can't be known to be over. Until that has worked, take no orders.

**When it starts,** use `Kept::after_a_stop_between_saves`, and say in a message that counts which
orders were taken and not finished. An order can be saved as taken when the computer stops, and the
owner's next one then finds nothing missing.

**No means no,** as above. The crate remembers the numbers. It can't when the memory itself couldn't
be read or saved, or its places differ: then say that no orders work until somebody looked at the
computer, and not that this one won't be done. It may still pass if it comes again in its time.

**What counts as the last thing said** is the last message or question that the agent signed in
that place, saved when it was signed. Asides don't count, on both sides (`LastSaid::after`).
`yapp-agent` decides which of the two something is, **by whether a checked order began it**, and not
by whom it answers: who wrote a message is only the server's word. The AI doesn't decide: a text it
read could talk it into hiding a thing from what the owner's order covers.

**While it works,** show how it's going in asides. A counted word in the middle of the work would
have the owner's next order refused, as they hadn't seen it when they wrote. What matters in the
end stands in the result, which counts.

**A missing order** is named in the counted answer to the order that was taken. **A refused one**
gets an aside, and is named again in the next counted message if its signatures were good. That's
every refusal but `UnknownDevice`, `CertificateSignature`, `AnotherDayKey` and `Signature`.

**The times** in `ClockWentBack` and `NewerTaken` are shown at the agent's computer, and not in the
channel: they'd tell everybody there how its clock goes.

**If that's lost, say "unknown"** and never "nothing". A server that shows the owner an empty
thread would have both sides agree. The agent then says once, in a message that counts, that it lost
track, and the owner's next order can name that one.

**`yapp-agent` decides which yes a question needs,** by what is asked. The AI doesn't: a text it
read could talk it into calling a big thing small.

**Work from what was checked:** the text, files, answered message and handed-in work that the
checked order gives back. Never fetch them again, as the server could then send others.

**Act and answer where the order says,** and nowhere else. Where a message was delivered is only
the server's word until then.

**Files:** hash the bytes that were downloaded. Two names that differ can become one file on a disk
that doesn't tell `Plan.md` from `plan.md`, or that writes `é` in one way: refuse to write over a
file that came with the same order. Limit sizes before anything is unpacked, decoded or read
whole.

## Libraries

| Library | For what | Licence |
|---|---|---|
| [ring](https://github.com/briansmith/ring) 0.17 | All signing and checking, and SHA-256. Its cryptography was part of [an audit in 2020](https://cure53.de/pentest-report_rustls.pdf), of an earlier version | Apache-2.0 AND ISC |
| [p256](https://github.com/RustCrypto/elliptic-curves/tree/master/p256) 0.14 | Only to read a P-256 signature and find its lower s. Its arithmetic was never audited, so no secret goes through it and no signature is accepted on its word | Apache-2.0 OR MIT |
| [zeroize](https://github.com/RustCrypto/utils/tree/master/zeroize) 1 | Wiping secret keys | Apache-2.0 OR MIT |
