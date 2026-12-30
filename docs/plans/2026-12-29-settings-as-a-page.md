# Your settings as a page

**Status: built, for [#944](https://github.com/EliasHanken/yapp/issues/944)**, the first step of "your own place"
([#941](https://github.com/EliasHanken/yapp/issues/941)).

## What people get

Settings fill the window instead of lying over it. Their list is where the sidebar is, the page is beside it, and the rail
stays. The top of the list leads back to where you were: "‹ Back to #general". `Esc`, `⌘[` (`Alt+←`) and a mouse's back button
do the same.

## Decided here

| Question | Pick | Why |
|---|---|---|
| What they are to the rest of the app | A dialog still, drawn where a page is | What waits for a dialog waits for them: nothing under them is read, nothing opens by itself over them |
| What's under them | As you left it: the message, what you'd written, the thread, the page, a picture alone | They cover it, they don't replace it |
| Going somewhere else | A click in the rail, `⌘1` to `⌘9`, `⌃Tab`, something picked in `⌘K` and a notification put them away | You asked to see that |
| The workspace that's open already, in the rail | Puts them away too | A click there that did nothing would look broken |
| A secret you haven't copied | Asked about first, on every one of those ways. A notification that can't ask leaves them open | It's shown once |
| `⌘K` and dialogs | Over them, and back to them | The camera's dialog and the share picker are a call's, and you're in your settings |
| Your call | Its box at the foot of the list, with all its buttons. In a window under 760 wide or 480 high it's in the rail | As with the sidebar: one place, never two. In a low one it left room for two pages of the list |
| A hidden sidebar | The list is there all the same, and the sidebar stays hidden after | Without it there's no way to another page |
| What else is at the top of the page (that you share, offline) | A line over the list and the page | It must be seen here too |
| Tab | Goes round the whole window, as on Activity | It's a page: the rail and the call must be in reach |
| Where the keys go after Back | What you wrote in, or what you came from by the keyboard | A gear that was clicked had them only for that |
| Push to talk | Works, but not while a page waits for a key you choose | You're still in the call |

## For the next step

Running a community gets the same frame. What fills the window is in `paged/fills.rs`: a view says so with `Paged::fills`,
and gets the way back, the wide list, the call's place and the line over the page. What puts such a page away and asks first
is in `settings_page.rs`, and knows only your settings so far.

## Not in it

Running a community as a page, hiding the sidebar, moving anything out of the sidebar.
