# Right-click menus and editable details

**Whatever has buttons answers a right-click with the same actions in words.** The same words, in the same order, and only what works now. Moving about (arrows, scrolling, going to a place in a video) isn't an action on the thing and gets no row.

What you can do to each thing in YAPP, and what you can change about it. One page, so menus stay the same everywhere and nothing is only reachable by mouse.

Founder, 2026-12-18: "write down right click actions and editable details like for voice channels, and channels etc". This is the plan, built one small slice at a time in today's look.

**What a tick means.** ✅ is a row you find in that menu today. A row without one isn't there; where you can do the same somewhere else, the notes say where. In the tables of editable details, ✅ is something you can change today. Checked against the app on 2026-12-25; whoever changes a menu changes its row here in the same pull request.

## Rules for every menu

1. **One menu, three ways in.** Right-click, the row's ⋯ button and the keyboard (the Menu key or ⇧F10 on the focused row) open the same menu. Nothing is only in the right-click menu.
2. **Same order everywhere.** Open or go first, then the everyday actions, then copy, then settings, then the dangerous ones last, in red, after a line.
3. **Only what you may do.** A member doesn't see admin actions; there's no greyed-out row. If an action is off for a reason you can fix (the server is too old, you're offline), it shows with that reason in words.
4. **Short.** At most about ten rows. A second level only for a choice of options (Mute for…, Notify about…), never for more actions. It opens beside the menu, which stays: when the pointer rests on its row, at a click, or with → or Enter. ←, Escape, the back key and a mouse's back button close it, and then the keys are on the row it was opened from. On its way there the pointer may cross other rows. In a window with no room beside the menu, it takes the menu's place and starts with Back. The keys stay on their row while others come and go.
5. **Each row says its key.** If an action has a shortcut, the menu shows it on the right, so the menu teaches the keys.
6. **Dangerous means asked.** Delete, Remove, Ban and Leave ask first with what will happen and whether it can be undone. Things that can be undone don't ask; they show Undo in a toast.
7. **Screen readers.** The menu is a menu with menu items; the row it came from keeps focus when it closes.
8. **Calm.** It opens where you clicked, instantly, with no animation over 120 ms, and closes on Escape or a click outside.

## Text channel

Right-click on the channel in the sidebar, or the channel name in the header.

| Group | Row | Who | Notes |
|---|---|---|---|
| Open | Mark as read ✅ | everyone | Only when it has unread messages |
| Everyday | Mute ✅ / Unmute ✅ · for 1 hour, 8 hours, a day, until I turn it back on ✅ | everyone | The timed choices need a server with `mute.timed.v1`; older servers get on and off |
| | Notify about… ✅ mentions and unread count ✅, mentions only ✅ | everyone | Mentions only is a mute; "all messages" and "nothing" need a notify level on the server |
| | Invite people ✅ | who may invite; anyone in a private channel | Opens the invite with this channel picked; in a private channel, adds people to it |
| | Pin to top of the sidebar | everyone | Your own order, only for you |
| Copy | Copy link to the channel ✅ | everyone | A `yapp://channel/…` link; opening it in the app comes next |
| Settings | Edit channel ✅ (name ✅, topic ✅, slow mode ✅) | admins; moderators for the slow mode | Opens the channel's details. A moderator finds only the slow mode there |
| | Add a panel… ✅ | admins, on a server with panels | A bot's page beside the chat |
| | Who's kept out… ✅ | who may keep people out of a channel | |
| | Move… ✅ (up, down, to a section, to a new one) | admins, with `sections.v1` | Also by drag, and ⇧⌘↑ ⇧⌘↓ on the row |
| Danger | Leave the channel ✅ | members of a private channel | |
| | Delete the channel | admins | Asks; says how many messages go with it. Waits for the server to delete channels |

**Editable details** (Details panel, Edit channel):

| Detail | Who can change it | Today |
|---|---|---|
| Name | admins | ✅ |
| Topic | admins (and members if the admin allows it) | ✅ for admins; letting members is to build |
| Who can see it: everyone, or only some roles and people | admins | ✅ on Who can see and use it, with `channel.access.v1`; older servers set it at creation only |
| Who may post: everyone, or only some roles (announcements) | admins | ✅ on Who can see and use it, with `channel.access.v1` |
| Slow mode: one message per 5 s up to 6 h per person | admins, moderators | ✅ |
| Your notify level | you | ✅ |
| Your mute | you | ✅ |

## Voice channel

Right-click on the voice channel in the sidebar ✅ or its name in the header ✅. On its call bar is to build: there, in the call box and in the rail a right-click on the microphone, headphones, camera or share opens that button's quick settings ✅, as resting the mouse on it does.

| Group | Row | Who | Notes |
|---|---|---|---|
| Open | Join voice ✅ / Leave voice ✅ | everyone | "Switch to this call" ✅ when you're in another call |
| | Join muted ✅ | everyone | Joins with your microphone off |
| Everyday | Tell me when someone's here ✅ | everyone | A bell on the room, only for you |
| | Invite people ✅ | who may invite; anyone in a private one | |
| | Mute the chat | everyone | The voice channel's text, not the call |
| Copy | Copy link to the call ✅ | everyone | Opens the app and asks before joining (as invites do ✅); opening comes next |
| Settings | Edit voice channel ✅ | admins; moderators for the slow mode | As for a text channel |
| | Who's kept out… ✅ | who may keep people out of a channel | |
| | Move… ✅ (up, down, to a section, to a new one) | admins, with `sections.v1` | Also by drag, and ⇧⌘↑ ⇧⌘↓ on the row |
| Danger | Leave the channel ✅ | members of a private one | Asks |
| | Disconnect everyone | admins | Asks |
| | Delete the voice channel | admins | Asks; disconnects anyone in it. Waits for the server to delete channels |

A double-click on its row in the sidebar joins it as Join does ✅; the first click opens it at once. The room you're in only opens. A conversation with a call going on is joined the same way, but one that is ringing you only opens: Answer has its button.

A temporary room has the same menu, with Rename the room ✅ for Edit, and End the room ✅ (asks) last, for its maker and moderators. It has no invites of its own.

**Editable details:**

| Detail | Who | Today |
|---|---|---|
| Name | admins | ✅ (same editor as text channels) |
| Topic | admins | ✅ |
| Slow mode, for its chat | admins, moderators | ✅ as for a text channel |
| Most people at once (2–99, or no limit) | admins | to build |
| Audio quality: speech (default) or music | admins | to build; music keeps stereo and turns off noise suppression |
| Who can join, speak, share and turn their camera on: everyone, or only some roles | admins | ✅ on Who can see and use it, with `channel.access.v1` |
| A stage: only who's invited up speaks | admins | later |
| Your own volume for the channel's sounds (join and leave) | you | to build; Settings › Sounds has one for all of them |

## A person in a call

Right-click on someone's tile or face in a call, or on their row under the voice channel in the sidebar. It's the person menu below, with these rows for the call.

| Group | Row | Who | Notes |
|---|---|---|---|
| Open | Message ✅ | everyone | |
| | View profile ✅ | everyone | |
| | Ring Mira again ✅ | everyone in a conversation's call, on the tile of someone who isn't in it | Rings only them. Not while the call's first ring goes on; dimmed while it rings them, and for a while after they didn't answer or declined. The tile has it as a button too, where there's room |
| Only for you | Volume (0–200 %) ✅ | you | |
| | Mute for me ✅ | you | |
| | Listen ✅ / Stop listening ✅ (⇧⌘L) | you, in a call with them, while they share only a sound; not if you blocked them | Says that others see it. While you listen: how loud it is for you, and Quieter while people talk. The menu's end says who listens |
| | Share another program's sound… ✅, Stop sharing the sound ✅ (red) | on yourself, while you share one | |
| | Mute their sounds ✅ | you, in a call with them | What they play from the soundboard |
| | Pop out ✅, Put back in the call ✅ | you, in your call with them, on macOS and Windows | Their tile in a small window that floats over other apps (`pop_out`). Its place in the call has the same menu, with Go to its window ✅ in it, and Put back at every size. The place of a popped-out share has a menu with those two, then Bigger and Move the tile ✅ as on every tile. The small window's own menu: Put back ✅, Stop watching ✅ (a share), Larger ✅, Smaller ✅, Next corner ✅ (after the last, the next display; a share gets as large as its display), Go to YAPP ✅ (the keyboard back, the tile stays); "Go to a popped-out tile" in the search gives it the keyboard |
| Danger | Move to ✅ (a voice room) | who may move people | |
| | Mute for everyone ✅ (15 minutes, 1 hour, 1 day) | who may mute people | |
| | Disconnect… ✅ | who may disconnect people | Asks |

From their tile or face on the stage, the menu ends with a line that isn't an action ✅: how long their voice takes to reach you and how good the connection is ("60 ms, a good connection"), or your round trip on your own.

**What someone shares** (a screen, a window, a terminal) has a menu of its own ✅, on its tile and where it's large: by a right-click, the Menu key or ⇧F10, and the tile's More. A press on a tile too small to say that your name will show opens it too. Only what works now is in it, in this order. What a press on the tile does comes first; what ends it comes last.

| Group | Someone's | Yours |
|---|---|---|
| How you see it | Watch, and over it who watches a screen or window and that everyone in the call will see that you do; or Enlarge / Back to the call · Bigger / As the others (+ and -) · Move the tile ›: Left, Right, Up, Down (⇧ and the arrow), those that work now, and Tidy (0) · Pop out, or Watch and pop out for a share you don't watch yet (on macOS and Windows); where it can't be done the row stays, dimmed, under a line that says why (four are out, your own share would show it; and last in the menu, where it never works: it's yours, a terminal, Linux or a Windows before version 2004 of Windows 10) · Only the picture / Show everything · Throw a reaction ›: eight emoji (a share you see, not a terminal; the menu stays) | Enlarge / Back to the call · Bigger / As the others · Move the tile › · Only the picture / Show everything · Hide for me · Throw a reaction › (not a terminal); while hidden, Show |
| Its sound | How loud it is for you, while you watch a share · Quieter while people talk, for all of them | A share's: a tick while it goes along, if it has one |
| Whose it is | Message · View profile | |
| The end | Who watches (a screen or a window), then Stop watching | Who watches, then Stop sharing |

A small terminal shows only the last lines, cut off at the right. So on your own tile, something you send may be higher up or further right and not in sight; enlarged, all of it can be reached.

A face and a camera have their person's menu, with Bigger, Move the tile and Throw a reaction on top ✅, and a camera's with Enlarge before those.

**A game inside YAPP** ✅ (on macOS 27, #804) has this menu on its bar, under More there, on its place and its tile in a call: Put away / Enlarge · Bigger, Move the tile › (on its tile) · Pop out · Only the picture / Show everything · Chat below, Chat beside (outside a call; in one the stage's own button has them) · Let it know me… or Forget me here (a game with a program) · Leave, or Close once the game stopped by itself. A double-click on it is the game's own, and so is a right-click while the game has your keys; the bar still has the menu then.

**The line that says you share** ✅ is slim, at the top, wherever you are in the app but where the tiles of all you share are whole in front of you, large enough for their buttons: those say it then, with the same warnings (that others see YAPP, or don't hear your sound). While a dialog covers the window it lies over the top of the page, which doesn't move. It's one line for the screen, the terminal and a sound alone together: what goes out and into which call (a press on it goes there), how many watch, then icons for the sound, Switch, ⋯ and a red Stop. A right-click on it, the Menu key and ⋯ open the same menu: who watches, what goes along with the sound (or why there is none), whether others see YAPP, then the sound's tick and a Stop for each thing. Stop ends the one thing at once, and with several it asks which, or all. While only a picture is in the window, the line is a small sign in the picture's corner that never goes; the red button is in the bar that comes with the mouse or Tab.

**The empty part of your call's stage** ✅ has where the chat goes: Chat below, Chat beside, Only the call. The button "Where the chat is" at the end of the call's bar opens the same rows, and in the narrowest bar they wait in More under Chat. Once you arranged the tiles, Tidy ✅ (0) is there first. It's a button of the bar then too, and in a narrower bar it waits in More.

A double-click on whatever is large (a share, a camera, a terminal) goes back as Escape does ✅: first the rest of the window, then the picture to its tile. Zoomed in on a share you watch, it does nothing: a drag moves the picture then, and two quick ones mustn't send you back.

**The share button** ✅ of the call's bar has Share only sound… in its menu, and while you share one, Share another program's sound… and Stop sharing the sound. **The line in the side bar that someone shares a sound** ✅ opens the sharer's menu.

## Person (sidebar, member list, a message's name or avatar)

Talking to them comes first, the same wherever the menu opens: Message, ✅ Call (anyone you could call from your messages with them: not yourself, an app, someone you blocked, or someone you're in a call with alone already) and ✅ Join or Switch to the voice room they're in. The People page leaves Join out, as it's not about voice. While Join shows, Mute for me waits until you hear them.

| Row | From a message, the sidebar, Details, Friends or a call | On the People page |
|---|---|---|
| Message · Call | ✅ | ✅ |
| Join, or Switch to, the voice room they're in | ✅ | left out |
| View profile | ✅ | ✅ The page closes for the card, in the page's workspace |
| Mention (puts @name in the composer) | ✅ where there's a composer | left out: there's none |
| Copy username | ✅ | ✅ |
| Add friend, and the rest of being friends | ✅ | ✅ |
| Block / Unblock | ✅ | ✅ |
| Report… | to build: their messages have it | ✅ |
| Make admin / moderator / member · Time out… · Remove from the workspace · Ban | ✅ from a message's author | ✅ |
| Roles… (the workspace's own) | on their profile card | ✅ |
| Keep out of… (the open channel, or the voice room they're in) | ✅ in a workspace | only Let back into and Change how long… ✅ |
| Add a note (private, only you see it) | to build | to build |

✅ From a message's author it has the moderation rows too (the built-in roles, Time out…, Remove, Ban), once how they stand in the workspace is known; the workspace's own roles are given from their profile card. By keyboard: the Menu key or ⇧F10 on the author's name, or A on the message the keyboard is on (its own Menu key opens the message's menu); in a call, the Menu key or ⇧F10 on a focused tile or face, or Enter where the tile has nothing else to do.

✅ In Docs it's the same menu, without Mention and Keep out of… (no channel is open): on the picture of someone who has the page open, on their name at their cursor, on a name in the text, and on who wrote a comment or a version. A click there shows their card (in the list of versions it chooses the version, and the names over that have the card); on the picture of someone who writes, it also goes to where they are. On a name in the text it also has Text…, which opens the text's own menu there. With words selected, a right-click on a name has the text's menu at once, with View profile in it. By keyboard: the Menu key or ⇧F10 on a picture or on who wrote a comment, and on a version for the first who wrote it.

A double-click on someone under People in Details opens your messages with them, as Message does ✅. The first click shows their card. All double-clicks are listed in [the design guide](README.md#interaction-rules).

**Editable details** (your own profile, Settings › Account):

| Detail | Today |
|---|---|
| Display name, avatar ✅ | ✅ |
| Status: online, away, do not disturb, invisible | ✅ on your card |
| A status sentence, and when it clears | ✅ with `profile_extras.v1` |
| A short "about" (your bio) | ✅ |
| Pronouns | to build |
| Your banner | ✅ |
| Your colour (from the people colours) | ✅ with `profile_extras.v1` |
| Whether your card shows your local time | ✅ with `profile_extras.v1` |

## Message

The message's ⋯ More ✅ and its hover bar ✅ already hold these; right-click opens the same menu ✅, at the pointer. The bar is there while the menu is, so what's on it isn't repeated in the menu.

| Group | Row | Who | Today |
|---|---|---|---|
| On the bar | React (E) ✅ · Reply (R) ✅ | everyone | On the bar, not in the menu |
| | Open the thread (T) | everyone | By its key ✅, or a press on the thread under the message; not in the menu |
| | Save (S) ✅ · Pin (P) ✅ | everyone / who may pin | On the bar, not in the menu |
| Everyday | Mark unread from here ✅ | everyone | In a channel's own list, on a server with `read.unread.v1` |
| | Forward… ✅ | everyone | On a server with `forward.v1`; not a message with an image or a file |
| | Remind me… ✅ | everyone | A submenu of when, on a server with `reminders.v1` |
| Copy | Copy text ✅ · Copy link to the message ✅ | everyone | A `yapp://message/…` link; opening it comes with channel links |
| | Copy code (code blocks) | everyone | A button on the block itself; not in the menu |
| Settings | Edit (⌘E) ✅ | the author | |
| | Show only the link ✅ | the author, moderators | On a message with a link's card: takes the card off for everyone |
| Danger | Report… ✅ | everyone but the author | On a server with reports |
| | Delete ✅ | the author, moderators | |

What you can change about a sent message: its text (✅ edit), its pin (✅) and its reactions (✅). Nothing else, on purpose.

## Direct message or group conversation

In the sidebar, a 1-to-1 has the menu of the person in it ✅ (Person, above), and a group has one of its own ✅. A tick below is a row in the group's; a 1-to-1 has only Block, in the person's.

| Group | Row | Who | Notes |
|---|---|---|---|
| Open | Mark as read ✅ | everyone | Only when it has unread messages |
| Everyday | Mute ✅ / Unmute ✅ · for 1 hour, 8 hours, a day, until I turn it back on ✅ | everyone | As for a channel. The bell in its header, which a 1-to-1 has too, mutes and unmutes without a time |
| | Pin to top | everyone | |
| | Add people (group only; a 1-to-1 becomes a new group) | members | |
| Copy | Copy link | everyone | |
| Settings | Rename (group only) · Group picture | members | |
| Danger | Close (hides it until a new message) | everyone | |
| | Leave the group | members | |
| | Block (1-to-1) ✅ | everyone | |

## Workspace (the rail icon or the workspace name)

The same menu from both. From an icon it acts in that workspace, and you stay where you are.

| Group | Row | Who | Today |
|---|---|---|---|
| Everyday | Catch up ✅ · Mark all as read ✅ | everyone, with something unread | ✅ Catch up only from the name: it goes through everything unread, and takes you there |
| | Mute the workspace | everyone | to build |
| | Invite people ✅ | who may invite | Opens Invites, where the links are too |
| | New channel ✅ | admins | Text, voice or forum: the dialog asks |
| | New section ✅ | admins, with `sections.v1` | In the open workspace |
| | Members ✅ | who doesn't help run it | For the others it's People in the settings |
| | Welcome page and rules ✅ | who can't change them | For the others it's Welcome in the settings |
| Only for you ✅ | Its colour, for you ✅ · Show its picture ✅ · Show its banner ✅ | everyone | A submenu. Kept on the computer; nobody is told |
| | Put quiet channels away ✅ | everyone | What you haven't opened for two weeks gathers under Quiet |
| Settings | (Its name) settings… ✅ | who helps run it | The first row; says how many reports wait. What has a page there has no row here: Members, the welcome page, the look. ⌘K finds each of them |
| | Your notification settings here | everyone | |
| Danger | Report how it looks… ✅ | who can't change the look, with `look.v1` | To the server's admins; nobody in the workspace is told |
| | Leave workspace ✅ | members | Not the owner, who would have to hand it over first |
| | Delete the workspace | the owner | Asks twice. Waits for the server to delete workspaces |

**Editable details:** name ✅, icon ✅ and colour ✅ (on Look), who may invite ✅ and who may create channels ✅ (on Roles), sign-up allowed ✅, the moderation queue ✅ (Reports), apps and bots ✅, the audit log ✅ (Log).

## Section of channels

Right-click on its name in the sidebar, its ⋯, or the Menu key or ⇧F10 on it. Admins only; a click folds it, for anyone.

| Group | Action | Who | Notes |
|---|---|---|---|
| Settings | Rename ✅ · Move up ✅ · Move down ✅ · New section ✅ | admins | Moving also by drag, and ⇧⌘↑ ⇧⌘↓ on its name |
| Danger | Delete section ✅ | admins | Asks; its channels stay |

## Thread

Right-click on a thread summary, or in the thread panel's header. Neither has a menu yet: on a summary you get its message's.

| Row | Who | Notes |
|---|---|---|
| Follow / Unfollow | everyone | A button in the thread's header |
| Mark as read | everyone | Opening it does |
| Copy link | everyone | The message it's under has Copy link to the message |
| Close thread | everyone | A button in the thread's header |
| Lock replies | moderators | |

## Pictures, videos and files

A right-click on one in a message, or the Menu key or ⇧F10 on it, opens a menu of its own: these rows, a line, then its message's rows as above. Beside it, it's the message's menu alone. Atop a thread it has only these.

| Thing | Row | Notes |
|---|---|---|
| Picture, sticker | Open ✅ | A press does the same |
| | Copy image ✅ | |
| | Save… ✅ | |
| | Show in folder ✅ · Open in default app ✅ | |
| | Try again ✅ | First, and with Save… alone, when it couldn't be loaded. While it loads or if it's damaged there's Save… only |
| | Forward… | A message with an image can't be forwarded yet |
| Video | Play ✅ / Pause ✅ / Stop loading ✅ · Sound off ✅ / Sound on ✅ · Save… ✅ | What its buttons say then. One that doesn't play here is a file |
| File | Save… ✅ | |
| | Open · Show in folder | To build: YAPP doesn't keep where you saved it |
| Voice message | | To build: a right-click opens the message's menu |

## The opened picture

Right-click anywhere in the viewer, or the Menu key or ⇧F10. The press that closes the menu does nothing else, so it can't close the viewer.

| Group | Row | Shows when |
|---|---|---|
| Look | Actual size (1) ✅ / Fit to window (0) ✅ | It's here, and there's something to switch to |
| | Zoom in (+) ✅ · Zoom out (−) ✅ | It's here and says its size. Dimmed at the largest and the smallest |
| The file | Copy image (⌘C) ✅ · Save… ✅ · Show in folder ✅ · Open in default app ✅ | As in a message, Try again too |
| Its message | Reply ✅ · Go to the message ✅ · Copy link to the message ✅ | It's in one, which is still there. Reply where you may, and it goes where the picture was seen: the channel, or the thread |
| Close | Close (Esc) ✅ | Always |

Not there: React, whose picker belongs to the message (Go to the message gets you there), and an address to open in a browser, as files need a sign-in.

## GIFs, links and code in a message

A link has rows of its own ✅, over the message's. With M or the Menu key on the message they come after the message's own, as M, ↓ and Enter is a habit for the first row and mustn't open a site. With the keys there's Copy code too. The others have none yet: a right-click opens the message's.

| Thing | Row | Where you do it today |
|---|---|---|
| GIF | Add to my GIFs | The star on it |
| | Copy link | |
| | Forward… | The message's menu |
| Link | Open link ✅ | A press, which does the same: it asks first too where the text hides where it goes. With the keys, the message's menu (M) has both rows, last; with several links in it, each row opens a list of them |
| | Copy address ✅ | As it was written |
| | Hide its preview (author) | Show only the link, in the message's menu |
| Code block | Copy code | A button on the block. With the keys, the message's menu (M) has it ✅, last; with several blocks it opens a list of them, each by its first line |
| | Wrap or don't wrap lines (only for you) | |

## App or bot (the Details panel › Apps, or a bot's message)

Its row in Details has no menu yet. On its message, its name opens the person menu ✅, without the rows for people alone (friends, call, moderation).

| Row | Who | Where you do it today |
|---|---|---|
| Profile (what it does, what it may do) | everyone | View profile ✅ from its message; a press on its row in Details opens its card |
| Its commands | everyone | On its card |
| Mute its messages for me | everyone | |
| Its permissions | admins | Manage app, on its card |
| Turn off | admins | Manage app, on its card |
| Remove from the workspace | admins | Manage app, on its card |

## Empty space

Right-click on empty space in the sidebar: nothing yet.

| Row | Who | Where you do it today |
|---|---|---|
| New channel · New voice channel | admins | The + beside the channels |
| New conversation | everyone | The button beside Direct messages |
| Invite people | who may invite | The workspace's menu |

Right-click on empty space in the message list: nothing (it would only repeat the composer).

## How to build it

One small menu component, `ui::menu::ContextMenu` ✅ (the person menu was the first; this generalises it), opened by right-click, ⋯ and the Menu key or ⇧F10 on the focused row. Each object gives it a list of rows from its own model, so a test checks each object's rows without drawing. Slices, smallest first:

1. ✅ Channel and voice channel menus (Mark as read, Mute with times, Invite, Copy link, Edit, Leave), on `ui::menu::ContextMenu`. Delete waits for the server; opening copied links comes next.
2. ✅ Right-click on messages opens the existing More; Copy link to the message; Mark unread from here. More is a `ContextMenu` too, so it takes the keys and gives them back as the others do.
3. ✅ The workspace menu. ✅ A group's menu, with Mark as read and Mute. A 1-to-1 still has only the person's.
4. Call menus: ✅ per-person volume and mute for me (docs/plans/2026-12-22-person-volume.md), ✅ move, mute for everyone and disconnect. Focus on their share is left.
5. Voice channel details: people limit, audio quality. ✅ Who can join, speak, share and use a camera.
6. ✅ Pictures, videos and files, in a message and opened. GIFs, links, code and voice messages are left.
7. Profile details: ✅ a status sentence. Pronouns are left.
