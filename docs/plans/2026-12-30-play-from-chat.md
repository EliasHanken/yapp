# Play from the chat: the build spec for step 1

**The founder approved the look and all four picks** on 30 December 2026
([#1033](https://github.com/EliasHanken/yapp/issues/1033)): the card is the asker's own message, it lasts an hour, direct
messages come as step 3, and step 1 comes without asking one person by name. Two pull requests: the server, then the app.

**A card** is a message with a game on it, as a poll is one with options. Whoever may write in the channel presses **Play**
and sits at its table. The card knows no rules of any game.

## The wire: `games.card.v1`

`crates/protocol/src/play_cards.rs`, and `card` stands on `MessageDto` as `play`.

```rust
pub struct PlayCardDto {
    pub game: SeatGameDto,            // with `places`, new: how many can play at one table, if its maker says
    pub table: Option<GameTableId>,   // where Play leads now; none: nobody has sat down yet
    pub until: OffsetDateTime,        // an hour after it was sent
    pub began: bool,                  // two or more have sat at that table
}
```

| Route | What |
|---|---|
| `POST /v1/channels/{id}/play-cards` | `{ client_message_id, game_id, words? }`, answered as a post is |
| `POST /v1/channels/{id}/messages/{message_id}/play` | Take a place: `{ card, rev, seat? }`. **No `seat`: there was none to have,** and the card says why. That's no error |

`play_card.changed { channel_id, message_id, rev, card }` tells the channel's readers.

**Who plays isn't on the card.** The app has the seats already (`game.snapshot`, `game.joined`, `game.left`) and looks up
who sits at `table`. So the server still stores nobody's playing, and after a restart, when there are no seats, no card can
say "playing". The first of these that's true:

| State | When |
|---|---|
| Taken back | The message is deleted, and the card with it |
| Full | As many sit at the table as have a place |
| Playing | It `began`, and somebody sits there |
| Over | It `began`, and nobody sits there |
| Too old | It's past `until` |
| Wants to play | Somebody sits there, or the asker sits at that game in the channel |
| The asker left the board | Otherwise. Play opens a new table, the card leads there, and whoever presses waits |

**The words:** `body` is "Wants to play Chess.", or "Wants to play Chess: @Bo before dinner?". The server writes the first
part, without the asker's name: that stands beside the message, changes, and could itself read as a mention. An app that
knows cards leaves that part away.

**Later steps** add fields and change none: `asked` (one person), `result`, and watching beside `places`. A server that
refuses somebody answers without `seat` then too, so an older app shows a card and never an error.

## What such a message does

| | |
|---|---|
| Who may send one | Whoever may write there and play there: time-outs, slow mode, lockdown, read-only channels, the community's games switch and the word filter count (the filter blocks it, and never holds it for review) |
| Where | A community's channel. Not a forum, a thread or a conversation |
| Bots, webhooks, agents, scheduled messages | Can't make one: only the route above does, and it wants a person's session. Buttons on a bot's message only tell the bot |
| Editing | Refused, as an event's text is. Forwarding too, as a poll |
| Search, pins, saved, For you, notifications, export | An ordinary message, by its words |
| Blocks | With one between whoever presses and whoever asked, either way round, Play gives no place. The answer is the one for a game that's over, so it doesn't speak of the block |

## In the app

"Play a game…" in the + menu, `/play` and **Ask #channel…** in the list of games open one small dialog: which game, and what
to say. `/play chess before dinner?` has both filled in. Once it's sent, whoever asked sits down by pressing their own card's
Play, unless they play something else.

| On the card | |
|---|---|
| **Play** | Whenever there's a place |
| **Show** | Your board is on this computer |
| **Play again** | It's over or too late: the dialog with that game chosen |
| Why there's no button | Games are off, waiting or not made for this system, only some may write there, the game is gone, no place is free, or you play it on another device |

Pressed while you're at another game, or with that game's own window open, Play asks for the place first. Only with one do
you leave where you are. Without one, or without an answer, all stays as it was, and that's said.

The foot is as high either way, so the messages don't move when somebody sits down. A card that was done before you came is
one line; one that ends while you're there keeps its height until you open the channel again. A low one stays low without a
connection, and grows only if somebody turns out to sit there. A right-click and ⋯ have the same in
words, and **Take it back** for whoever asked. If Play came too late, the card shows what the server answered until there is
news of it.

## Threats

| | |
|---|---|
| **A forged card** | The game's name, the state and the table come from the server's own rows. A request can't name them |
| **Learning of a hidden channel** | Pressing asks what sitting down asks, first. No channel, no message, a message elsewhere and one without a card are all `not_found` |
| **Two press at once** | The channel's row is held, as for a vote, and the hub gives out places under its own lock. One gets the last place |
| **An empty table, two press** | The first opens a new one, the second finds it on the card |
| **Pressing without the right to play** | Asked again once they sit, as for every seat |
| **Many cards or presses** | The limits of messages and of sitting down. The server still carries 20 games with more than one person |
| **Who plays what is kept** | Only that a game began, never with whom |

## Not in it

The result, asking by name, conversations, watching, "Playing now". A game that people started from the line above the chat
at a table of their own changes no card.
