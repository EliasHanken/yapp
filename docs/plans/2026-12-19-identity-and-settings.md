# Identity and Settings, our own look (2026-12-19)

The founder: the profile card, Settings › Profile and the user bar "look like Discord's, not immersive", and Settings is "a wall of text, no proper feel and preview". After seeing two directions on a canvas (https://claude.ai/artifact/Xi79ZDonVT18NTvKEnbqvP), they chose **A · Scene** for the card and user bar, plus the new Settings: edit the card in place, and a live preview on every page that changes how things look.

The shell layout, the colours and the chat stay as they are ([[keep-current-look]]). This pass changes only the three identity surfaces and the Settings pages.

## Approaches

| | Approach | Trade-off | Chosen |
|---|---|---|---|
| A · Scene | The banner fills the card's top; the picture sits inside it with a presence ring; name in a frosted plate; a "now" line (in voice), chips, a dark Message button | The most "ours", immersive with a banner image; needs a good band when there's no banner | **Yes** (founder, 2026-12-19) |
| B · Signature | A personal colour drives a centred card header, three stat tiles, pill buttons | Calm and distinct, but needs a server field for the colour; less of a scene | No. The personal colour may come later as its own slice |
| Restyle today's card | Same layout, new paint | Cheapest; still reads as Discord's shape | No |

## What changes

**1. The profile card (`apps/desktop-gpui/src/profile_card.rs`).**
- Banner about 150 px tall: their banner image, or a band of their colour (`avatar::hue`) with a quiet drawn shape so it never looks empty.
- The picture sits inside the banner, bottom left, with a **presence ring** in the status colour, never a dot badge. Offline: a muted ring; Unknown: none.
- A frosted plate beside it: the name (semibold), then `@username · <status word>`, the word in its status colour.
- A **now** line under the banner when they're in voice: "In voice · #channel", from client-core's voice presence. Hidden otherwise.
- The bio, then chips: "N workspaces in common" (hover or a click lists them, keep the names reachable for screen readers).
- Buttons: Message (primary, dark), Join voice when they're in voice (it opens their room like the voice-channel row does), Call, and More. Your own card keeps Edit profile.
- Width grows from 300 to about 340.

**2. The user bar (`apps/desktop-gpui/src/user_card.rs`).**
- A pill: the picture with its presence ring, your name, and your status as a coloured word ("Do not disturb" in red, "Away" in amber). The dot badge goes.
- Clicking the pill opens your own card, where you also set your status (see "Your own card and the bar" below).
- Custom status sentences ("Focusing until 17:00") need a server field: a follow-up, not this pass.

**3. Settings › Profile (`apps/desktop-gpui/src/settings/` profile page).**
- The page **is** the card, drawn large (about 420 px): click the banner to change it ("Change banner" on hover and always reachable by keyboard), click the picture to change it, edit the name and the bio in place (dashed underline as the hint).
- Beside it: Remove picture and Remove banner, and anything the page has today that the card can't hold.
- A save bar appears only when something changed: "You changed your banner and bio" with Undo and Save. Nothing is saved until Save, as today.

**4. Live previews in Settings.**
- **Appearance:** a preview of three messages on top that follows theme, spacing and text size as they change; theme choices as small drawn tiles of the app, not radio rows.
- **Messages:** a sample message row that follows its options (time format, compact, and so on).
- **Sounds:** a play button on each sound.
- **Notifications:** a sample alert that follows the options.
- Each page: a one-line description under its title, choices grouped in cards, not a wall of rows.

## Rules

- Presence is never colour alone: the word is always there (card plate, user bar), and the ring has its accessible name.
- Every new control is a real button with a name and focus ring; keyboard reaches everything a click does.
- No new crates. Client only; no protocol or server change.
- Each part ships as its own PR, walked on screen, with before/after screenshots.

## Slices

1. Card and user bar (parts 1 and 2), with the presence-ring helper in `avatar.rs`.
2. Settings › Profile in place (part 3).
3. Live previews (part 4), Appearance first.

Follow-ups: the personal colour (B), custom status sentences, local time and "here since" chips (both need server fields), and the presence ring on every avatar (members list, DMs).

## Profile extras in the app (2026-12-19)

With `profile_extras.v1` on the server (#303), the app shows and sets them; on an older server everything looks as before.

- **Status sentence.** It takes the status word's place in the user bar and on the card's plate (`@user · Focusing until 17:00`), in the status colour. The word is still said: in the picture's and the bar's accessible names, and on hover. Set it on your own card (see "Your own card and the bar" below, which replaced the status menu) or in Settings › Profile beside the card. Views showing a sentence with an end redraw when it passes (`status_sentence::EndTimer`).
- **Your colour.** Eight swatches and None (the colour the app picks from your id) in Settings › Profile. Each maps to a hue in `avatar::Paint`, a little darker for teal and green so white initials keep 3:1. It paints the card's band when there's no banner image and the picture's fallback, on the card, in Settings and in the user bar.
- **Local time.** "Show my local time" under On your card, off by default, says it tells people roughly where you live. The card's chip reads "14:32 where Markus is" (no pronoun guessed), redrawn each minute while the card is open.
- **Here since.** A chip, "Here since Dec 2026".
- Everything on Settings › Profile, the sentence included, waits for Save, as the name and bio do; the save bar names it ("You changed your status and colour").

## The card as "A. The person" (2026-12-23)

The founder picked this from three drawn versions: the card answers "who is this?" first. It replaces the scene of part 1 above; the colours, sizes and corners stay the app's own.

- **The banner** is 124 px tall with nothing on it. A photo fills it and is cut at the edges. A see-through picture (more than 2 % of it lets the card through) stands whole on the person's colour, 9 px from the edges. Without one it's the drawn band. The app makes each banner once for the card's size, off the UI thread, and learns there whether it's see-through (`avatar/banner.rs`); an animated one stands still. The last 30 made are kept. One that couldn't be had is tried again when a card next opens, at most once a minute.
- **Under it** (`profile_card/head.rs`): the name (20 px, 17 px after 22 characters, two lines at most), @username, the status as a shape and a word, the time where they are, and their sentence with "until 17:00" when it ends. The picture is 72 px, at the right. A sentence is never cut: it's at most 80 characters, and a cut would hide its end. One that already ends in "until …" isn't told twice. The end is on your clock: beside a clock that isn't yours it says so ("until 11:00 your time", or "Lunch until 17:00, 11:00 your time" where they wrote the end themselves). A midnight goes by the day it ends: "until midnight", "until midnight tomorrow", "until the end of 26 Dec".
- **Then** their voice room with what they share, with how many, and Join, which joins as the Details panel's does (Switch while you're in another call; a press before it could be seen doesn't count); their bio; their roles; "Friends" and "2 workspaces shared"; a friend request; and the buttons. "Here since" is gone.
- **Settings › Profile** draws the same card at the same size, so what's cut there is what others see cut. A picture or banner is tried where it's picked, and one the app wouldn't draw (over 25 megapixels, broken, another format) is refused there in words (`avatar/picked.rs`): the server takes up to 40 megapixels, and nobody would see it.
- **An open card** asks for the profile again when the server says they changed (name or picture), when you block or unblock someone, and after missed events. A new banner, bio, colour or shared clock isn't announced to others, so those show when the card next opens.

## Your own card and the bar (2026-12-23)

- **How you're shown.** Under your name the four shapes stand side by side, the chosen one with its word; each says what it does on hover and to a screen reader. A press shows it at once. Changes go to the server one at a time in the order they're made, and the last one stays (`presence_choice.rs`, which the palette uses too); if it didn't take, the shapes go back and the card says why. Offline they can't be pressed.
- **Your status** (`profile_card/status_line.rs`) is a line under that. Pressed, it's a field with an icon, when it goes, and Set. An empty one clears it, as the cross beside the line does. The icon is an emoji at the start of the text (`status_sentence/icon.rs`), so every version of the app shows it, and it counts towards the 80 characters. The field gives way once the server has it; if it didn't take, it stays with what you wrote and says why.
- **While it's being set** you can go on: only what was sent gives way to the line, and the keys stay where you've gone. If it didn't take and the card is closed, it's said under the composer. Words you haven't set are still there when you open your card again, until the app closes; Escape and Cancel throw them away.
- **Keys.** Enter sets it. The icons are one Tab stop (`ui/grid.rs`): the arrows go through them, Enter takes one, and up from the first row goes back to the words. Escape puts the icons away, then the field, then closes the card. "Say what you're up to" in the ⌘J palette opens the card with the field ready.
- **An end in the words** (`status_sentence/reading.rs`) is taken out of the text and sent as the end: "Painting until 17:00", "Lunch for 30 min". The line under the choices says what was understood before you set it: "Goes at 17:00, read from your words."
  - Only at the very end, after "until", "till", "til" or "for", and only when something else is left. "Waiting until 5 people are here", "9 till 5" (a range), "Been coding for 6 hours" (how long it has lasted), "for 10 m" (metres) and "until tomorrow" stay words. So does a number with a dot that could be a day and a month, in either order: "until 06.01", "until 9.30".
  - `17:00`, `17.00`, `18.30`, `17`, `5 pm`, `5:30pm`, noon and midnight are read. An hour from 1 to 12 without am or pm is whichever comes first: "until 5" at 14:32 is 17:00. "05:00" is the morning.
  - A time that has passed today is tomorrow's, and said so: "Goes tomorrow at 14:00". Midnight ("midnight", "24:00", "0:00") is the next one.
  - Times are on this computer's clock and sent as a moment, so others see the end on theirs.
  - "for" takes up to 24 hours, also as "1.5 hours".
  - An end is settled when it's written or chosen, and that moment is what's set: "for 30 min" counts from then, however long the field stays open. If it has passed by then, the line says so and nothing is set until there's a new one. The same goes for a status that ends while you're changing its words.
  - In the hour the clocks repeat, a time is the next one still ahead.
  - "No end" keeps the words as they are, for "Counting till 10". Any other choice takes the place of the end in the words. Of a choice and words, the newer counts.
- **A status from before** keeps its words and its end until you change its words: opening it, or giving it an icon, reads nothing new into it. Older versions of the app show the text without the end.
- **The bar** is one button from edge to edge beside the gear: your picture in its ring, your name, and what you're up to in plain text, with your status as a shape before it unless you're online. In a call the call stands over you in the same frame: where, the connection, Leave; the microphone, the headphones, the camera and your screen under it. What's wrong with a call has the bar's whole width.
- **Everywhere a status shows** its end follows it (`status_sentence::Sentence`): your bar, the Friends group and page, and cards.
- **Settings › Profile** reads ends the same way and has the same choices; it still waits for Save.
