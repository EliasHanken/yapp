# "This needs your yes": the card

**Status: approved by the founder** (2026-12-26), with the look and the four picks at the end. The ADR says what is built. For 0.0.10 ([#767](https://github.com/EliasHanken/yapp/issues/767)).
Code read on main at 9cff7e22a. Sizes (S, M, L) are guesses.

> **Where this plan and [ADR-0016's amendment of 2026-12-28](../adr/0016-extensions.md#amendment-2026-12-28-a-bot-asks-a-person-says-yes) differ,
> the ADR counts.** The text below stays as it was approved. The founder said yes to what the ADR marks **(new)** (2026-12-30). It says instead:
>
> | Section here | What the ADR says |
> |---|---|
> | 1, 2, 6: "Lena started it with /order" | "After Lena used /order". The server knows that Lena used it, not that the ask came of it. One use counts for one ask |
> | 2: hidden characters are refused in the exact text | In every line of the bot's, and so is what draws nothing by itself |
> | 4: the fingerprint covers everything a person reads | Not people's names, as they change: their ids. The server doesn't put it in the message |
> | 4: `until > now()` | The clock at that moment (`clock_timestamp()`), so an answer that waited for a lock doesn't count after the end |
> | 4: a lost reply can be asked for again with the same `run` | For one minute, and never after a result |
> | 4: a yes is good for an hour | At the take it's asked again whether whoever said yes still may. If not, it's void. A new token for the bot ends its asks too |
> | 4: a restored backup voids what's open | Admins also wait 24 hours again before they can answer |
> | 6: the same `client_ask_id` gives the same ask | Only if everything in it is the same. Otherwise it's refused |
> | 6: the bot gets `ask.answered` | With yes or no and the line, not with who said it |
> | 6: the log has who, the app, the action and the fingerprint | And not the ask's id, or a short text could be guessed |
> | 6: when your account goes, your answers are "someone who left" | The card says "Deleted account", and the lines you wrote go |
> | 6: an older app shows the title | One fixed sentence, without a word of the bot's |
> | 8: an update that changes an action goes back to admins in slice 4 | In slice 1. Asks end when the scope or their action is gone, or the bot has another name |
>
> It adds that a bot can't delete a card that was answered, and that [an agent never gets to ask this way](../adr/0016-extensions.md#what-a-bot-may-ask-and-where).

**In short.** A bot shows one exact thing it wants to do. Someone allowed to says Yes or No. A Yes counts once, for exactly
what was shown, and not after its time. Then everyone sees who said it and what the bot reports.

**What was decided already** (the ask, [why](2026-12-24-panels-and-consoles.md#2-the-ask) and
[how](2026-12-23-app-panels.md#8-step-3-one-level-less-deep-a-bots-promise)) holds: frozen by the server, first answer wins, No
as large as Yes, no "always allow", a dashed edge for a bot's promise. This plan makes those six steps (3a to 3f) into five
that are usable from the first, and adds that **a yes is handed out once** (section 4), **who started it**, and whose word
each line is. A plain button on a card or panel stays, for harmless things.

## 1. What people see

```
 # shop
 ┌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┐
 ╎ (SK) Shopkeeper [Bot] asks for a yes         until tomorrow 12:00      ╎  YAPP's words
 ╎      Lena started it with /order                                       ╎  YAPP's words
 ╎ Send this order?                                                       ╎  the bot's title
 ╎ To   the pottery                                                       ╎  the bot's word
 ╎ ┌ Exactly this ──────────────────────────────────────────────────────┐ ╎
 ╎ │ Hello! 40 blue mugs again, please, by the 9th.                     │ ╎  frozen, letter
 ╎ │ Same price as last time? Lena, Northside shop                      │ ╎  for letter
 ╎ └────────────────────────────────────────────────────────────────────┘ ╎
 ╎ Shopkeeper says                                                        ╎  the bot's word
 ╎   Can't be undone: a sent letter can't be taken back                   ╎
 ╎   Why: 6 mugs left, about 3 days at this pace                          ╎
 ╎ Shopkeeper promises to do this. YAPP can't check it.  [What's this?]   ╎  YAPP's words
 ╎ Owners and admins can answer.       [     No     ]  [ Yes, send it ]   ╎  YAPP's words
 └╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┘
```

*The second line is now "After Lena used /order" ([ADR-0016](../adr/0016-extensions.md#who-learns-what)).*

Someone who can't answer sees the same card, with "Waiting for an owner or admin" in place of the buttons. Afterwards it folds
to one line and its story; **Show the card** opens the whole text again:

```
 Send this order?                                                        [ Show the card ]
   Ada said yes                                    20:47
   Shopkeeper took it, and began                   20:47
   Shopkeeper says: sent to the pottery            20:48        This yes can't be used again.
```

| How it can end | What the card says |
|---|---|
| No | "Ada said no: *not this week*. Shopkeeper was told." The line is optional, and everyone sees it |
| Time is up, or the app was stopped | "Nobody answered by 12:00." "Shopkeeper was stopped." It can't be answered any more |
| Taken back | "Shopkeeper took this back: *the pottery wrote first*." |
| A yes nobody fetched | "Ada said yes, but Shopkeeper didn't come for it within an hour. The yes is void." |
| Begun, then silence for 10 minutes | "Shopkeeper began and hasn't said how it went. **Look before you ask again.**" |

## 2. Whose word is it

| YAPP vouches for | It's only the bot's word |
|---|---|
| Which bot asks, and that no person wrote the card | The title, where it goes, why |
| Who started it, **if** it came from a command or a press: the server knows that one itself | Whether it can be undone, and how |
| That the text is what was frozen, unchanged since it was first shown | That it will do this, and only this |
| Who may answer, who did, and when | How it went |
| That this yes was handed out once, for this text, in time | That it did it once: we hand it out once, and can't see more |

So the bot's own lines stand under "Shopkeeper says", and our lines are never in a place a bot can write to.

- **The button is "Yes, " and up to 24 letters of the bot's.** The word Yes is ours, so no bot can put it on a button
  that reads "Cancel". The other one is always "No".
- **Undone** has three answers, and the bot must give one: can't be undone, can be (and how), or "Shopkeeper doesn't know".
- **The exact thing is plain text, up to 4,000 characters:** no formatting, no names that become people, no links to press, so an
  address is read as it is. Text with characters nobody can see is refused, by the rule names have (`has_hidden_characters`).
- **Long text is folded after 12 lines, and Yes stays off until it was opened to the end:** "Read it all first". Yes and No also
  stay off for a second after the card appears or moves, so nobody presses a button that slid under the pointer.
- No other part of a bot's can draw this card or its dashed edge.

## 3. Who may answer

**In the first version: the workspace's owner and admins, one yes.** Roles and two people come in slice 4, with the rules
page that's approved already.

The server asks all of this again at the moment of the answer, in the same transaction, whatever the app showed:

1. A person signed in with the app. Never a bot, a webhook or an AI token.
2. In the workspace, reads that channel now, isn't timed out, and the workspace isn't locked down.
3. Owner, or admin for **24 hours** or longer. `memberships` doesn't know since when, so it gets `role_since`, set to now for
   everyone but owners when it's added. Admins can therefore answer a day after the update, and What's new says so.
4. The ask is open, its time isn't up by the server's clock, and its app runs and is still approved for asking.
5. The fingerprint the app sends is the frozen one.

If nobody who may answer reads the channel, the bot's ask is refused with that reason, so none waits for nobody.
**Whoever started it may say yes too**, if they may answer; the card shows both names. With two people, it takes two different ones.

**One yes or two (slice 4):** the rule for an action says one or two. The bot may ask for two, never for fewer than the rule.
After the first: "Ada said yes. One more is needed." When the last one comes, every earlier one is checked again. One No
from anyone who may answer ends it.

## 4. Once, for exactly this, in time

```
 bot: ask ──► open ──► yes ──► begun ──► done, or didn't work
                │       └─ an hour, nobody came: void
                └─► no · time is up · taken back · stopped
```

- **For exactly this:** the server freezes the ask and takes a fingerprint (SHA-256) of everything a person reads on the card,
  with the ask's id, the bot and the time it ends. **The app makes the fingerprint itself from what it drew** and sends it with the
  answer. If they differ: nothing happens, "This card changed. Look again." A bot can't edit an ask, only take it back and ask anew.
- **First answer wins:** one `UPDATE … WHERE state = 'open' AND until > now()`. Whoever is second sees what was answered.
- **Handed out once:** the bot hears of the yes as an event, and events may arrive twice or late. So the event isn't the
  permission. The bot must **take** the yes from the server, which gives it once, with the frozen text. A second take gets
  "taken already". A lost reply can be asked for again with the same `run`, a number the bot made for this one try.
- **Not after its time:** an answer counts until the time shown (from 1 minute to 7 days; without one, 24 hours). A yes must be
  taken within **an hour**, or it's void. So a bot that wakes up tomorrow doesn't send today's letter.
- **After a crash** between taking and doing, nobody knows. The card says so, and neither we nor the bot kit try again.
- **A restored backup** voids every open ask and every yes not taken: `restore` marks it, as planned for machines.

## 5. How it reaches people

- **The card is a message in the channel**, so it's unread like any other, and people talk about it in its thread.
- **Activity (slice 2):** a new kind, "asks for your yes", for those who may answer and read the channel. The row shows the bot, the
  title and the time left; Enter goes to the card. There's no Yes in the row: you answer where you read. It goes from
  everybody's list as soon as it's answered or over, or once you may no longer answer.
- **A notification**, like a mention and under the same settings: "Shopkeeper asks for a yes in # shop". Not what's asked, as
  the screen may be seen by others, and no button.
- **On the bot's panel in the same channel (slice 2):** its open cards stand above the page, as in the drawing of the
  Stock tab. It's the same card with the same number, so an answer in one place shows in the other.
- **Limits:** 3 open and 20 a day for each app and channel, 10 open for each app in a workspace. The same text as one refused
  within the hour is shown with "Ada said no to this at 20:47". No reminders in the first version.

**By keyboard:** the arrows reach the card like any message. Enter on it goes in, to the text first; Tab goes text, What's this,
No, Yes. The focus never starts on Yes, and **Enter on the card itself answers nothing**. Escape goes back to the list. After an answer the
focus stays on the card, and the result is read aloud. A screen reader hears the lines in the order of the drawing, with
"Shopkeeper says" before the bot's.
**A right-click**, or the Menu key: Show the whole text · Yes, send it · No · No, with a line… · Copy the text · Copy a link
to this. Yes is grey with "Read it all first" by the same rule as the button. A moderator also has Delete, which ends it.

## 6. The wire, the server, the bot kit

**Feature `asks.v1`**, a new scope `asks` ("Ask people for a yes"), and `HOST_API` 1.2. A new scope means an admin approves
before an installed bot can ask, by the rule that's there (`rules::upgrade`). The manifest names each action (`[[actions]]`
with `id = "order"` and `title = "Send an order"`), which is shown when the app is installed, and in the log.

```
POST /v1/bot/channels/{channel}/asks
{"client_ask_id": "0193…", "action": "order", "title": "Send this order?", "to": "the pottery",
 "exactly": {"type": "text", "text": "Hello! 40 blue mugs …"}, "yes": "send it",
 "undo": {"can": "no", "how": "a sent letter can't be taken back"},
 "why": "6 mugs left …", "until": "2026-12-27T11:00:00Z", "interaction_id": "0193…"}
```

| Route | Who | What |
|---|---|---|
| `POST …/asks` | The bot, with both scopes, where it may post | Makes the message. The same `client_ask_id` gives the same ask |
| `POST /v1/bot/asks/{id}/take` `{run}` | That bot | The yes and the frozen text, once |
| `POST /v1/bot/asks/{id}/result` `{went, says}` | That bot, after taking | `done` or `failed`, and one line of up to 200 characters, once |
| `DELETE /v1/bot/asks/{id}` `{says}` | That bot, while open | Takes it back |
| `POST /v1/asks/{id}/answer` `{answer, seen, says}` | A person, as in section 3 | `seen` is the fingerprint |

`MessageDto` gains `ask`: what the card shows, who may answer (`admins`), its state and its story. It's the same for every reader, so
the app works out from your role whether to show the buttons, and the server decides. The bot gets `ask.answered` and `ask.over`, without subscribing. `interaction_id` must be a use of that very
bot in that channel within the last 15 minutes, or it's refused; then YAPP writes who started it.

**Server:** `apps/asks/` with a table `app_asks` (message, installation, action, what's frozen, fingerprint, state, who answered
and when, `run`, times) and a job that ends what's over; reading an ask checks the clock too, so a late job changes nothing.
`exactly` and `does` (`bot`) are types with one kind each from the first day, so a machine's card or the server's own fits in later.

**Where it's written down:** on the card, for everyone who reads the channel. In the audit log: who answered what, which
app and action, and the fingerprint, never the text. When the message is deleted, the text goes, and the log's line stays. Your
answers are in your data export; when your account goes, they're "someone who left".

**The bot kit** does the hard part, so a maker can't get "once" wrong by accident:

```rust
let order = Ask::new("order", "Send this order?").to("the pottery").exactly(letter)
    .cannot_be_undone("a sent letter can't be taken back").yes("send it").started_by(&command);
client.ask(channel, order).await?;

bot.on_yes("order", |yes| async move {       // taken already: runs at most once for each yes
    send(yes.exactly()).await?;              // the frozen text; an error becomes "didn't work"
    Ok("sent to the pottery")
})
```

| | |
|---|---|
| Old app, new server | A message whose text the server writes: "Shopkeeper asks for a yes: Send this order? Update YAPP to see it and answer." It can't answer. *Now without the title: "Asks for a yes. Update YAPP to see it and answer." ([ADR-0016](../adr/0016-extensions.md#who-learns-what))* |
| New bot, old server | `features` in `GET /v1/bot/me` lacks `asks.v1`: the kit gives an error that says so, and **never does the thing without a yes** |
| A newer kind of ask in an older app | The fingerprint covers a format number. An app that doesn't know it shows "Needs a newer YAPP", without buttons |

## 7. What can go wrong

These become threat-model rows with the next free numbers. They and an amendment to ADR-0016 are read by someone else before slice 1.

| Threat | What stops it | What's left |
|---|---|---|
| A harmless card for a harmful thing | The frozen text, the bot's words marked as its own, the line "YAPP can't check it" | **A bot that lies.** A yes is trust in its maker |
| A yes used twice, late, or for another text | Section 4 | A bot that does it twice by itself, or without asking |
| A yes from someone who may not, or not any more | Asked again at the answer, in one transaction. No bot, no AI token. 24 hours, so a stolen admin can't make a second one | A stolen admin's own session: one yes, for something a bot offered |
| A card drawn to look like ours, or like a machine's | Only the server makes an ask. Dashed edge here; the solid one is for a machine's signature | A picture of a card in the chat. It has no buttons |
| Hidden or turned-around letters, an address that isn't what it seems | Plain text, hidden characters refused | Look-alike letters in an address |
| Pressed by accident, or out of habit | One second, read to the end, no focus on Yes, few asks | People are people |
| A private text read by many | The bot kit's guide: ask in a small channel. The card is for whoever reads the channel, no one else | A bot that asks in # general |

**Tests:** two answers at the same moment, twenty times; yes at the last second and one after; each line of section 3 refused, also
when it changes between opening the card and pressing; a fingerprint of a changed text; take twice, with the same and another `run`; a
bot that stops between take and result; the event delivered twice; app disabled while open; golden files for old and new
apps; window tests of every state at 560 and 1280, light and dark. **On screen:** Northside's shop, by keyboard and with VoiceOver.

## 8. Slices, one pull request each

| | What | After it | Size |
|---|---|---|---|
| **1** | The wire, the server, the card in the chat with its keys and right-click, the bot kit, and one small example bot. Owner and admins, one yes | **A bot can ask, and someone can say yes** | L |
| **2** | Activity, the notification, and the card above the bot's panel | People hear of it | M |
| **3** | `yapp-panel` and the Python example can ask, and **Northside's shop sends its order** | Anyone's AI can build with it | M |
| **4** | Who may do what: roles for each action, one or two people, password to loosen. An update that changes an action goes back to admins and ends its asks *(now in slice 1, and not every such update ends them: [ADR-0016](../adr/0016-extensions.md#what-a-bot-may-ask-and-where))* | Teams without only admins | L |
| **5** | What happened, as a list for each app, and Stop everything | The approved step is whole | M |

If 1 gets too long, the server goes first by itself. **Look after slice 3:** if every yes comes within a second, rethink before 4.

**Later: a moderating bot, where the server itself acts.** Not in this version. It would add:

- **Values instead of text:** "time out Sam for 1 hour", from a short list of our own. YAPP writes every word of the card, and
  the bot's part is only the reason, with a link to the message it's about.
- **The server does it in the same step as the yes,** so there's no taking and no promise: "YAPP does this". It gets a look of its own.
- **With the rights of whoever says yes,** never the bot's: only someone who could do it by hand may answer. The log names both.
- **A scope of its own** ("Suggest moderation"), a rule that nobody answers about themselves, and first only what can be undone.
- **What it needs from us now:** that `does` and `exactly` are types, and that section 3 is one function.

## 9. What the founder decided (2026-12-26: every pick)

| | My pick | Weak spot |
|---|---|---|
| **1. Begin with owner and admins, and one yes?** Roles and two people come in slice 4 | **Yes** | A helper who isn't an admin can't answer yet, and nobody can demand two |
| **2. Does everyone in the channel see who said yes or no, by name?** | **Yes**, with the line they wrote | A No in front of everyone takes some courage |
| **3. Is a yes void if the bot doesn't come for it within an hour?** | **Yes** | A bot on a sleeping laptop has to ask again. The other way, something happens long after you've forgotten it |
| **4. May whoever started it also say yes?** | **Yes**, and the card shows it | With one yes, an admin can wave their own thing through. Two people solves that, in slice 4 |

**Decided here:** the title, the text and the reason can't be edited; no reminders; no answer from a notification; limits as above.
