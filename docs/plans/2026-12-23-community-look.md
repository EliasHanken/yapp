# Make a workspace your own

- Status: approved 2026-12-23 with every pick below. Slice 1 is being built.

The order is: icons for everyone without any work, then the Look page, then everything that builds
on it. Each slice can ship on its own.

## Decided

- **The made-up icon** is the letters over a darker shape. Eight colours and twelve shapes make
  96 kinds, and you can still read which is which.
- **The colour stays in its own corner:** the icon, the open channel and the drawn banner.
  Buttons, links and mentions keep YAPP's blue.
- **A new switch, "Change the look".** The owner and admins have it. In new workspaces made from
  Friends, everyone does.
- **An invite shows the icon in the app**, not on the page a link opens in a browser.
- **The welcome opens once** for each new person, if someone filled it in, also without rules.
- **The banner** sits under the name, and its lower third fades softly into the list's
  background. No word or row ever lies on the picture or the fade. It scrolls away with the list.

## Slice 1. Made-up icons (small)

Every workspace gets a coloured icon with its letters over a shape. Useful alone, also against
older servers.

- **Server:** nothing.
- **App:**
  - One drawing part takes letters, colour and shape, and is used everywhere an icon shows. Colour
    and shape come from the workspace's id, so everyone sees the same and a new name doesn't
    change them. Letters come from the name, by the same rule as people's initials.
  - The eight colours that people and roles have. Amber, teal and green get a bit darker so white
    letters read.
  - The rail: a plain ring around the open workspace, the name and its key on hover, scrolling,
    and a menu on each icon (right-click or Shift F10). The menu starts with what the menu on the
    name has today.
- **Tests:** the same id always gives the same icon. White reads at 4.5 to 1 or better on all
  eight colours and their dark shapes, in dark and light. Names with one word, emoji, or no
  letters. The rail scrolls to the open workspace. Walk it by keyboard at 400 px height.
- **Migration:** no.
- **What can go wrong:** two places can look alike, so the name stays on hover and for screen
  readers. The menu must only offer what the person may do.

## Slice 2. The Look page (medium, two pull requests)

Picture, emoji or letters, one of eight colours, and a new name.

- **Server:**
  - A new table for looks: colour, shape, kind of icon, letters, emoji, picture, banner, who
    changed it and when, and the look before it for seven days. The banner's place is made now, so
    slice 4 needs no migration.
  - The look travels with the workspace, and the server says it can do looks. Changes go out the
    way the tone setting does today.
  - Storing and checking pictures is shared with profile pictures, made general and not copied.
    Icons: still, 256 × 256, at most 256 KB. Banners: still, 960 × 320, at most 512 KB. More than
    one frame is refused.
  - A new switch, "Change the look", beside "Add emoji". The owner and admins have it. New
    workspaces made from Friends give it to everyone. Existing workspaces keep what they have.
  - Changing the name needs "Manage the workspace". There is no way to rename one today.
  - Ten look changes an hour and five new names a day for each person in a workspace, so nobody
    can use up what the owner needs. Each one is in the log.
  - A report about how a workspace looks goes to the server's admins, and keeps the look and the
    name as they were. They can remove the look, delete its files and lock it, or set another
    name. The app has no page for the server's own reports yet, so they do it with
    `yapp-server admin looks`.
- **App:**
  - The Look page in the window that runs a workspace, with a live drawing, Undo and Save. That
    window is still on an open branch, so it has to land first.
  - Pick, drop or paste a picture up to 20 MB. The app cuts the middle, makes a new small still
    picture without the photo's hidden notes, and suggests the nearest colour.
  - "Put back the last look" and "Use the made-up one".
  - "Only for you" in the rail menu: your colour, and hiding the picture. Kept on the computer.
- **Tests:** each role with and without the switch. Too big, too many frames, wrong kind, cut-off
  file. A photo with a place in it comes out without. Two people saving at once: the second is
  told. Put back works, and stops after seven days. Files of old looks are gone. A locked look
  can't be changed. An older app and an older server. Save while offline keeps what was chosen.
  Walk by keyboard and at 400 px height.
- **Migration:** yes.
- **What can go wrong:**
  - Someone sets a harmful picture. Others can hide it at once and report it past the owner.
  - Someone copies another community's name and picture. This can't be fully stopped. The server's
    address stays the biggest line on an invite, and there is no "verified" mark.
  - Someone sends a file straight to the server, past the app. The server checks kind, size and
    frames itself. It must also refuse or strip hidden notes, since it can't trust that the app
    did.
  - Someone outside the workspace asks for a picture by its id. They get nothing, unless slice 5
    allows it through a valid invite.
  - Someone who lost the switch saves an open page. The server checks again on each save.

## Slice 3. An icon in New workspace (small)

- **Server:** the request that makes a workspace may carry a look without files. Left out, all is
  as before.
- **App:** the icon follows the name as you type. Three made-up ones, up to three emoji that fit
  the words, and Shuffle. Enter still makes it at once. The first empty channel offers "Add a
  picture".
- **Tests:** typing keeps the choice someone made. Names with no matching emoji. An older server
  gets no look and still makes the workspace. Each template. At 400 px height, Create can be
  reached.
- **Migration:** no.
- **What can go wrong:** the look in the request passes the same checks as the Look page.

## Slice 4. Banner and colour in the channel list (medium)

- **Server:** takes the banner, with the limits from slice 2.
- **App:** the banner sits under the name, fades into the list over its lower third, and scrolls
  away with the list. None at first. "Drawn" makes one from the workspace's shape, with no file.
  The open channel gets a light tint. Settings, Appearance: "Show banners" and "Show community
  colours". "Only for you" gets "Show its banner".
  Going back to one of the last four workspaces shows its banner at once. One that can't be
  fetched is tried again after 5 seconds, then after longer and longer, up to 5 minutes.
- **Tests:** words on the tint read at 7 to 1 or better for all eight colours, dark and light, and
  the open channel stands out from the list at least as much as it does without a colour. The
  fade ends in exactly the list's background, in dark and light, and no row starts before it does.
  The unread count and the keyboard's ring still stand out. A missing file leaves no hole.
- **Memory:** the banners of the last four workspaces you had open are kept, whatever number you're
  in; every other is given back, on the graphics card too, and one that isn't shown any more
  isn't fetched further. Measured with 30 workspaces, at the list's usual width on a sharp screen:
  4 × 293,280 bytes, about 1.2 MB. The graphics card's own copies aren't counted.
- **Migration:** no, if slice 2 made the place for it.
- **What can go wrong:** a banner can hold rude words or a fake button. It can't be clicked, and
  it can be hidden and reported like the icon.

## Slice 5. A warmer welcome (medium)

- **Server:** each suggested channel may have a line of up to 60 characters (`welcome.v2`). An
  invite's answer in the app carries the icon, with its made-up colour and shape filled in, so the
  workspace's id stays untold; `POST /v1/invites/picture` gives the picture on it, by the same rule
  and limit. The browser page for a link stays without pictures.
- **App:** the welcome shows banner, icon, a few words and what to do first. In a low window
  the banner gives way to the words. It opens once for each new person, if someone wrote something
  on it. Rules come first. A tick shows when you have written there, and only you see it. The
  invite card in the app shows the icon.
- **Still up to five channels**, not three: pages have five already, and none is hidden.
- **Whoever was there before isn't asked:** a page waits only for someone who joins with an invite
  while something is written on it. The server keeps that until the page was seen on any device.
- **Tests:** opens once, also after a restart. Not for people who were there before. A channel
  that is gone or closed to the person isn't shown. A withdrawn or expired invite gives no icon.
  An older app shows the channels without the lines.
- **Nothing comes under a question:** the welcome waits until no dialog and no invite is asked about.
  One that opened by itself and has nothing for you goes again.
- **Known, not now:** two people who edit the welcome page at the same time: the last one to save
  wins, without a word. The look has a version for that; the welcome page has none yet.
- **Migration:** yes, a small one.
- **What can go wrong:** an invite shows a picture to someone who hasn't joined. Only a valid
  invite gives it, only the icon, with the same limit on tries as the name. The app asks for it
  only after the person has agreed to contact that server.

## Later

1. The community's own eight quick reactions. Small, with a migration.
2. Your own order in the rail, by dragging and by keyboard. Small.
3. Move and zoom a picture before it's cut, for profile pictures too. Medium.
4. Save a look as a file, then looks with an end date.
