# System notifications

What YAPP posts to the system's notification center, and when. The rules follow the
`message` and `ring_incoming` sounds ([sounds.md](sounds.md), "In the app").
`apps/desktop-gpui/src/notifications/` decides (`rules.rs`, pure and tested) and words
them (`text.rs`); GPUI 0.3's own notification support posts them.

## When

| Arrives | Notifies |
|---|---|
| A message in a direct or group conversation you haven't muted | yes |
| A mention of you in a workspace channel, muted or not (as its badge does) | yes |
| Anything in a direct or group conversation you muted, mentions included | no |
| Other messages in a workspace channel | no |
| A call ringing you | yes, while YAPP isn't the focused window (in front, its ring card shows) |

Never:

- while YAPP is the focused window **and** that conversation is open (in front with
  another conversation open, a message there still notifies);
- for your own messages (from another device), people you blocked, or the record a call
  leaves (the ring was its notification);
- under Do Not Disturb, or with the setting off;
- for what the app catches up on when it connects, after launch and after every
  reconnect alike. Coming online, client-core marks the newest message the server has
  in each channel (`ClientHandle::caught_up_to`, from the directory fetched on `ready`,
  before the replay starts); only messages past the mark notify. Sequence numbers, not
  clocks, so a device's clock being off changes nothing. A channel that appeared after
  connecting has no backlog. Messages outside a channel's sequence (thread replies)
  never notify here. A call ringing you when the app connects does notify: you can
  still answer it.

What was silenced stays silent: messages that arrived under Do Not Disturb, or while you
were looking, don't notify later.

## What they say

- **Title:** the sender, and where: `Bob` (one-to-one), `Bob in Bob, Carol` (a group),
  `Bob in #general (Acme)` (a workspace channel).
- **Body:** the text on one line, cut at 120 characters with `…` (never inside a
  character); mentions are `@name` as typed. Without text: `GIF`, `Sticker`, `Photo`,
  `Voice message, 0:12`, `Video`, the file's name, or `3 photos` or `3 files` for several.
- **Show message text in notifications** off: the body is only `New message` or
  `Mentioned you`, never anything the message says.
- **Calls:** `Bob is calling you`, then `Voice call` or `In Bob, Carol` for a group,
  with **Answer** and **Decline** buttons where the system shows them.

## Asking for attention

With a call, a message to you or a mention that notifies, the app's taskbar button asks for
you too, while YAPP isn't in front: it flashes on Windows, and is marked urgent on X11. On
macOS only a call does, as one bounce of the Dock icon: for every message it would be too
much. Never under Do Not Disturb (nothing notifies then) or where it's Focus. Wayland has
nothing: GPUI 0.3 doesn't ask there.

## Bursts, clicks and clearing

- One notification per conversation per 5 s: a burst shows its first message. Each
  conversation has one tag, so a later one replaces the earlier where the system allows
  (macOS, Windows; not Linux, where GPUI's freedesktop support can't).
- Clicking brings YAPP to the front and opens the conversation, or shows the ring card.
  Answer joins the call; Decline declines it without bringing YAPP forward.
- A call notification's tag names the ring (conversation and when it started ringing).
  An old one left behind (Linux can't take them away; macOS keeps them after a quit)
  never answers or declines: unless that very ring is ringing you now, Answer or a
  click only opens the conversation, and Decline does nothing.
- Reading the conversation (here or on another device) takes its notification away; a
  ring that stops takes its call notification away (not on Linux, as above).

## Read out by a screen reader

What comes to the channel in front of you notifies nobody, as you're looking at it. A screen
reader says it instead (`news_said.rs`), and is quiet by the same rules, in `rules.rs`:

- Nothing under Do Not Disturb, also in front of you, and nothing of it later.
- Nothing in a channel you muted, except a mention of you, which notifies there too. A
  conversation you muted is quiet altogether.
- Nothing from people you blocked, no call records, and nothing that was sent silently.
- Where it's Focus it's said: a notification shows there too.
- **Say new messages** is a choice of its own: always, not in a call (from the start), or
  never. Turning notifications off doesn't change it.

The first message is said by name as it comes. What comes after it waits 3 seconds and is said
as how many they are and the newest. While it goes on, each wait is twice the last, up to 24
seconds; it starts over once nothing came for two waits. Further up you hear only how many
came. That something failed, or that a message of yours wasn't sent, is always said.

Replies in the thread you have open are said by the same rules, as "New reply: …", and a post
that comes to the open forum by its title and author. All of it takes turns: what comes to the
channel and to its thread within one wait is said in one go. A reply that went to the channel
too is said once, by the thread while that's on the screen. Replies in threads that aren't open
aren't said.

Without a screen reader none of this asks the device's store or draws.

## Settings

**Settings → This device → Notifications**, kept per device: show notifications, show
message text in notifications, calls. All on by default. And when a screen reader says new
messages.

## Platforms

- **macOS:** UNUserNotificationCenter, which only works from an app bundle
  (`scripts/dev-app.sh` makes `YAPP Dev.app`); run bare, the app shows none. Permission
  is asked when the first notification is posted, never at launch (GPUI 0.3 has no call
  to ask earlier, such as when you turn notifications on, and the notification that
  prompts may not show while the question is open). Banners show even
  while YAPP is in front (the rules decide, not the system). Silent: YAPP plays its own
  sounds.
- **Windows:** toast notifications under the AppUserModelID `YAPP.Desktop`, which the app
  registers for its unpackaged exe (`HKCU\Software\Classes\AppUserModelId`). Silent.
- **Linux:** the freedesktop notification service over D-Bus. Message text is escaped
  (`& < > " '`) in the body, so nobody can use the service's markup (links, remote
  images); the summary is plain text by the spec, so names go out as they are. Windows needs no escaping: GPUI builds the toast's XML
  node by node (`SetInnerText`); macOS takes plain strings.

No new crates: GPUI 0.3 already carries all three (`objc2-user-notifications`, the
`windows` crate's toasts, `notify-rust`), so the app grew only by its own code.
