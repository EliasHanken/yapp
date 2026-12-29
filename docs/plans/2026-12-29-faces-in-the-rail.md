# The people you talk with, in the rail

**Status: taken out again.** It was in 0.0.12 only ([#958](https://github.com/EliasHanken/yapp/pull/958)): the founder saw
the faces in use and didn't like them there. Direct messages and friends are in the sidebar, as before. What follows is
how it was. The direction was approved in [#941](https://github.com/EliasHanken/yapp/issues/941) (section 2, step 5 of
"your own place").

## What people get

At most four faces at the bottom of the rail, over your call when that's there. A press opens the conversation, from
whatever you look at. They're always there, not only when somebody has written.

## Who has a spot

| When | What happens |
|---|---|
| The first time | The four who talked with you last, the last one at the bottom |
| Fewer than four | A new one comes on top, so no face moves |
| Somebody else talks with you | They take the spot of the one who has been quiet longest |
| The pointer or the keys are on the rail, or a menu from it is open | Nothing changes or moves until they've left |
| Without a connection, and each time it's back (a start, a computer that slept) | Nobody comes or goes until this device has the messages it missed, or has been online for 10 seconds |
| "Keep here", in the menu of a face | They have the spot until you say otherwise, also if you keep all four |
| You block them, or leave the group | They go at once. The next in line has the spot. If the keys were on that face, they go to the next one, or else to the message box |

- **Quiet** is how long since the newest message in the conversation, yours too. The server lists conversations by when they
  were begun, so this device goes by the messages it holds. One it holds nothing of counts as quietest. Replies in a thread
  don't count.
- Requests, those you've blocked, deleted accounts, groups of only those and conversations with nobody left in them never have a spot.
- The spots and what's kept are this device's, for each account, in `LeftAt`.

The rules are plain functions over ids (`faces/spots.rs`), so they're tested without a window.

## What a face says

- A dot, as a workspace has, for new messages. No number, and none for a muted conversation.
- Their status at the bottom right, and a wave at the top left while they wave at you.
- A ring while their conversation is open. A group has the pictures of two in it.
- To a screen reader: a list "People you talk with", then "Maya, online, new messages", and "kept" if you keep them there. `Tab` reaches them after the
  workspaces.
- A right-click, the Menu key or ⇧F10 has "Keep here", then the menu we have for that person or group. It lies over
  the faces, so their name is at its top.

The dot on the sidebar's button is for what only the sidebar tells, so it leaves out what a face in sight says.

## Under a hand

A press must never open somebody who wasn't there a moment ago, so with a hand on the rail:

- A call that ends leaves its place empty under the faces, also when the sidebar over the page has it now. How many faces
  there are stays too.
- A call that starts is there at once, over the faces: the workspaces give up the room. It goes under them once the hand
  has left.
- A pointer that rests there counts also after a menu or Settings lay over it. The window hears the pointer, not the rail.

A face takes no second press whose first was on something else, and a double-click only opens: the face doesn't say that
there's a call, and joining one opens your microphone.

## In a low window

The workspaces scroll. Once there's room for only three of them, the faces go one at a time: first those with nothing new, the
quietest first and those you keep last, then those who wrote. Your call never goes. In the lowest window there is
(400) that's all four faces without a call, and three with one.

## Not in it

The conversation beside the page, your own place, and moving anything out of the sidebar.
