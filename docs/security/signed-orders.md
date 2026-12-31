# Signed orders

The owner of an agent signs what they write to it, on their own device. The agent's computer
checks that before it does anything. So a stolen password, or a server that was broken into,
can't give an agent orders.

**State:** the format and the checks are a crate, `crates/agent-orders`. Nothing uses it yet:
the app doesn't sign and `yapp-agent` doesn't check. This page describes version 1.

## Who has which key

| Key | Kind | Where it is | What it signs |
|---|---|---|---|
| Device key | P-256 | In the chip of the owner's device. It can't be copied out | The day's certificate, after a touch |
| Day key | ed25519 | In the app's memory, 12 hours at most | Orders |
| Agent key | ed25519 | On the agent's computer | What the agent says |

When an agent is connected, its computer keeps the device's public key and the app keeps the
agent's. Neither is ever taken from the server later.

One order goes like this:

1. The agent signs its message or question. The app checks it against the text it draws, and
   only then shows it as the agent's.
2. The owner writes, and presses Send. The app signs the exact text, the files, the place, the
   time, and the hash of the last thing of the agent that was on the screen.
3. The order travels with the day's certificate. The agent's computer checks both.

## The format

What travels is **the signed bytes, then the signature of 64 bytes**. The bytes that were signed
are the ones that are read. Nothing is written anew to be checked, and there's no JSON to tidy.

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
| 1 a message, 2 a question that a day key may say yes to, 3 a question that needs a new touch | 1 |
| Hash of the text's UTF-8 bytes | 32 |
| Hash of each file with its name, in the order shown | list of 32, at most 10 |
| Issued | 8 |

An order names it by the SHA-256 of these signed bytes, without the signature.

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
| `yes_big` | `81` | Only the device key, with a new touch |
| `policy` | `82` | Only the device key, with a new touch |
| `device_add` | `83` | Only the device key, with a new touch |

The last three have a code so that they can be refused by name. What they hold comes later.
A no, Stop, and taking a right away need no signature: safety doesn't wait for a key.

**Names of keys and servers** are the SHA-256 of a beginning and the value:

| Name | Beginning, with a zero byte after it | Value |
|---|---|---|
| Agent's key | `yapp/agent-key/1` | The public key, 32 bytes |
| Day key | `yapp/day-key/1` | The public key, 32 bytes |
| Device's key | `yapp/device-key/1` | The public key as `04`, x and y, 65 bytes |
| Server | `yapp/server-address/1` | Its address, such as `https://chat.example.org` |

Both sides use the address that they connect to themselves, not a name the server gives.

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

1. **Form.** An unknown type, version, kind or mark, bytes missing or left over, an empty id, a
   time that's too long: refused before anything else.
2. **The certificate:** by a device that's trusted, with a right signature, and not over.
3. **The order's signature,** by the day key that the certificate names.
4. **The order was issued while the certificate held,** and the certificate allows its kind.
5. **The place:** this agent, its key, this server, workspace, channel, thread and message.
6. **The time:** issued at most 10 minutes in the future (clocks differ), and not expired.
7. **The text and the files** are the ones that were signed.
8. **The message it answers** is the one that was signed, with nothing changed. An answer where
   the order says none is refused, and so is none where the order says one.
9. **What the owner saw** is the last thing the agent said here.
10. **What it's about:** all of the work handed in (message, author, text and files), or the
    question that's open now. A question that needs a new touch takes no `yes_small`.
11. **The number** wasn't used before. It's kept in the same step, and used up only by an order
    that passed all the rest.

In the app, for what an agent says: the form, the signature by the key that was kept, the place,
the text as it's drawn, and the files with their names.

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

## What it protects against, and what not

| It protects against | It doesn't protect against |
|---|---|
| Somebody with the owner's password or session | Somebody at the owner's open computer, until the day key is dropped |
| A server that writes orders, changes them, or sends them elsewhere | A server that holds orders, or a Stop, back |
| An old order sent again | A harmful program on the owner's computer, or an app that was tampered with |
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
- Keep used numbers over restarts, in one step with looking them up, and the time of the newest
  order in another place, so that a computer brought back from a backup takes no old one.
- Hash files from the bytes that were downloaded, and not take a hash from the server.
- Never go on without signatures because the server says so.
- Treat everything but the text of a checked order as material, never as the owner's word.

## Libraries

| Library | For what | Licence |
|---|---|---|
| [ring](https://github.com/briansmith/ring) 0.17 | All signing and checking, and SHA-256. Its cryptography was part of [an audit in 2020](https://cure53.de/pentest-report_rustls.pdf), of an earlier version | Apache-2.0 AND ISC |
| [p256](https://github.com/RustCrypto/elliptic-curves/tree/master/p256) 0.14 | Only to read a P-256 signature and find its lower s. Its arithmetic was never audited, so no secret goes through it and no signature is accepted on its word | Apache-2.0 OR MIT |
| [zeroize](https://github.com/RustCrypto/utils/tree/master/zeroize) 1 | Wiping secret keys | Apache-2.0 OR MIT |
