# Your settings, and running a community, as large popups

**Status: built.** For a day your settings filled the window ([#961](https://github.com/EliasHanken/yapp/pull/961), for
[#944](https://github.com/EliasHanken/yapp/issues/944)). The founder tried it on 2026-12-30 and
decided: no full pages, a popup as in 0.0.13, only larger. The page that runs a community is the same kind of window.

## What people get

Both lie over the app, in the middle of the window, and the app stays in sight around them, dimmed. They're 960 × 700 points where
there's room; in 0.0.13 they were 720 × 560. In a small window 16 stay free all round.

## Decided here

| Question | Pick | Why |
|---|---|---|
| The size | One constant, `LARGEST` in `paged.rs`, for both | They're one kind of window, and the size may change again |
| Closing | `Esc`, the X, a press beside it, and for your settings `⌘,` | As every dialog. There's no "Back to #general": the channel is in sight |
| What's under them | As you left it: the message, what you'd written, the thread, the page, a picture alone | They cover it, they don't replace it. Nothing there is read meanwhile |
| Going somewhere else from your settings | `⌘1` to `⌘9`, `⌃Tab`, something picked in `⌘K` and a notification put them away. A press on the app beside them only closes them | You asked to see that. A press beside a dialog closes it everywhere |
| A secret you haven't copied | Asked about first, on every one of those ways. A notification that can't ask leaves them open | It's shown once |
| `⌘K` and dialogs | Over your settings, and back to them | The camera's dialog and the share picker are a call's, and you're in your settings |
| Your call | Its box at the foot of your settings' list. The sidebar keeps its own under them | Mute and Leave have to be in reach, also by the keyboard |
| Your call in a small window | In short, where the list is narrow or the window under 480 high: the room, what's wrong, the microphone, the headphones, Leave, and the camera and the share while they're on | The full box is too wide, or leaves room for two pages of the list |
| Tab | Goes round in it | As in every dialog. The call is in it |
| Where the keys go after | What you wrote in, or what you came from by the keyboard | A gear that was clicked had them only for that |
| Push to talk | Works, but not while a page waits for a key you choose | You're still in the call |

## Not in it

Your call in the window that runs a community. Its keys work there, as in every dialog.

**Cards over it.** What lies over a large popup and wants an answer (a call that rings, "You were moved", a lost call or edit)
is reached by Tab after the popup's last control, and Tab goes on into the popup again. Esc closes the popup and answers nothing.
**One box in use.** Your call's box is drawn in the sidebar too. Only the one in Settings has the keys and the open menus then
(`Shell::uses_box`).
