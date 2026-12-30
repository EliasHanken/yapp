# The sidebar beside, away or over

**Status: the direction is approved in [#941](https://github.com/EliasHanken/yapp/issues/941)** (section 6, steps 3 and 4 of
"your own place"). Nothing leaves the sidebar here, and the rail gets no faces.

## What people get

A page or a call can have the whole window. The sidebar goes away with ⇧⌘B (Ctrl+Shift+B) or the button at its top, and comes
back the same way. In a small window it's away by itself. The rail always stays.

| The sidebar is | When | What's drawn |
|---|---|---|
| **Beside** | there's room, and you didn't hide it | As before |
| **Away** | you hid it, or the window is under 760 wide | A button at the top left of the page. Your call is in the rail |
| **Over** | it's away and you pressed the button | It lies over the page, which is dimmed. The page doesn't move |

## Decided here

| Question | Pick | Why |
|---|---|---|
| What's remembered | Only that you hid it, in `LeftAt` beside the details panel | It's this device's, as that is. A small window changes nothing of it |
| 760 | Rail 56, sidebar 236, and 468 for the page | Under that a message box with its buttons gets tight |
| The key | Beside or not. In a small window: over or away | There's no room beside there, and the key must do something |
| The button in the sidebar while it's over | With room: it stays beside from now on. In a small window: away | Else the mouse had no way back to beside |
| When over ends | A channel, page or dialog opens; Esc; a press on the dimmed page | |
| Another workspace, while it's over | It stays | You want that one's channels |
| Tab, while it's over | Rail and sidebar, never the dimmed page | As under a dialog: never to what's covered |
| Where the keys go | The button, if they were on it. After Esc, what had them. After Enter on a row, the button at the top left | Not the message box after Enter: a second one would send what's written there |
| Pages with a header of their own | The button has a narrow column at their left | One place for all of them, and nothing in each page to keep right |

## The call in the rail

Room, microphone and leave, only while the sidebar is away. They're the call box's own: the same microphone button, and the
same line about how the call is (`Shell::how_your_call_is`), which is the room's hint and colour here. So muted, muted by a
moderator, "Hold V to talk", no microphone and a bad connection say the same in both. Your camera is there too while it's on:
what others see of you never hides. What else the box has a line for is in the room's words and colour, and read out: that
your mute didn't reach the server, whom you talk aside to and how that stands, who talks aside to you, and whom you can't
hear. While you hold an aside the room has its sign, and pressing it lays the sidebar over the page, where the chip is. An
aside held by Enter stays held as the sidebar goes; one held with the mouse is let go of, as the release couldn't be heard.
That the app is about to leave a call you're alone in, with Stay, and that it did, is a line at the top of the page
meanwhile. The rest is one press away, in the sidebar over the page.

## A double-click on a row

The first click opens the channel and the sidebar goes from over the page at once. The second is still the row's: it joins
the call as always, and is never a press on the page that's there by then.

## Unread

The rail's dots and numbers are as before. Direct messages, Activity, requests, followed threads, reminders that
are due, a friend who waves and a new version are told of only in the sidebar, so its button has a dot while something new waits there.

## Not in it

Faces in the rail, your own place, moving anything out of the sidebar, changing its width, settings as pages.
