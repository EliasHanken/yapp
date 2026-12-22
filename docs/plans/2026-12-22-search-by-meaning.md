# Finding a message by what it meant

You remember that someone said where the spare key is, but not the words. A design only: our
code was read on main at b81efc00; no model was downloaded or run. **To verify** marks what
wasn't tried, **estimate** what wasn't measured.

## The short version

- **Improve ordinary search first.** Today it misses things for simple reasons: an accent, an
  ending, one word too many. Fixing that is about four days, adds nothing to the app's size and
  works on every message.
- **A model doesn't fit in the app.** 62 MB installed today, 100 at most. The smallest one worth
  having that knows Norwegian adds about 76 MB. It could only be an extra download.
- **Then test, and maybe stop.** Fifty real questions decide whether a model is worth building.

## Why search misses today

`apps/server/src/search.rs` wants **every** word, each as a word or its beginning, newest first.

| You type | It was written | Today | After |
|---|---|---|---|
| `bringing games` | "I'll bring the game" | Nothing | Found: word endings |
| `kafe` | "møtes på kafé" | Nothing | Found: accents |
| `where is the spare key` | "key's under the pot, the spare one" | Nothing: "where", "is" must be there | Found: most of the words |
| `wendesday` | "see you Wednesday" | Nothing | "Did you mean Wednesday?" |
| `budget` | a file, budget-2026.xlsx | Nothing: only text and titles | Found: file names |
| `car trouble` | "the Volvo won't start" | Nothing | **Still nothing: this needs a model** |

Only the last row is meaning. The other five are the search box being too strict.

## What a person does and sees

```text
Search  where is the spare key
  1 message has every word
    Mira · # house · 3 May    the spare key is where the …
  Close matches
    Jonas · # house · 12 Aug  key's under the pot, the spare one
    Ola · # trip · 2 Feb      I have a spare key for the car
```

Exact matches come first, newest first as now. **Close matches** come below under their own
heading, those with most of your words first, so a loose match never pushes out an exact one.
There is nothing to turn on.

## Goals, limits, failure

**Goals:** a half-remembered sentence finds its message; the same in Norwegian as in English;
no message leaves our server or your device for it.

**Left out:** answers written by AI, search in pictures and voice messages, lists of words with
the same meaning (nobody would keep them up), and reading what people search for.

**A failure if** exact search gets slower or worse, or someone sees a word from a channel they
can't read.

## Ways to build it

| | Finds the Volvo | Cost | Size of the app | Messages it covers | Privacy |
|---|---|---|---|---|---|
| **A. Better ordinary search** | No | 4 days | None | All you can read | As today |
| B. A model on the server | Yes | 8–10 days, estimate, and memory on a 4 GB machine that also runs the database and calls | None | All you can read | The server keeps numbers that say what each message is about. Impossible for encrypted messages |
| C. A model on the device | Yes | 8–10 days, estimate | An extra download of 76–125 MB | **Only what this device has fetched**, not all history (ADR-0004) | Best: nothing new leaves it |
| D. An outside company's model | Yes | Small | None | All | Ruled out by the founder |

**Pick: A now. Then the test. If it says so, C,** as an extra people choose to download.

### The models, from their own pages

| Model | Licence | Smallest ready file, with its word list | Languages | Retrieval score |
|---|---|---|---|---|
| [blink-multilingual-64M](https://huggingface.co/minishlab/blink-multilingual-64M), [int8](https://huggingface.co/minishlab/blink-multilingual-64M-int8) | MIT | 64 + 12 = **76 MB** | 117, Norwegian named | 47.5 |
| [Granite 97M r2](https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2) | Apache-2.0 | 98 + 25 = 123 MB | 52 trained for search, Norwegian named | 59.6 |
| [bekko a8m](https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m) | MIT | 130 + 34 = 164 MB (a 106 MB file exists, marked not recommended) | "100+" | 56.2 |
| [multilingual-e5-small](https://huggingface.co/intfloat/multilingual-e5-small) | MIT | 118 + 17 = 135 MB | 94, Norwegian named | 50.9, by Granite's page |
| [potion-base-8M](https://huggingface.co/minishlab/potion-base-8M) | MIT | 30 MB | English: made from an English model | – |

Scores are each maker's own, on a public test of 18 search tasks, higher is better. They
measure articles and web pages, not chat, and none of the pages read gives one for Norwegian.

- **Why so big:** knowing many languages means a big word list. English alone fits in 30 MB.
- **Speed.** Blink only looks words up and averages them, "many orders of magnitude faster" than
  the others by its page; no laptop figure. Bekko a8m does 364 texts a second on a fast desktop
  processor and 33 on a Raspberry Pi 5, by its page. So 100,000 cached messages take from about
  5 minutes to 50, once, in the background. On an ordinary laptop: to verify.
- **Running it:** blink needs [model2vec-rs](https://crates.io/crates/model2vec-rs) (MIT), or a
  little code of our own over `safetensors`, already in our tree, plus `tokenizers`. The others
  need a runtime such as [ort](https://crates.io/crates/ort), which adds to the app; size to
  verify. On the server, [pgvector](https://github.com/pgvector/pgvector) would mean another
  Postgres image than ours.
- **Chat is hard for models.** "Yes, that one" means nothing alone, so messages must be read
  together with those around them. No model fixes this for us.

## How A works

**Accents.** Postgres' own [unaccent](https://www.postgresql.org/docs/current/unaccent.html)
turns é into e, å into a and ø into o. A search setup `yapp` (unaccent, then today's `simple`)
replaces `simple` in the generated `search` columns, and the query goes through the same one.
The migration rewrites the `messages` table: seconds at our size (estimate), and to be timed on
a copy first. That our pinned Postgres image has `unaccent` is to verify.

**Endings, on the query only.** Stored words stay as written. Each query word is also tried as
its stem: `games` becomes `games` or `game…`, by Postgres' built-in
[Snowball stemmers](https://www.postgresql.org/docs/current/textsearch-dictionaries.html), about
thirty languages with Norwegian among them. The app sends the computer's language; English is
always tried too. Irregular words (`bok`, `bøker`) aren't helped.

**Close matches.** Only when exact ones don't fill the page. Any of the words may match, and the
newest 2,000 candidates are sorted by how many words they have, then by date. The cap and today's
3-second stop keep a common word from tying up the database.

**Did you mean** comes from **this device's** cache, which has a three-letter index already
(`cache/schema.sql`, `messages_fts`). Asking the server for similar words could show a word from
a private channel; the device only holds what you could read.

**File names** get a small index of their own, and `has:file` and `has:link` join `from:`, `in:`
and `when:`.

**Protocol**, feature `search.close.v1`: the request may carry `lang` and `close=true`; the
answer gets a second list, `close`. Older apps and servers go on as now.

**Who may see what:** the same `readable_predicate!` inside the same query, for both lists and for
file names. AI tokens keep their narrower reach; their `search_messages` tool gets the better
matching with it.

**Offline** the cache is searched, as today. **Accessibility:** both headings are read out, with
counts. **Storage:** no new column for messages, only a small index for file names.

## The test that decides

After A, the founder and friends write **50 things they once looked for**, in Norwegian and
English, with the message each should find. Kept on their own computers, never in the repository.

- **40 or more in the first five results:** stop. Meaning would add little.
- **Fewer:** run the same 50 through blink and Granite, one day, outside the app. Build C only if
  a model finds at least **8 more**.

If C is built: Settings › Search › "Find by meaning (76 MB)", off by default, deleted with one
click. One number list a message, 256 bytes with blink, so 26 MB for 100,000 messages, in the same
cache as the messages and deleted with them. Its hits join Close matches; the page says "in what
this device has".

## Slices, a day each

| | What | Useful alone |
|---|---|---|
| 1 | Accents and endings, with a Norwegian and an English test set | Yes |
| 2 | Close matches, server and app, timed on a large made-up history | Yes |
| 3 | File names, `has:file`, `has:link` | Yes |
| 4 | Did you mean, from the cache | Yes |
| 5 | The test of 50, and a page with the result | It decides |

## Decided here

No language setting. Exact always above close. No model on the server: it would be dead weight
the day direct messages are encrypted. Slices 1 and 2 needn't wait for "Later": they fix something
people meet every day.

## Questions only the founder can answer

1. **Is better ordinary search enough for now?**
   a) Yes, then the 50 questions decide (**my pick**: five days, and it may end there).
   b) Go straight on to a model: 8 to 10 days more, for the last row of the first table.
2. **If the test says a model helps, may it be an extra download?**
   a) Yes, off until you ask for it, not counted in the 100 MB (**my pick**: 76 MB on disk for
   those who want it). b) No: the app never goes over 100 MB in any way, and meaning is left out
   until models are smaller.
