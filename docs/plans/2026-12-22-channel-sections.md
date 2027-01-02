# Channels in sections

UX idea 8, approved by the founder on 2026-12-22. All channels sat in one flat list, in the
order they were made; with thirty, the two you care about hide among the rest.

- Those who manage channels name sections, put channels into them and order both, by drag
  or from the keyboard.
- Everyone folds sections for themselves. A folded one still says how much is unread in it
  and how much of that mentions you.
- **Quiet**, off until you turn it on: channels you haven't opened for two weeks gather
  under one folded row at the end. For you only.
- Temporary rooms and direct messages keep their places.

## What a section may not say

A section must not tell anyone that a channel they can't see exists (T110), nor anything of
one they're kept out of (T100). So:

| Where it could show | What happens |
|---|---|
| The list | A section holds the channels *you* can read. With none of those it isn't listed |
| An empty section | Only those who manage channels see one, and they see every section, so empty and "nothing you can see" look the same |
| Order and count | No numbers are sent. A channel is moved by naming the one it goes before |
| An answer | A hidden channel, section or neighbour answers as one that doesn't exist |
| "Something changed" | Goes to those who can read the channel, or see the section |
| The audit log | A channel's move is for those who can read it; the sections' own entries for those who manage channels |

## Shape

**Server** (`apps/server/src/sections`, migration 0081, `sections.v1`):
`channel_sections` (id, workspace, name, position) and `channel_places` (channel, section,
position). A channel nobody moved has no place: it's in no section, after those that have
one, in the order they were made. The routes are in `yapp_protocol::sections`. They all ask
for `Power::ManageChannels`, which owners and admins have and a custom role can give. They
take their turn in the workspace first, and what someone may do is read then.

**All in one step** (`sections.arrange.v1`, #1243): the community's settings keep a draft of
the order, and `PUT /v1/workspaces/{id}/arrangement` saves it, all of it or nothing. It names
the list the draft began from, and is refused if that isn't how things are any more, so it
undoes nobody's work. As few channels move as can be, each before one the sender sees, as when
moving one by hand: those they can't see keep their places. On a server without it, apps move
one thing at a time, as before.

**Client core** (cache version 37): the sections and what's in them as the server last
said, whether you folded each, and when you last opened each channel here. The last two
never leave the device.

**App**: `channel_sections` draws the list. An app without `sections.v1`, or an app on a
server without it, shows the flat list.

## Room for permissions

A section is a natural place to say who can see its channels (roles plan, slice 7). Its id
is stable and is what such a rule would hang on; `channel_places.section_id` is the join.
Two things to settle then:

- Moving a channel into a section would change who can see it, so it needs the powers over
  both, and a word of warning first.
- Deleting a section today just lets its channels go. With a rule on it, they mustn't
  become open by that.

## Decisions

| Chosen | Why | Weak spot | Look again |
|---|---|---|---|
| Folding and Quiet are kept per device | They're how you look at a list, like the width of a panel; the server needn't know what you ignore | Folded on the laptop, open on the desktop | If people with two computers ask |
| By hand, the order is moved one thing at a time, not sent as a whole | Two admins don't undo each other, and a whole list would have to leave out what the sender can't see | Sorting thirty channels is thirty small requests, against a limit of 60 a minute | Since `sections.arrange.v1` a draft is saved as a whole, on the list it began from |
| A draft is refused after any change to what its maker sees, also one it doesn't touch | One rule that's easy to trust, and the app can say what changed | Saving again after someone made a channel elsewhere | If it happens often |
| Every admin sees every section | Otherwise a new, empty one would be lost to the others | A section's name can hint | With permissions on sections |
| Reordering isn't in the audit log, changing sections is | It's as harmless as a topic, and would drown the rest | Nobody can say who shuffled the list | If someone asks |
| Voice rooms are never quiet | Who's in them is the point, whether or not you join | An unused one stays in the list | With the next look at Quiet |
| A mention brings a quiet channel back to its place | Someone needs you there | It moves without you touching it | If it surprises people |
