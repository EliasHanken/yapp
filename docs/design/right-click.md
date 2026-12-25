# Right-click menus and editable details

What you can do to each thing in YAPP, and what you can change about it. One page, so menus stay the same everywhere and nothing is only reachable by mouse.

Founder, 2026-12-18: "write down right click actions and editable details like for voice channels, and channels etc". This is the plan; ✅ marks what the app already does today, everything else is to build, one small slice at a time in today's look.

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
| | Notify about… ✅ mentions and unread count, mentions only | everyone | Mentions only is a mute; "all messages" and "nothing" need a notify level on the server |
| | Invite people ✅ | who may invite | Opens the invite with this channel picked |
| | Pin to top of the sidebar | everyone | Your own order, only for you |
| Copy | Copy link to the channel ✅ | everyone | A `yapp://channel/…` link; opening it in the app comes next |
| Settings | Edit channel ✅ (name ✅, topic ✅) | admins | Opens the channel's details |
| | Move… ✅ (up, down, to a section, to a new one) | admins, with `sections.v1` | Also by drag, and ⇧⌘↑ ⇧⌘↓ on the row |
| Danger | Leave the channel ✅ | members of a private channel | |
| | Delete the channel | admins | Asks; says how many messages go with it. Waits for the server to delete channels |

**Editable details** (Details panel, Edit channel):

| Detail | Who can change it | Today |
|---|---|---|
| Name | admins | ✅ |
| Topic | admins ✅ (and members if the admin allows it) | ✅ for admins |
| Public or private | admins | set at creation only |
| Who may post: everyone, or only admins (announcements) | admins | to build |
| Slow mode: one message per 5 s / 30 s / 1 min per person | admins | to build |
| Your notify level | you | ✅ |
| Your mute | you | ✅ |

## Voice channel

Right-click on the voice channel in the sidebar, or on its call bar.

| Group | Row | Who | Notes |
|---|---|---|---|
| Open | Join voice ✅ / Leave voice ✅ | everyone | "Switch to this call" ✅ when you're in another call |
| | Join muted ✅ | everyone | Joins with your microphone off |
| Everyday | Invite people ✅ | who may invite | |
| | Mute the chat | everyone | The voice channel's text, not the call |
| Copy | Copy link to the call ✅ | everyone | Opens the app and asks before joining (as invites do ✅); opening comes next |
| Settings | Edit voice channel ✅ | admins | |
| | Move… ✅ (up, down, to a section, to a new one) | admins, with `sections.v1` | Also by drag, and ⇧⌘↑ ⇧⌘↓ on the row |
| Danger | Disconnect everyone | admins | Asks |
| | Delete the voice channel | admins | Asks; disconnects anyone in it |

**Editable details:**

| Detail | Who | Today |
|---|---|---|
| Name | admins | ✅ (same editor as text channels) |
| Topic | admins | ✅ |
| Most people at once (2–99, or no limit) | admins | to build |
| Audio quality: speech (default) or music | admins | to build; music keeps stereo and turns off noise suppression |
| Who may speak: everyone, or a stage (only who's invited up) | admins | later |
| Your own volume for the channel's sounds (join and leave) | you | to build |

## A person in a call

Right-click on someone's tile or row in a call.

| Group | Row | Who |
|---|---|---|
| Open | Profile | everyone |
| | Message ✅ | everyone |
| Only for you | Volume (0–200 %) ✅ | you |
| | Mute for me ✅ | you |
| | Focus on their screen share | everyone, while they share |
| Danger | Mute for everyone | moderators |
| | Disconnect from the call | moderators |

## Person (sidebar, member list, a message's name or avatar)

Talking to them comes first, the same wherever the menu opens: Message, ✅ Call (anyone you could call from your messages with them: not yourself, an app, someone you blocked, or someone you're in a call with alone already) and ✅ Join or Switch to the voice room they're in. The People page leaves Join out, as it's not about voice. While Join shows, Mute for me waits until you hear them.

✅ The person menu already has Message, Copy username, Make admin / Make member, Block / Unblock, Remove from the workspace and Ban. To add: Profile at the top, Mention (puts @name in the composer), and Add a note (a private note only you see). Report goes next to Block once moderation reports land (#265).

✅ From a message's author it has the moderation rows too (the built-in roles, Time out…, Remove, Ban), once how they stand in the workspace is known; the workspace's own roles are given from their profile card. By keyboard: the Menu key or ⇧F10 on the author's name, or A on the message the keyboard is on (its own Menu key opens the message's menu); in a call, the Menu key or ⇧F10 on a focused tile or face, or Enter where the tile has nothing else to do.

**Editable details** (your own profile, Settings › Account):

| Detail | Today |
|---|---|
| Display name, avatar ✅ | ✅ |
| Status: online, away, do not disturb ✅, invisible | ✅ except invisible |
| Custom status with an emoji and when it clears | to build |
| Pronouns and a short "about" | to build |
| Your colour (from the people colours) | later |

## Message

The message's ⋯ More ✅ and its hover bar ✅ already hold these; right-click opens the same menu ✅, at the pointer.

| Group | Row | Who | Today |
|---|---|---|---|
| Everyday | React (E) ✅ · Reply (R) ✅ · Open the thread (T) ✅ | everyone | ✅ |
| | Forward… | everyone | #266 |
| | Remind me… | everyone | slice 9, building |
| | Save (S) ✅ · Pin (P) ✅ | everyone / who may pin | ✅ |
| | Mark unread from here ✅ | everyone | In a channel's own list, on a server with `read.unread.v1` |
| Copy | Copy text ✅ · Copy code ✅ (code blocks) · Copy link to the message ✅ | everyone | A `yapp://message/…` link; opening it comes with channel links |
| Settings | Edit (⌘E) ✅ | the author | ✅ |
| Danger | Delete ✅ | the author, moderators | ✅ |
| | Report… | everyone but the author | #265 |

What you can change about a sent message: its text (✅ edit), its pin (✅) and its reactions (✅). Nothing else, on purpose.

## Direct message or group conversation

| Group | Row | Who |
|---|---|---|
| Open | Mark as read | everyone |
| Everyday | Mute ✅ · for 1 hour, 8 hours, a day, until I turn it back on | everyone |
| | Pin to top | everyone |
| | Add people (group only; a 1-to-1 becomes a new group) | members |
| Copy | Copy link | everyone |
| Settings | Rename (group only) · Group picture | members |
| Danger | Close (hides it until a new message) | everyone |
| | Leave the group | members |
| | Block (1-to-1) ✅ | everyone |

## Workspace (the rail icon or the workspace name)

The same menu from both. From an icon it acts in that workspace, and you stay where you are.

| Group | Row | Who | Today |
|---|---|---|---|
| Everyday | Catch up ✅ · Mark all as read ✅ | everyone, with something unread | ✅ Catch up only from the name: it goes through everything unread, and takes you there |
| | Mute the workspace | everyone | to build |
| | Invite people ✅ · Invite link ✅ | who may invite | ✅ |
| | New channel ✅ · New voice channel | admins | ✅ text |
| | New section ✅ | admins, with `sections.v1` | |
| | Put quiet channels away ✅ | everyone | Yours, on this device: what you haven't opened for two weeks gathers under Quiet |
| | Members ✅ · Welcome page and rules ✅ | everyone | ✅ |
| Only for you ✅ | Its colour, for you ✅ · Show its picture ✅ | everyone | A submenu. Kept on the computer; nobody is told |
| Settings | Workspace settings | admins | |
| | Change the look… ✅ | who may change the look, with `look.v1` | Opens Look in the window that runs the workspace |
| | Your notification settings here | everyone | |
| Danger | Report how it looks… ✅ | all but the owner, with `look.v1` | To the server's admins; nobody in the workspace is told |
| | Leave workspace ✅ | members | ✅ |
| | Delete the workspace | the owner | asks twice |

**Editable details:** name ✅, icon ✅ and colour ✅ (on Look), who may invite, who may create channels, sign-up allowed ✅, the moderation queue (#265), apps and bots ✅, the audit log.

## Section of channels

Right-click on its name in the sidebar, its ⋯, or the Menu key or ⇧F10 on it. Admins only; a click folds it, for anyone.

| Group | Action | Who | Notes |
|---|---|---|---|
| Settings | Rename ✅ · Move up ✅ · Move down ✅ · New section ✅ | admins | Moving also by drag, and ⇧⌘↑ ⇧⌘↓ on its name |
| Danger | Delete section ✅ | admins | Asks; its channels stay |

## Thread

Right-click on a thread summary, or in the thread panel's header.

Follow / Unfollow · Mark as read · Copy link · Close thread · (moderators) Lock replies.

## Files, images, GIFs and links in a message

| Thing | Rows |
|---|---|
| Image | Open ✅ (viewer) · Copy image · Save as… · Copy link · Forward… |
| File | Open · Show in Finder · Save as… · Copy link |
| GIF | Add to my GIFs · Copy link · Forward… |
| Link | Open · Copy link · Hide its preview (author) |
| Code block | Copy code ✅ · Wrap or don't wrap lines (only for you) |

## App or bot (member list › Apps ✅, or a bot's message)

Profile (what it does, what it may do) · Its commands · Mute its messages for me · (admins) Its permissions · Turn off · Remove from the workspace.

## Empty space

Right-click on empty space in the sidebar: New channel · New voice channel · New conversation ✅ · Invite people. Right-click on empty space in the message list: nothing (it would only repeat the composer).

## How to build it

One small menu component, `ui::menu::ContextMenu` ✅ (the person menu was the first; this generalises it), opened by right-click, ⋯ and the Menu key or ⇧F10 on the focused row. Each object gives it a list of rows from its own model, so a test checks each object's rows without drawing. Slices, smallest first:

1. ✅ Channel and voice channel menus (Mark as read, Mute with times, Invite, Copy link, Edit, Leave), on `ui::menu::ContextMenu`. Delete waits for the server; opening copied links comes next.
2. ✅ Right-click on messages opens the existing More; Copy link to the message; Mark unread from here. More is a `ContextMenu` too, so it takes the keys and gives them back as the others do.
3. Conversation and workspace menus.
4. Call menus: ✅ per-person volume and mute for me (docs/plans/2026-12-22-person-volume.md).
5. Voice channel details: people limit, audio quality.
6. Files and images: Save as, Copy image, Show in Finder.
7. Profile details: custom status, pronouns.
