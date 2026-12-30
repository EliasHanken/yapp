# Running a community as a page

**Status: built**, the second step of "your own place" ([#941](https://github.com/EliasHanken/yapp/issues/941)). It stands on
[your settings as a page](2026-12-29-settings-as-a-page.md): what was decided there holds here too.

## What people get

What you open from "Run …" at the foot of a community's sidebar, or from the menu on its name (Run, Members and the rest), fills the window as your settings do: its pages
are listed where the sidebar is, the rail stays, and your call is at the foot of the list. The top of the list leads back to
where you were: "‹ Back to #general". `Esc`, `⌘[` (`Alt+←`) and a mouse's back button do the same.

## Decided here

| Question | Pick | Why |
|---|---|---|
| Your settings and this | One has the other's place. Back leads to where you were before both | Two pages on top of each other would make Back a guess, and could go round |
| Another community's | Has the place of the first, likewise | The same |
| Something of it asked for while it's open (a page picked in `⌘K`, Members) | Shown in the one that's open | What you did there isn't lost |
| Small questions, and what one of its buttons opens: a report, a new channel, a channel's editor, who's kept out, the welcome page | Over it, and back to it | You were in the middle of something |
| Someone's profile from People | Over it too, if you look at that community. Otherwise it goes there, as before | Their card shows what they may do in the one that's open |
| Message, Call, a panel | Leave it | You asked to be somewhere else |
| A webhook's address you haven't copied | Asked about on every way out, also to your settings | It's shown once |
| You don't help run it any more | It closes, with its question, and a line says so. People is one click away | Half of its list would be gone, and what's on screen could no longer be done |
| You're out of the community, or it was deleted | It closes, with every dialog it opened, and a line says so | Nothing of it may stay on screen |
| Who only sees People | The same page with only People in its list | It's what they had |
| Its name over the list | Gone: it's in the line over the page | It was said twice |
| Opened while you're in [your place](2026-12-29-for-you.md): a community's icon in the rail, `⌘K`, or a report in For you | Back leads to your place, by the name of what's open there | You go back to where you were, not to the community you ran |
| Your picture, `⌘0` | Leaves it, and asks first about an address you haven't copied | As a community's icon does |
| Your call | At the foot of the list. In a window under 760 wide or 480 high it's in the rail. Never in both | As in your settings |
| What a screen reader says as it opens | "Run Tidepool, Reports" | As "Settings, Profile" |

## How it's made

`paged.rs` has no dialog in it any more: both views that use it fill the window. `full_page.rs` was `settings_page.rs`, and
knows both of them through one trait, `FullPage`: where they lead back to, what would be lost, and how they are put away.
What closes the page once it isn't yours to run is `Shell::mind_who_runs_it`, on every change of your list of communities.

## Not in it

Anything else of the later steps. The "Run …" row in the sidebar came with your place
([#1014](https://github.com/EliasHanken/yapp/pull/1014)) and leads here. Who may do what is as it was.
