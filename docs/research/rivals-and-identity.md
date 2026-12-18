# Rival apps, ideas to borrow, and three identity directions

Research, 2026-12-18. Asked for after the founder said the latest shell concept (a module
rail, a Home with a start box, a warm light look) "looks way too similar to Macro". The rule
stays: we never copy another app. We take ideas and functionality and make them our own.

**Method.** Public sources only: product sites, help centres, changelogs, launch posts,
design write-ups and reviews. No log-ins, no sign-ups, nothing downloaded or installed.
Where a source was thin or contradicted another, the text says so. Quotes are a few words
at most; everything else is paraphrased. Every source is linked in its row and again at the
end.

**How this relates to the roadmap.** The roadmap already has a table, "Ideas to build,
borrowed from the best apps" (100 ms budget, Remind me, Undo Send, the Activity inbox,
What's new, templates, Join at start time, link peek, Record a clip, voice messages,
forum topics, soundboard, Focus · Mixed · Play, and more). Nothing below repeats those; the
ideas here go one level deeper or come from apps the table didn't cover.

## In short

- **Ten to do first** (section 3): Requests for first contact; a better ⌘J palette;
  Silent send; calls that leave a thread; Wave · Ring · Drop in; Activity lanes with Reply
  later; a sidebar that tidies itself; the delight curve as a motion rule; Drafts as one
  object for people and agents; and the agent contract (a human owns, the agent is a
  delegate).
- **The look** (section 4): our accent, `#6d83f2`, has a hue of 230°; Discord's Blurple
  `#5865F2` is 235° and its old one `#7289DA` is 227°. **Workbench's accent is a blurple.**
  Whatever direction we choose, that colour should go.
- **Three directions**: **Ink** (a quiet page; people are the colour), **Instrument** (a
  well-made device; orange means live) and **Rooms** (every space has its own light).
  **Recommended: Ink.** Moving there from Workbench is about one slice (M).
- **AI** (section 5): use agents as delegates, drafts you approve, sources under every
  answer, saved prompts as commands, visible memory, a revert for every run and a visible
  sign when anything listens. Avoid invisible ranking, "omniscient" context, silent capture,
  sparkle buttons everywhere and anything that sends by itself.

## 1. What we studied

About 40 products in 8 groups. A striking number have shut down, been absorbed or changed
course since 2024, which is a lesson in itself (see the end of this section).

| Group | Apps | Material |
|---|---|---|
| Mail and focus | Superhuman, HEY, Spark | Good: help centres and feature pages |
| Async and video | Loom, Tella, Granola | Good |
| Work chat | Slack, Teams, Zulip, Twist, Campsite | Good, except Campsite (thin, see below) |
| Projects and docs | Linear, Notion, Height, Tana, Craft, Coda | Good, except Height (shut down) and Craft (marketing and reviews only) |
| Calendar | Notion Calendar (Cron), Amie, Vimcal | Good |
| Fun and community | Discord, Telegram, Gather, Around, Tuple, Figma/FigJam | Good, except Around (shut down) |
| AI-native | Macro, Dia/Arc, Raycast, Cursor, Claude, ChatGPT | Good; ChatGPT's agent page says the agent is no longer offered |
| Visual identities | Things 3, Teenage Engineering, Linear, Arc, Raycast, Family, Poolsuite, Playdate | Principles yes; exact colour and type rationale mostly not published |

**Thin or partly skipped.**

- **Campsite** wound down on 28 February 2025 and its code was released under a
  non-commercial licence; its founders joined Notion. Public detail on its features is
  mostly launch-day comments, so only two points are listed.
- **Height** shut down on 24 September 2025. Its AI features are known only from
  third-party write-ups, so it gets one caution, not ideas.
- **Teenage Engineering**: there is no software app to study, and we found no first-party
  statement on its colours or type; only the principle (readable at a glance) is used.
- **Poolsuite**: sources are from 2019 to 2021; used for one principle only.
- **Superhuman's Auto Drafts**: the help page exists but refused automated reading, so we
  don't describe how it works.

**Shut down, absorbed or changed course:** Campsite (closed), Height (closed), Around
(bought by Miro, standalone app announced to close March 2025; Miro's marketplace still
lists an experimental version, so its state is unclear), Coda (now "Superhuman Docs"),
Amie (moved its weight from calendar and to-dos to AI meeting notes), ChatGPT's agent
(retired per its help page), and The Browser Company, maker of Arc, now builds Dia. The lesson
for YAPP: a calm, fast core people use every day outlives clever surfaces; and an app
whose identity is one AI bet is fragile.

## 2. App by app: the smart things

Each row is one specific thing, why it works, and where it was found.

### Mail and focus

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Superhuman | A follow-up reminder you set while sending; if nobody answers by then, the thread comes back, optionally into its own Reminders split; a reply cancels it | The app remembers the open loop so you don't have to, and stays quiet when the loop closes itself | [Remind Me](https://help.superhuman.com/hc/en-us/articles/43822934607251-Remind-Me) |
| Superhuman | The command palette as a design discipline: one key everywhere, same key closes it, every feature is a command, the shortcut is shown next to each, fuzzy matching, synonyms shown as "Title (alias)", context boosts ranking, the last row is cut off to hint at more | Each rule removes a reason to reach for the mouse; showing the shortcut teaches it for free | [How to build a remarkable command palette](https://blog.superhuman.com/how-to-build-a-remarkable-command-palette/) |
| Superhuman | Onboarding as a 30-minute 1:1 session, including a challenge to leave the mouse alone | People keep the habits they practise in the first hour | [A single coaching session](https://blog.superhuman.com/the-fastest-way-to-inbox-zero-a-single-coaching-session/) |
| Superhuman | Split Inbox: inboxes split by rules you can see and choose from a library | Triage by kind before triage by item | [Remind Me (Split Inbox library)](https://help.superhuman.com/hc/en-us/articles/43822934607251-Remind-Me), [TechCrunch on AI categorisation](https://techcrunch.com/2025/02/19/superhuman-introduces-ai-powered-categorization-to-reduce-spammy-emails-in-your-inbox) |
| HEY | The Screener: a first-time sender waits for your yes or no, and your answer routes everything they send later | One decision per person instead of one per message; strangers can't reach you by default | [HEY features](https://hey.com/features/), [The Imbox](https://hey.com/features/the-imbox/) |
| HEY | Reply Later puts a message in a stack at the bottom of the screen; Focus & Reply then shows only that stack so you answer them one after another | Separates deciding from doing; batching replies is calmer than answering in place | [HEY features](https://hey.com/features/) |
| HEY | Places by kind: Imbox for people, The Feed (newsletters, shown already open), Paper Trail (receipts) | Different kinds of mail deserve different reading modes | [The Feed](https://help.hey.com/article/761-the-feed), [HEY features](https://hey.com/features/) |
| HEY | Notifications off by default; you turn them on per person or thread | The quiet default is the respectful one | [HEY features](https://hey.com/features/) |
| Spark | Gatekeeper pre-screens new senders; Smart Inbox and notifications separate people from automated mail | Same insight as HEY, offered as an option rather than a rule | [Spark features](https://sparkmailapp.com/features) |
| Spark | Shared drafts: teammates write one email together live, with private comments beside it, then one person sends | The draft is a shared object with its own discussion, separate from what goes out | [Shared drafts](https://sparkmailapp.com/help/spark-for-teams/shared-drafts-spark), [Shared threads](https://sparkmailapp.com/help/spark-for-teams/shared-threads-discuss-emails-with-your-team) |

### Async and video

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Loom | Emoji reactions and comments are pinned to a moment and appear on the video's timeline | Feedback lands exactly where it applies, and the timeline shows where the interest was | [Loom reactions and comments](https://support.atlassian.com/loom/docs/react-to-videos-with-emojis-and-in-video-comments) |
| Loom | After recording, AI makes the title, summary, chapters and tasks, and can turn the video into a doc, a ticket or a message | The boring wrapping is done for you. We found no description of how you review it first, which is the gap we'd fill | [Loom AI](https://www.atlassian.com/software/loom/ai) |
| Tella | Edit the video by deleting words in its transcript; remove filler words in one action, but leave a filler that runs straight into speech, since cutting it would make the words jump | Editing text is easier than editing a timeline; knowing when not to cut is the craft | [Edit a video](https://www.tella.com/help/editing/edit-a-video) |
| Tella | Silence removal has three strengths (Natural, Fast, Faster); layouts switch without redoing the edit | A small set of named choices beats a slider | [Edit a video](https://www.tella.com/help/editing/edit-a-video), [Automated editing](https://www.tella.com/docs/help/account/automated-editing) |
| Granola | You type rough notes during a meeting; afterwards "Enhance notes" fills in context from the transcript around *your* points, and you review and edit before sharing | The person decides what mattered; the AI only supports it. Notes are private until you share | [Zapier on Granola](https://zapier.com/blog/granola-ai/), [TechCrunch launch](https://techcrunch.com/2024/05/22/granola-debuts-an-ai-notepad-for-meetings) |
| Granola | No bot joins the call; audio is captured on your device and only the transcript is kept. Its own guidance: tell others you're using it | Less intrusive, but the duty to tell others moves to the user. A lesson for us: the product should do the telling | [Why Granola doesn't use a bot](https://www.granola.ai/blog/why-granola-doesnt-use-a-bot) |
| Granola | Recipes: saved prompts you call with `/` in chat, for one meeting or many, private or shared; answers cite the meetings they came from | Good prompts become team tools; citations make answers checkable | [Recipes](https://granola.ai/blog/say-hello-to-recipes), [Chatting with your meetings](https://docs.granola.ai/help-center/getting-more-from-your-notes/chatting-with-your-meetings) |

### Work chat

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Slack | AI huddle notes land in a canvas in the huddle's own thread; anyone in the huddle can pause or cancel them and everyone is told when they start or stop; not used when guests are present | The call leaves a trace where the conversation already lives, and consent is shared, not assumed | [AI huddle notes](https://slack.com/help/articles/31377193680019-Use-AI-to-take-huddle-notes-in-Slack) |
| Slack | Recaps: you pick channels and get a morning summary, limited to what you can already see | You choose the scope; the summary respects permissions | [Stanford IT on Slack AI](https://uit.stanford.edu/news/new-ai-tools-arrive-stanford-slack), [TechCrunch](https://techcrunch.com/2025/07/17/slack-bolsters-search-with-ai-adds-transcriptions-and-summaries-for-huddles) |
| Slack | "Later" (saved items plus reminders) became To-dos with deadlines and action items (October 2026) | Saving something is usually a promise to do something; the product now names it | [Slack updates and changes](https://slack.com/help/articles/115004846068-Slack-updates-and-changes) |
| Teams | Loop components: a table, checklist or task list sent in chat is edited live by everyone, and the same component pasted elsewhere stays in sync | The message *is* the shared object, not a link to it | [Loop components in Teams](https://learn.microsoft.com/microsoftteams/loop-components-in-teams), [Send a Loop component](https://support.microsoft.com/en-us/topic/ee2a584b-5785-4dd6-8a2d-956131a29c81) |
| Teams | Intelligent recap: after a meeting, notes, tasks, chapters and the moments you were mentioned; organisers can turn it off during the meeting | "Where was I mentioned" is the fastest catch-up there is | [Recap a Teams meeting](https://support.microsoft.com/en-us/teams/meetings-events/recap-a-teams-meeting) |
| Zulip | Every message has a topic; Recent conversations lists DMs and topics with filters (followed only, unread only, include DMs) for catching up after time away | Catch-up by conversation, not by channel, is how people actually think | [Recent conversations](https://zulip.com/help/recent-conversations), [Reading strategies](https://zulip.com/help/reading-strategies) |
| Twist | Every conversation is a titled thread; the inbox holds only threads you follow or are tagged in, and "Mark done" moves one out of the inbox from anywhere | A closed loop you can see is calmer than an unread count | [TechCrunch on the 2021 redesign](https://techcrunch.com/2021/10/12/doist-redesigns-twist-the-slack-alternative-focused-on-async-work/), [Twist](https://twist.com) |
| Twist | Scheduled threads for async stand-ups and check-ins | The ritual runs itself | [Scheduled threads](https://twist.com/integrations/apps/scheduledthreads) |
| Campsite | Posts, calls, docs and chat in one app, with an AI summary attached to each call and weekly digests | A call that leaves a written trace; the week summarised for you | [Product Hunt launch](https://producthunt.com/p/campsite-2/campsite-3), [Notion on Campsite's founders](https://www.notion.com/blog/welcoming-campsites-founders-to-the-notion-team) |

### Projects and docs

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Linear | Triage: new work from integrations and other teams lands in one place to be reviewed on purpose before it enters the backlog | Nothing arrives unseen, and nothing is lost | [Conceptual model](https://linear.app/docs/conceptual-model) |
| Linear | Priority inbox (September 2026): a Priority tab separates what needs you from what can wait, chosen by default rules you can change with sources and filters | Two lanes, with rules you can read, not a mysterious ranking | [Changelog: priority inbox](https://linear.app/changelog/2026-09-03-priority-inbox) |
| Linear | Agents are delegates, not assignees: give an issue to an agent and the human stays the assignee and stays responsible. Agents have their own user pages, admins choose which teams they reach, and they can't sign in or administer | Accountability stays with a person; agents are visible members with limited scopes | [AI agents](https://linear.app/docs/agents-in-linear), [Assigning issues](https://linear.app/docs/assigning-issues) |
| Linear | Themes from three inputs (base colour, accent, contrast) in LCH instead of 98 hand-picked variables | Any theme stays coherent and readable; one generator for light, dark and custom | [How we redesigned the Linear UI](https://linear.app/blog/how-we-redesigned-the-linear-ui) |
| Notion | The agent's instructions and memory are an ordinary page you assign to it, edit any time and can read | Memory you can see and correct is memory you can trust | [Introducing Notion 3.0](https://www.notion.com/blog/introducing-notion-3-0) |
| Notion | The agent works on a multi-step job for up to 20 minutes and tells you when it's done; scheduled and triggered agents were announced | Long work runs in the background and reports back instead of streaming at you | [Introducing Notion 3.0](https://www.notion.com/blog/introducing-notion-3-0), [3.0 release notes](https://notion.com/releases/2025-09-18) |
| Tana | Supertags turn any note into a typed object with fields (a `#person`, a `#task`); everything with the same tag becomes a table you can filter | Structure appears when you need it, from the text you were already writing | [Supertags](https://outliner.tana.inc/docs/supertags) |
| Tana | AI command nodes: a saved prompt that reads fields or the node's context and writes the result back; command nodes chain several commands | Prompts become reusable, inspectable tools | [AI command nodes](https://tana.inc/docs/ai-command-nodes), [Command nodes](https://outliner.tana.inc/learn/features/command-nodes) |
| Coda | Buttons let people make safe, defined changes (add or edit a row) without editing the doc itself; Packs receive only the parameters they're given, not the whole doc | Power for everyone, inside guard rails; least privilege by design | [Buttons and Packs](https://coda.io/resources/tips/buttons-and-packs), [Packs overview](https://coda.io/packs/build/latest/guides/overview) |
| Craft | Sub-pages shown as cards inside a page; Daily Notes with your calendar beside them | A page can be both a document and a home screen | [Fast Company review](https://www.fastcompany.com/91370860/craft-is-a-great-all-in-one-productivity-tool), [Craft](https://www.craft.do/) |
| Height | Went all in on "autonomous" project management (AI triage, backlog pruning, self-updating specs), then shut down in September 2025 | Not proof of anything, but a caution against an identity that is one AI bet | [AlternativeTo](https://alternativeto.net/news/2025/3/height-project-management-tool-to-shut-down-by-september-2025), [Shortcut](https://www.shortcut.com/blog/alternatives-to-height-app/) |

### Calendar

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Notion Calendar | A countdown to the next event in the macOS menu bar and one-click Join from there | The next thing is always one glance and one click away, without opening the app | [Notion Calendar](https://www.notion.com/product/calendar), [Getting started](https://www.notion.com/help/guides/getting-started-with-notion-calendar) |
| Notion Calendar | Share availability: mark free times, send a link, and it stays live while slots remain; it can hide times that clash with busy calendars; `S` opens it | Booking without the back-and-forth, in one key | [Getting started](https://www.notion.com/help/guides/getting-started-with-notion-calendar), [Notion acquires Cron](https://www.notion.com/blog/notion-acquires-cron) |
| Vimcal | Time Travel: press `Z` to see the calendar in any zone without changing settings; Slots: select free times on the calendar and copy them as text, shown in each reader's zone | Scheduling across zones becomes a keystroke, not arithmetic | [Time Travel](https://docs.vimcal.com/most-popular-features/time-travel), [TechCrunch](https://techcrunch.com/2022/11/15/vimcal-wants-be-the-most-nifty-calendar-app-on-the-block) |
| Amie | Drag a to-do onto the calendar and it becomes a time block you can stretch; drag an email into the to-do list | Turning intent into time is one gesture | [Amie tasks](https://amie.so/documentation/features/tasks), [TechCrunch](https://techcrunch.com/2024/01/24/amie-brings-your-email-inbox-to-its-calendar-app) |
| Amie | Later: bot-free meeting notes and an MCP server so other AI tools can read your calendar, to-dos and notes | Being reachable by others' agents is becoming table stakes | [Amie changelog](https://amie.so/changelog), [What happened to Amie](https://www.usecarly.com/blog/what-happened-to-amie/) |

### Fun and community

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Discord | Onboarding questions: each answer maps to channels, roles or both, so a newcomer's first screen is already tailored | People pick what they came for instead of reading 40 channels | [Onboarding FAQ](https://support.discord.com/hc/en-us/articles/11074987197975) |
| Discord | Soundboard sounds show their emoji in the channel even when you've muted the volume; admins set it per channel | The joke still lands for someone who can't or won't listen | [Soundboard announcement](https://discord.com/blog/ready-your-airhorns-discord-soundboard-is-coming), [Soundboard FAQ](https://support.discord.com/hc/articles/12612888127767) |
| Telegram | Hold Send to send silently: the message arrives without a sound, for someone who may be asleep | Courtesy as a one-gesture feature | [Silent messages and slow mode](https://telegram.org/blog/silent-messages-slow-mode) |
| Telegram | Topics turn a big group into separate areas with their own media and notification settings; any group can turn them on | Big rooms stay readable without splitting the community | [Topics in groups](https://telegram.org/blog/topics-in-groups-collectible-usernames) |
| Telegram | Voice messages can be turned into text (free users get a few a week) | Voice is fast to send, text is fast to read; you get both | [Engadget](https://www.engadget.com/telegram-now-offers-all-users-limited-transcriptions-of-voice-messages-185114448.html) |
| Gather | Three escalating ways to reach someone: Wave (a quiet notification; they can walk over, message or wave back), Ring (a sound, only if they're idle), Walk over (just talk). Do Not Disturb blocks Ring and Walk over | Interruption has levels, and the receiver's status decides which are allowed | [Wave, Ring and Walk Over](https://support.gather.town/hc/en-us/articles/17198170992660) |
| Gather | Statuses that change what you *hear*: "In Focus" silences the people around you, but they can still reach you for important things | Status isn't a label; it changes the room | [Set your status](https://support.gather.town/hc/en-us/articles/15910325944212), [Ambient Desks](https://support.gather.town/articles/4022229898-ambient-desks-beta), [Gather 2.0](https://www.gather.town/whats-new-2-0) |
| Around | Floating circular video heads that stay visible while you work in other apps | The call is present without taking the screen | [TechCrunch 2020](https://techcrunch.com/2020/03/18/around-video-calling/), [AlternativeTo on the shutdown](https://alternativeto.net/news/2025/1/the-video-call-app-around-is-shutting-down-just-over-a-year-after-its-acquisition-by-miro) |
| Tuple | Everyone can paint on the shared screen; right-click clears *your* paint; Shift draws a straight line | Small, exact controls make drawing on a share useful rather than messy | [Collaborative painting](https://docs.tuple.app/pairing-with-tuple/collaborative-painting) |
| Tuple | Separate mouse modes and keyboard modes for interacting with a shared screen. Thoughtworks warns that a remote pair can reach the whole desktop | Control is explicit, and the risk is real (relevant to our Remote help stage) | [Interacting with a shared screen](https://docs.tuple.app/article/85-windows-interacting-with-a-shared-screen), [Thoughtworks Radar](https://www.thoughtworks.com/radar/tools/tuple) |
| Figma | Cursor chat: press `/` and type next to your pointer; others see it as you type; it disappears five seconds after you stop; nothing is logged | Speech-like text: fast, ephemeral, private by design | [Cursor chat](https://help.figma.com/hc/en-us/articles/1500004414842-Send-messages-with-cursor-chat) |
| Figma | High five: shake your cursor (or hold `H`) and bump into someone else's; Spotlight pulls everyone's view to the presenter; audio inside the file, never recorded | Play and presence inside the work, not in a separate app | [Run meetings](https://help.figma.com/hc/en-us/sections/1500000700042-Run-meetings), [Audio](https://help.figma.com/hc/en-us/articles/1500004414622--Coming-soon-Use-audio-to-chat-with-your-team) |

### AI-native tools

| App | Smart thing | Why it works | Source |
|---|---|---|---|
| Macro | One workspace for mail, chat, docs, tasks, calls, calendar and CRM; @mention an agent in a thread to hand it work; give a task to an agent with its conversation attached; memory portable as markdown; connect Claude Code, Codex or Cursor over MCP | Agents are reachable where the work is, and bring-your-own-agent avoids lock-in. Its "omniscient" shared memory is the part we should not copy (see section 5) | [Macro](https://www.macro.com/), [Macro docs](https://docs.macro.com/) |
| Dia | Chat about the page you're on and @mention other tabs to compare them; Skills are saved AI shortcuts you can write in plain sentences; history as context is opt-in (7 days) | Context is explicit and chosen by you, and opting in is the default posture | [TechCrunch on Dia](https://techcrunch.com/2025/06/11/the-browser-company-launches-its-ai-first-browser-dia-in-beta), [iGeeksBlog](https://www.igeeksblog.com/dia-ai-browser-mac-launch/) |
| Arc | Idle tabs archive themselves after 12 hours by default (configurable), and come back from the archive into the Space they came from | The sidebar stays clean without anyone tidying it | [Arc release notes 2023](https://resources.arc.net/hc/en-us/articles/20498377604887-Arc-for-macOS-2023-Release-Notes), [How-To Geek](https://www.howtogeek.com/888738/ways-arc-transforms-your-web-browser-experience/) |
| Arc | Peek opens a link in an overlay so you keep your place; Spaces separate contexts, each with its own tabs | Leaving and coming back is cheap | [Zapier review](https://zapier.com/blog/arc-browser-review/) |
| Raycast | Quick AI on one hotkey in a floating window for one-off questions; AI Commands turn a prompt you reuse into a one-key command; AI Extensions let the model run your installed extensions' tools | AI lives in the same launcher and command model as everything else | [AI Commands](https://manual.raycast.com/ai/ai-commands), [AI Extensions](https://manual.raycast.com/ai/ai-extensions), [Raycast AI](https://www.raycast.com/core-features/ai) |
| Raycast | Focus: a floating bar shows the session's progress while chosen apps and sites are blocked | Focus is a visible state you entered on purpose | [Raycast Focus](https://raycast.com/core-features/focus) |
| Cursor | A checkpoint before each agent change, so you can restore files to before that request. Its forum shows restore has had bugs | Undo for a whole agent run; and a reminder that the revert must be rock solid | [Checkpoints](https://docs.cursor.com/agent/chat/checkpoints), [Forum](https://forum.cursor.com/t/checkpoints-are-still-broken/169425) |
| Claude | Artifacts open beside the chat as their own object; connectors can be set to always ask before a tool runs; "Manually approve" pauses before each action, and even "always allow" still asks before downloads and sensitive input | The thing being made is separate from the talk about it; approval is per tool, with hard stops | [Artifacts](https://support.claude.com/en/articles/9487310-what-are-artifacts-and-how-do-i-use-them), [Claude in Chrome permissions](https://support.claude.com/en/articles/12902446-claude-in-chrome-permissions-guide) |
| ChatGPT | The (now retired) agent paused for confirmation before high-impact steps, had a "watch mode" on some sites, and asked you to take over the browser for log-ins; it didn't capture what you typed while in control | The human does the sensitive step; the agent never sees the secret | [ChatGPT agent](https://help.openai.com/en/articles/11752874-chatgpt-agent) |

### Distinctive visual identities (principles, not looks)

| App | Principle | Why it works | Source |
|---|---|---|---|
| Things 3 | The Magic Plus button: tap for a menu, or drag it to the exact spot where the new item should go; "This Evening" splits Today in two | One playful control replaces many; a small idea of time (evening) gives calm | [Things features](https://culturedcode.com/things/features/), [MacStories](https://www.macstories.net/reviews/things-3-beauty-and-delight-in-a-task-manager/) |
| Family | The delight–impact curve: the less often a feature is used, the more delight it can carry (confetti after a backup), while daily flows get only tiny touches (commas that shift as you type an amount) | Delight stays special and never wears thin | [Family Values](https://benji.org/family-values) |
| Family | Fluidity: views slide in the direction of the tab you chose; a button's label morphs ("Continue" into "Confirm") using the shared letters; trays rise from where you acted, each a different height, one action each | You always know where you are and where you came from | [Family Values](https://benji.org/family-values) |
| Teenage Engineering | Products you can understand by looking at them; playful and industrial at once | Every control declares what it does | [designwanted](https://designwanted.com/teenage-engineering-creating-design-perspective), [Wallpaper on the OP-1](https://wallpaper.com/lifestyle/the-op-1-synthesiser-by-teenage-engineering) |
| Playdate | One bold object colour, a 1-bit screen and a crank: deliberate constraints that make it feel unlike a phone | A strong limit is more memorable than a rich palette | [Wikipedia](https://en.wikipedia.org/wiki/Playdate_(console)), [GamesRadar](https://gamesradar.com/playdate-how-the-publishers-of-untitled-goose-game-built-a-console-designed-to-spark-pure-joy), [Engadget](https://www.engadget.com/playdate-review-indie-games-crank-170054294.html) |
| Poolsuite | A complete, coherent world (a 1990s-style desktop for summer music), down to typography and pixel rendering | Commitment to one idea is what makes it memorable | [The Next Web](https://thenextweb.com/news/retro-os-mac-windows-music-poolside), [Boing Boing](https://boingboing.net/2021/10/28/poolsuite-conjures-the-perfect-1990s-desktop-environment.html/amp) |
| Linear | Three inputs generate every theme (see above) | Identity as a system, not a palette | [How we redesigned the Linear UI](https://linear.app/blog/how-we-redesigned-the-linear-ui) |
| Arc | Each Space is its own context; the browser feels like a place | Changing context can feel like changing rooms | [Zapier review](https://zapier.com/blog/arc-browser-review/) |
| Raycast | Everything, AI included, through one launcher and one command model | One way in keeps a powerful tool simple | [Raycast AI](https://www.raycast.com/core-features/ai) |

## 3. Ideas for YAPP, ranked

Ranked by value for cost, and by how well each fits where we are (the beta, then Connect,
App panels, events, Play, the Activity inbox). Cost: **S** a day or two, **M** a slice,
**L** a milestone. ★ marks the ten to do first.

| # | Idea, in YAPP's words | From | Where it lives | How it fits our rules | Cost |
|---|---|---|---|---|---|
| ★1 | **Requests.** The first DM from someone you share no space with, or no friend with, waits in Requests with Accept · Ignore · Block. Your answer decides where they land next time. Trusted people (same workspace, mutual friends) skip it | HEY Screener, Spark Gatekeeper | DMs; a Requests row at the top of Activity | Calm and safe by default for the strangers' soft launch; server-enforced (a request can't ring or ping you); reversible | S–M |
| ★2 | **A palette that teaches.** ⌘J follows Superhuman's rules: every feature is a command, the shortcut shows on every row, synonyms appear as "Mute (silence)", context ranks first, the last row is cut to hint at more, the same key closes it | Superhuman | ⌘J, composer `/` | Keyboard first; one registry that AI commands later join (#165) | S |
| ★3 | **Silent send.** ⌥↩ or the Send menu's "Send without sound": the message arrives with no sound and no OS banner, just the unread mark | Telegram | Composer's Send split button | Courtesy without a setting; works across time zones | S |
| ★4 | **Calls leave a thread.** Every voice call in a channel opens a thread ("Call · 14:02 · 4 people"); links, files and notes posted during the call go there; when it ends, it shows who came and how long. AI notes plug in later | Slack huddle threads, Campsite | Voice rooms, the channel | Uses threads we already have; no AI or recording needed | S |
| ★5 | **Wave · Ring · Drop in.** On anyone's profile card or in a voice room: Wave (a quiet nudge, they can wave back or join you), Ring (a sound, only if they're available), Drop in (join their open room). Focus status allows Wave only; Do Not Disturb allows nothing | Gather | Profile card, member list, voice | Interruption has levels and the receiver controls them; reuses presence | S–M |
| ★6 | **Activity lanes.** The Activity inbox gets two lanes with rules you can read, **Needs you** (DMs, direct mentions, replies to you, polls and approvals waiting on you, drafts to review) and **Later**; plus **Reply later** (`L`) and **Answer all**, which walks the stack with the composer open. `E` marks done from anywhere | Linear priority inbox, HEY Reply Later and Focus & Reply, Twist Mark done | Activity (already planned) | Rules, not a model, decide the lanes; keyboard first | S on top of Activity |
| ★7 | **A sidebar that tidies itself.** DMs and followed threads you haven't touched in 7 days fold into "Earlier"; a new message brings them back; pinned ones never fold | Arc auto-archive | Sidebar | Calm without chores; nothing is deleted | S |
| ★8 | **The delight curve, as a rule.** Rare moments get the big touch (first message in a new space, saving recovery codes, a first call), daily ones the smallest (a count that rolls, Send that morphs into Sent). Views slide in the direction you moved; menus rise from where you clicked | Family | Motion pass #59, the kit | Delight that doesn't wear thin; all off under reduced motion | S |
| ★9 | **Drafts, one object.** A draft is a thing you can see, share and review: yours, written with someone (co-edited with private comments, like an announcement), or made by an agent. All wait in a Drafts list and in Activity's Needs you; nothing sends without a person pressing Send | Spark shared drafts, Granola Enhance, Superhuman reminders | Composer, Activity, AI phase 1 | It *is* "drafts you approve", and also useful without AI | M |
| ★10 | **The agent contract.** An agent never owns work; it is a **delegate** on a thread or task a person owns. It shows as a labelled member with its own page (scopes, budget, who installed it). Its instructions and memory are a page you can read and edit. Every answer lists its sources. A run can be reverted as one unit | Linear delegation, Notion memory page, Granola citations, Cursor checkpoints | AI ADR, then agents in threads | Exactly AGENT.md §9 and our rules: bots with model access, scoped, audited, permission-bound | S (ADR) + M (build) |
| 11 | **Cursor chat and high fives on a share.** On a shared screen, press `/` and type next to your pointer; it fades 5 s after you stop and is never stored. Hold `H` and bump someone's pointer to high-five (a small sound, a burst) | Figma | Share, together stage 1 | Fun inside the work; ephemeral by design | S on top of stage 1 |
| 12 | **Your notes, filled in.** During a call you jot bullets in Call notes (yours, private). Afterwards, if everyone agreed to a transcript, an agent fills in context under *your* bullets as a draft; you edit, then post to the call's thread | Granola, Slack AI notes | Voice, the call's thread (★4) | The person leads; everyone sees a "transcribing" sign and anyone can stop it; no audio kept | M |
| 13 | **Saved prompts as commands.** A workspace's agent can register prompts as `/` commands (`/catch-me-up`, `/draft-release-notes`), each an editable page; answers come back as drafts with sources | Granola Recipes, Raycast AI Commands, Tana command nodes, Dia Skills | Composer `/`, ⌘J | AI through the same command registry as everything else | M |
| 14 | **Live cards.** A checklist or small table posted in chat is a live card everyone can tick and edit; paste its link in another channel and it stays the same card | Teams Loop components, Coda buttons | Messages, then App panels | Native components, server-checked edits; no embedded web | M |
| 15 | **Tasks from chat.** `T` on any message makes a task with the message linked; drag a task onto a calendar day to block time | Amie, Things Magic Plus, Twist | Message actions, a Tasks module (AGENT.md §10) | One gesture from talk to work | M |
| 16 | **Free times as a card.** Select free slots on your calendar, paste them in chat as a card that shows each reader the times in their own zone; one click books. `Z` shows any time in another zone | Vimcal Slots and Time Travel, Notion Calendar | Events (M4), composer | Keyboard first; no booking site | M |
| 17 | **Next event in the tray.** A countdown to your next event in the menu bar or tray, with Join that opens the voice room | Notion Calendar | Desktop tray, Events | Saves opening the app | S after M4 |
| 18 | **Moments on voice messages and clips.** React or comment at a moment; the marks show on the waveform or timeline | Loom | Voice messages, Record a clip | Feedback exactly where it applies | S on top of each |
| 19 | **Spotlight.** In a call, the presenter can ask everyone's YAPP to follow them to a message, a page or an event; each person accepts once and can leave with Esc | Figma Spotlight | Voice, events | Opt-in follow; great for stand-ups and community events | M |
| 20 | **Morning catch-up you choose.** Pick channels; each morning an agent writes a short catch-up of them, only from what you can read, with a source link on every line | Slack recaps | Activity, AI | Opt-in, permission-bound, sourced | M |
| 21 | **Take over.** When an agent reaches a step that needs a secret, a payment or a log-in, it stops and asks you to do that step yourself; it never sees what you type | ChatGPT agent | Agent runs, Connect | Human approval for high-risk actions (AGENT.md §9) | S (as a rule) |
| 22 | **Learn the keys in three minutes.** An optional in-app walkthrough after sign-up: a practice channel where you send, reply, react, jump and search without the mouse, with the shortcut on screen each time | Superhuman onboarding | First run, Settings › Help | Keyboard first, taught by doing | S–M |
| 23 | **Cut a clip by its words.** After Record a clip, delete words in the transcript to cut the video; one action trims long silences | Tella | Record a clip | Editing text is easier than a timeline | M |
| 24 | **Emoji when sound is off.** A soundboard sound always shows its emoji on the person who played it, so deafened or muted people still get the joke | Discord | Soundboard | Our sound rule: never rely on sound alone | S |
| 25 | **Tags that become fields.** Typing `#bug` or `#idea` in a message offers to make it a typed item with fields; all `#bug` items become a view | Tana supertags | Pages, Studio, later | Structure from what you already wrote | L |

**Why these ten first.** Five are small and make the beta calmer or safer right away
(Requests, Silent send, the palette, a self-tidying sidebar, the delight rule). Two give
voice, our strongest feature, a better social shape at little cost (Calls leave a thread,
Wave · Ring · Drop in). One makes the planned Activity inbox clearly ours (lanes and Reply
later). The last two are the foundation every AI feature stands on (Drafts and the agent
contract); building them first means AI phase 1 starts from trust rather than adding it
afterwards.

**Deliberately not borrowed.** Gather's 2D office map (charming, but a second spatial
metaphor beside channels); Around's always-on-top heads (our call pop-out already covers
the need, and floating windows are fragile on Wayland); Height's and Macro's background
"autonomous" work that changes things without asking; Discord's Super Reactions,
mostly a Nitro perk (fun rationed by a subscription goes against AGENT.md's "core free").

## 4. Look and feel: three directions

### Where we start

Workbench (#140) got a lot right and the directions keep it: hairlines instead of boxes,
icons with tooltips and shortcuts, 13 px dense type, undo toasts, light and dark as equals,
contrast tested on every run. Two things should change:

1. **The accent is a blurple.** `#6d83f2` is hue 230°, between Discord's Blurple
   `#5865F2` (235°, [Discord brand](https://discord.com/branding)) and its pre-2021 colour
   `#7289DA` (227°). A periwinkle accent on dark grey is the most Discord-like thing in our
   app today.
2. **Nothing is ours yet.** Neutral greys plus one accent is also how Linear, Notion and
   many other tools look; it's calm but anonymous. The founder's word for the concept was
   "Macro"; next time it could as easily be "Linear".

What Macro does that we now avoid: a warm, light, cream-like ground; a module rail with
a start box on a Home; agent answers in a panel beside a mixed list. We keep the
*functionality* (modules, a Home, agents in threads) and change the *look*.

All three directions keep: the 4/8/12/16/24 spacing; hairlines; icons with tooltips;
light/dark/system; reduced motion; WCAG AA (every pairing below was checked: text 4.5:1,
marks 3:1, against its own background).

---

### A. Ink: a quiet page, lively people

**The feeling:** a calm page of ink, where the only colour is the people in it.

The interface itself has no brand colour. It is ink on paper in light mode and chalk on
slate in dark. Colour belongs to **people**: each person has one of eight colours, and it
follows them everywhere they act together with you.

**Type (all SIL OFL):**
- UI and body: [Instrument Sans](https://fonts.google.com/specimen/Instrument+Sans) at
  13 px, or keep the system font (SF, Segoe UI) to save size; Instrument Sans only if the
  measured cost is small.
- Display, three places only (page titles, the Home date line, empty states):
  [Instrument Serif](https://fontsource.org/fonts/instrument-serif/about), large and quiet.
- Code: the system monospace, as today.

**Palette.**

| Token | Light | Dark | For |
|---|---|---|---|
| Page | `#FFFFFF` | `#101113` | Messages, pages |
| Side | `#F4F4F6` | `#17181B` | Sidebar, rail |
| Line | `#E3E3E7` | `#26282D` | Hairlines |
| Ink (text) | `#16171A` (17.9:1) | `#ECEDEF` (16.1:1) | Body, primary buttons' fill, focus ring |
| Muted | `#5D616A` (6.2:1) | `#989CA5` (6.9:1) | Labels, times |
| Danger / success / warning | Keep Workbench's | Keep Workbench's | States only |

**People's colours** (mark = rings, dots, pointers, 3:1; text = names and mentions, 4.5:1):

| | Light mark | Light text | Dark (mark and text) |
|---|---|---|---|
| Tomato | `#E5484D` | `#C4262E` | `#FF7A72` |
| Amber | `#C27A00` | `#8A5300` | `#F5B544` |
| Grass | `#2F9E44` | `#1F7A33` | `#5BC46E` |
| Teal | `#0E9C8E` | `#0B7569` | `#3CC8B4` |
| Sky | `#1C8CD6` | `#0E6AA8` | `#5AB4F5` |
| Violet | `#8E4EC6` | `#7337A8` | `#B98CF0` |
| Pink | `#D6409F` | `#B02A80` | `#F07CC4` |
| Olive | `#7C8A1E` | `#5C6714` | `#B5C24A` |

Colour is never the only signal (names and initials always go with it), and the online dot
keeps its own shape so Grass isn't mistaken for "online".

**Shapes and density:** as Workbench: 13 px body, radii 6 (rows, buttons) and
8–12 (menus, dialogs, composer); avatars as rounded squares. Primary buttons are an ink
fill with paper text; links are ink with an underline.

**Motion:** 120–180 ms ease-out. Direction-aware: a panel opened from the right slides from
the right; going back slides the other way. Send morphs into a quiet Sent. The delight
curve (idea ★8) decides where anything bigger happens. Off under reduced motion.

**Sound:** our wooden-mallet set, unchanged. Optional and off by default: each person's
colour maps to a note of a pentatonic scale, so a join sounds slightly different per
person, within the existing loudness targets.

**Signature: your colour follows you.** Your pointer on a share, your speaking ring in
voice, your cursor in Studio, the bar beside a message that mentions you, your name when
someone @s you: all the same colour, chosen once. The tone dial works through it: **Focus**
shows people's colour only on small marks; **Play** lets it fill names, reactions and
voice tiles.

**Borrows the principle from:** Things 3 and Craft (typography does the hierarchy), Figma
(each person has a colour in shared work), Family (motion that shows where you came from),
HEY (quiet by default). Not their looks.

---

### B. Instrument: a well-made device

**The feeling:** a precise instrument you play together; every control says what it does.

**Type (all SIL OFL):** [IBM Plex Sans](https://github.com/IBM/plex) 13 px for the UI;
IBM Plex Mono 11 px for labels in small capitals, times, counts, latency and every
shortcut, so numbers line up like a display.

**Palette.**

| Token | Light | Dark | For |
|---|---|---|---|
| Page | `#F2F3F3` (brushed aluminium) | `#0B0C0D` | Ground |
| Panel | `#FFFFFF` | `#161819` | Message list, panels |
| Line | `#CFD3D6` | `#2C3033` | Firmer hairlines |
| Text | `#0E0F10` (17.3:1) | `#E8EAEB` (16.2:1) | Body |
| Muted | `#555A5F` (6.3:1) | `#9AA0A6` (7.4:1) | Labels |
| Signal | `#FF5A1F` mark (3.1:1 on white) | `#FF6B35` (6.9:1) | Only things that are **live** |
| Signal text | `#B83A0C` (5.8:1) | `#FF8A5C` (8.4:1) | Live words ("On air", "Sharing") |
| Signal fill | `#C2410C`, white text 5.2:1 | `#C2410C` | Go Live, Start share |
| Level green | `#12A150` | `#12A150` | Meter segments |

**Shapes and density:** radii 2–4; controls look like keys (a 1 px heavier bottom edge);
toggles look like switches; shortcuts as keycaps everywhere; a 4 px grid you
can feel.

**Motion:** 80–120 ms, crisp, no bounce. Meters move in steps (segments light up) and only
while there is sound.

**Sound:** the same mallet family, drier and shorter; push-to-talk gets a soft key-click on
press and release.

**Signature: orange means live.** The only colour in the interface marks what is happening
*now*: someone speaking, a share, a recording, a call you're in. Glance at the window and
the orange tells you where life is. Voice shows as a strip of segmented level meters per
person, like a mixing desk.

**Borrows the principle from:** Teenage Engineering (readable at a glance), Playdate (one
bold colour, deliberate constraints), Raycast (one command model). Not their looks.

---

### C. Rooms: every space has its own light

**The feeling:** each community is a place with its own light; walking between them feels
like changing rooms.

**Type (all SIL OFL):** [Figtree](https://fonts.google.com/specimen/Figtree) 14 px for the
UI (friendly, very legible); [Bricolage Grotesque](https://github.com/ateliertriay/bricolage)
for space names, page titles and event cards.

**Palette.** Generated per workspace from three inputs (a base hue, an accent, contrast)
in LCH, the way Linear builds themes, so every admin's choice stays readable. The default,
**Lagoon**:

| Token | Light | Dark | For |
|---|---|---|---|
| Page | `#F2F8F7` | `#0D1716` | Ground, tinted by the space |
| Side | `#E3EFED` | `#132120` | Sidebar |
| Text | `#102321` (15.2:1) | `#E6F2F0` (15.9:1) | Body |
| Muted | `#4A5F5C` (6.3:1) | `#93AAA6` (7.4:1) | Labels |
| Accent mark | `#0E8A7D` (4.0:1) | `#34C3B1` (8.3:1) | Dots, rings |
| Accent fill | `#0B7368`, white text 5.7:1 | `#0B7368` | Primary buttons |
| Accent text | `#0A6C62` (5.9:1) | `#5FD6C6` (10.4:1) | Links, mentions |

A second preset, **Ember**: accent `#D9480F` on `#FBF5F2` (4.0:1) and `#FF7A45` on
`#17100D` (7.3:1). Admins pick a preset or a hue; the generator does the rest.

**Shapes and density:** more air: 14 px body, rows 32 px, radii 10–14 with continuous
(squircle) corners; voice rooms as soft tiles.

**Motion:** 160–240 ms; switching space cross-fades the tint; trays rise with a gentle
spring; reduced motion turns it all into instant cuts.

**Sound:** rounder mallet, slightly longer tails; spaces in **Play** tone may pick a
two-note motif for joins.

**Signature: the light changes when you change rooms.** Switch workspace and the whole
window takes on that space's light in a quarter of a second; voice rooms with people in
them glow softly in it.

**Borrows the principle from:** Arc (each Space its own context), Linear (themes from
three inputs), Poolsuite (commit to a world). Not their looks.

---

### Compared

| | Ink | Instrument | Rooms |
|---|---|---|---|
| One line | A quiet page; people are the colour | A precise device; orange means live | Every space has its own light |
| Calm (productivity) | Highest | High | Medium |
| Fun (Discord's half) | Through people, scales with the tone dial | Through tactility and liveness | Through colour and place |
| Distinct from Macro, Discord, Slack | Yes: no brand colour at all | Yes | Mostly; a tinted chrome nears Arc and must stay calm |
| Ties to features we're building | Share pointers, voice rings, Studio cursors, mentions | Voice meters, sharing, Go Live | Workspace templates, multi-instance |
| Risk | "Too plain", the founder's old complaint; monochrome buttons are common | Can feel cold or technical to a gaming community | Admin-chosen colours could look garish; more design work |
| App size | +0 to 2 font files (measure) | +2–3 font files | +2 font files |
| Move from Workbench | M | M | M–L |

### Recommendation: Ink

Ink is the one that's most *YAPP*: our promise is talk, work and play **together**, and Ink
makes the other people the visual subject. It keeps everything that's working (calm, dense,
hairlines, keyboard), removes the blurple, has nothing in common with Macro's warm cream or
Slack's aubergine, and gives the Focus · Mixed · Play dial something visible to do. Its
signature costs almost nothing because the features it lives in (pointers on a share,
speaking rings, Studio cursors) need a per-person colour anyway.

**Self-critique.** Ink's risk is the founder's earlier "too plain" feedback. The answer is
the people colours, icons on everything, the delight curve and Instrument Serif in exactly
three places; if a concept still reads as plain, borrow Instrument's segmented voice meters
in people's colours. Revisit after the first concept boards in Ink, shown side by side with
Instrument.

**What it costs to move from Workbench** (about one slice, M):

| Change | Workbench token | Becomes |
|---|---|---|
| Remove the accent family | `accent`, `accent_strong`, `accent_text`, `accent_pill` | Ink for fills and links; the person's colour for mentions |
| Mentions of you | `mention_me` | 7–8 % of *the mentioner's* colour, with a bar in it |
| Focus and selection | `focus_ring`, `selection` | Ink focus ring (2 px); ink at 12 % (light) and chalk at 20 % (dark) for selection |
| Toast action | `toast_action` | Paper on the ink toast, underlined |
| Grounds | `bg`, `sidebar`, `rail`, `panel`, `line` | Retuned to the cooler values above |
| New | — | 8 people's colours × mark and text × light and dark (32 values), each in `contrast.rs` |
| New | — | A stable colour per person (from their id; they can change it in their profile), per instance |
| New | — | Instrument Serif (one or two static files) loaded through GPUI's font loading; measured against the 40 MB budget |
| Keep | Spacing, radii, type scale, danger, success, warning | Unchanged |

Steps: tokens and contrast tests (S); the person colour and profile picker (S); the display
font (S); then walk every view on screen in both themes. Only after the founder picks a
direction should new UX concepts (the shell, Home) be drawn, in that identity.

## 5. AI in the flow

### How the AI-native apps do it

| Pattern | Who | How it shows up | For YAPP |
|---|---|---|---|
| **Agent as a teammate you mention** | Macro, Linear, Notion | `@agent` in a thread or comment; the agent replies in place | **Use.** Agents are bots (M3) with model access, mentioned like anyone |
| **Delegate, not owner** | Linear | Human stays assignee and accountable; agent is a delegate with its own page | **Use.** Core of the agent contract (★10) |
| **Drafts you review** | Granola (Enhance, then edit), Spark (shared drafts), Loom (auto titles and docs; review not described) | Output arrives as something editable before it goes out | **Use.** Every agent result is a draft or a reviewable change (★9) |
| **Saved prompts as commands** | Granola Recipes, Raycast AI Commands, Tana command nodes, Dia Skills | A named, reusable prompt behind `/` or a hotkey | **Use.** Through our one command registry (#165) |
| **Explicit context** | Dia (@tabs), Raycast (@extensions) | You pick what the model sees | **Use.** Context chips in the composer: this thread, this channel, a file; never "everything" by default |
| **Memory as a page** | Notion (instructions page), Macro (markdown memory) | You can read and edit what the agent "knows" | **Use.** Versioned, in the workspace, audited |
| **Sources on every answer** | Granola (citations to meetings) | Click a claim, land on its source | **Use.** Always; a summary line without a source isn't shown |
| **Per-tool approval** | Claude (manually approve; always ask per connector tool; hard stops for downloads and sensitive input), ChatGPT agent (confirm high-impact steps) | Pauses before acting | **Use.** Read tools may be pre-approved; writes, sends and anything external ask, per AGENT.md §9 |
| **Take over for secrets** | ChatGPT agent | The person does log-ins and sensitive input; the agent doesn't see it | **Use** (idea 21) |
| **Undo a whole run** | Cursor checkpoints | Restore to before the agent's change | **Use**, and test it hard: Cursor's forum shows how bad a flaky revert is |
| **Background jobs that report back** | Notion (up to 20 minutes, then notifies) | Work runs, then a notification | **Use**, with a visible run in the thread and a Stop button |
| **Shared consent for capture** | Slack (anyone can pause notes; everyone told; off with guests) | The room controls the recording | **Use**, and stricter: off by default, everyone sees it, anyone can stop it |
| **Capture without a bot** | Granola | No visible participant; the user is told to inform others | **Avoid** the invisibility. In YAPP the product tells everyone, always |
| **Omniscient shared memory** | Macro ("omniscient context" across mail, chat, docs and calls) | The agent sees everything | **Avoid.** An agent sees only what the asking person can see, and shows what it used |
| **Autonomous triage and rewrites** | Height (then shut down), Loom's auto-everything | Things change or get created without a person deciding | **Avoid** for anything others see. Suggestions are fine; changes need a person |
| **Inline completion while typing** | Cursor Tab | Grey text you accept with Tab | **Later, maybe.** In chat it risks people sending words that aren't theirs; if ever, off by default and marked |
| **Side panel chat** | Dia, Claude, Macro's Home | A chat beside your work | **Limited.** Our "side panel" is a thread with the agent in it, so the conversation is shared and kept, not a private box |
| **AI everywhere buttons** | Common | A sparkle on every surface | **Avoid.** AI comes through `@`, `/` and ⌘J only, so it stays quiet |

### Rules we'd put in the AI decision record

1. An agent is a bot with model access: same gateway, scopes, audit log and kill switch as
   any M3 bot. Anyone can code one; workspaces bring their own provider and key.
2. A person owns every piece of work; agents are delegates.
3. Every result that others will see is a draft until a person sends or approves it.
4. An agent sees only what the asking person can see, gets only the context that's chosen,
   and lists what it used.
5. Memory and instructions are pages people can read and edit.
6. Writes, sends and anything that leaves YAPP ask first; secrets and log-ins are done by a
   person.
7. Every run can be stopped while it runs and reverted after.
8. Listening (transcripts) is off by default, visible to everyone in the call, and anyone
   can stop it. No audio is kept.
9. AI enters through `@`, `/` and ⌘J; no AI buttons sprinkled on every surface; everything
   AI-made carries a label.
10. AI is optional: every core flow works with it switched off.

## Sources

Mail and focus:
[Superhuman: Remind Me](https://help.superhuman.com/hc/en-us/articles/43822934607251-Remind-Me) ·
[Superhuman: command palette](https://blog.superhuman.com/how-to-build-a-remarkable-command-palette/) ·
[Superhuman: coaching session](https://blog.superhuman.com/the-fastest-way-to-inbox-zero-a-single-coaching-session/) ·
[Superhuman: Auto Reminders and Auto Drafts (could not be read)](https://help.superhuman.com/hc/en-us/articles/40144492186515) ·
[TechCrunch: Superhuman AI categorisation](https://techcrunch.com/2025/02/19/superhuman-introduces-ai-powered-categorization-to-reduce-spammy-emails-in-your-inbox) ·
[HEY features](https://hey.com/features/) ·
[HEY: The Imbox](https://hey.com/features/the-imbox/) ·
[HEY: The Feed](https://help.hey.com/article/761-the-feed) ·
[Spark features](https://sparkmailapp.com/features) ·
[Spark: shared drafts](https://sparkmailapp.com/help/spark-for-teams/shared-drafts-spark) ·
[Spark: shared threads](https://sparkmailapp.com/help/spark-for-teams/shared-threads-discuss-emails-with-your-team)

Async and video:
[Loom: reactions and comments](https://support.atlassian.com/loom/docs/react-to-videos-with-emojis-and-in-video-comments) ·
[Loom AI](https://www.atlassian.com/software/loom/ai) ·
[Tella: edit a video](https://www.tella.com/help/editing/edit-a-video) ·
[Tella: automated editing](https://www.tella.com/docs/help/account/automated-editing) ·
[Granola: why no bot](https://www.granola.ai/blog/why-granola-doesnt-use-a-bot) ·
[Granola: Recipes](https://granola.ai/blog/say-hello-to-recipes) ·
[Granola: chatting with your meetings](https://docs.granola.ai/help-center/getting-more-from-your-notes/chatting-with-your-meetings) ·
[TechCrunch: Granola launch](https://techcrunch.com/2024/05/22/granola-debuts-an-ai-notepad-for-meetings) ·
[Zapier: Granola](https://zapier.com/blog/granola-ai/)

Work chat:
[Slack: AI huddle notes](https://slack.com/help/articles/31377193680019-Use-AI-to-take-huddle-notes-in-Slack) ·
[Slack: updates and changes](https://slack.com/help/articles/115004846068-Slack-updates-and-changes) ·
[Stanford IT: Slack AI](https://uit.stanford.edu/news/new-ai-tools-arrive-stanford-slack) ·
[TechCrunch: Slack huddle summaries](https://techcrunch.com/2025/07/17/slack-bolsters-search-with-ai-adds-transcriptions-and-summaries-for-huddles) ·
[Teams: recap a meeting](https://support.microsoft.com/en-us/teams/meetings-events/recap-a-teams-meeting) ·
[Teams: Loop components](https://learn.microsoft.com/microsoftteams/loop-components-in-teams) ·
[Teams: send a Loop component](https://support.microsoft.com/en-us/topic/ee2a584b-5785-4dd6-8a2d-956131a29c81) ·
[Zulip: Recent conversations](https://zulip.com/help/recent-conversations) ·
[Zulip: reading strategies](https://zulip.com/help/reading-strategies) ·
[TechCrunch: Twist redesign](https://techcrunch.com/2021/10/12/doist-redesigns-twist-the-slack-alternative-focused-on-async-work/) ·
[Twist](https://twist.com) ·
[Twist: scheduled threads](https://twist.com/integrations/apps/scheduledthreads) ·
[Campsite on Product Hunt](https://producthunt.com/p/campsite-2/campsite-3) ·
[Notion: Campsite's founders](https://www.notion.com/blog/welcoming-campsites-founders-to-the-notion-team) ·
[Campsite README](https://cdn.jsdelivr.net/gh/campsite/campsite@main/README.md) ·
[Campsite is winding down](https://www.campsite.com/blog/campsite-winding-down) ·
[Hacker News: Campsite licence](https://news.ycombinator.com/item?id=42692311)

Projects and docs:
[Linear: conceptual model](https://linear.app/docs/conceptual-model) ·
[Linear: method](https://linear.app/docs/linear-method) ·
[Linear: priority inbox](https://linear.app/changelog/2026-09-03-priority-inbox) ·
[Linear: AI agents](https://linear.app/docs/agents-in-linear) ·
[Linear: assigning issues](https://linear.app/docs/assigning-issues) ·
[Linear: UI redesign](https://linear.app/blog/how-we-redesigned-the-linear-ui) ·
[Notion 3.0](https://www.notion.com/blog/introducing-notion-3-0) ·
[Notion 3.0 release notes](https://notion.com/releases/2025-09-18) ·
[Tana: supertags](https://outliner.tana.inc/docs/supertags) ·
[Tana: AI command nodes](https://tana.inc/docs/ai-command-nodes) ·
[Tana: command nodes](https://outliner.tana.inc/learn/features/command-nodes) ·
[Coda: buttons and Packs](https://coda.io/resources/tips/buttons-and-packs) ·
[Coda: Packs overview](https://coda.io/packs/build/latest/guides/overview) ·
[Superhuman help: Coda Docs and Packs](https://help.superhuman.com/hc/en-us/categories/46127975063565-Coda-Docs-Packs) ·
[Craft](https://www.craft.do/) ·
[Fast Company: Craft](https://www.fastcompany.com/91370860/craft-is-a-great-all-in-one-productivity-tool) ·
[AlternativeTo: Height shutdown](https://alternativeto.net/news/2025/3/height-project-management-tool-to-shut-down-by-september-2025) ·
[Shortcut: Height alternatives](https://www.shortcut.com/blog/alternatives-to-height-app/)

Calendar:
[Notion Calendar](https://www.notion.com/product/calendar) ·
[Notion Calendar: getting started](https://www.notion.com/help/guides/getting-started-with-notion-calendar) ·
[Notion acquires Cron](https://www.notion.com/blog/notion-acquires-cron) ·
[Vimcal: Time Travel](https://docs.vimcal.com/most-popular-features/time-travel) ·
[TechCrunch: Vimcal](https://techcrunch.com/2022/11/15/vimcal-wants-be-the-most-nifty-calendar-app-on-the-block) ·
[Amie: tasks](https://amie.so/documentation/features/tasks) ·
[Amie changelog](https://amie.so/changelog) ·
[TechCrunch: Amie inbox](https://techcrunch.com/2024/01/24/amie-brings-your-email-inbox-to-its-calendar-app) ·
[What happened to Amie](https://www.usecarly.com/blog/what-happened-to-amie/)

Fun and community:
[Discord: onboarding](https://support.discord.com/hc/en-us/articles/11074987197975) ·
[Discord: soundboard announcement](https://discord.com/blog/ready-your-airhorns-discord-soundboard-is-coming) ·
[Discord: soundboard FAQ](https://support.discord.com/hc/articles/12612888127767) ·
[Discord: brand](https://discord.com/branding) ·
[Engadget: Super Reactions and soundboard](https://www.engadget.com/discord-nitro-will-let-you-annoy-your-friends-with-soundboard-noises-030020945.html) ·
[Telegram: silent messages and slow mode](https://telegram.org/blog/silent-messages-slow-mode) ·
[Telegram: topics in groups](https://telegram.org/blog/topics-in-groups-collectible-usernames) ·
[Engadget: Telegram transcription](https://www.engadget.com/telegram-now-offers-all-users-limited-transcriptions-of-voice-messages-185114448.html) ·
[Gather: wave, ring, walk over](https://support.gather.town/hc/en-us/articles/17198170992660) ·
[Gather: status](https://support.gather.town/hc/en-us/articles/15910325944212) ·
[Gather: Ambient Desks](https://support.gather.town/articles/4022229898-ambient-desks-beta) ·
[Gather 2.0](https://www.gather.town/whats-new-2-0) ·
[TechCrunch: Around](https://techcrunch.com/2020/03/18/around-video-calling/) ·
[AlternativeTo: Around shutting down](https://alternativeto.net/news/2025/1/the-video-call-app-around-is-shutting-down-just-over-a-year-after-its-acquisition-by-miro) ·
[Tuple: collaborative painting](https://docs.tuple.app/pairing-with-tuple/collaborative-painting) ·
[Tuple: interacting with a shared screen](https://docs.tuple.app/article/85-windows-interacting-with-a-shared-screen) ·
[Thoughtworks Radar: Tuple](https://www.thoughtworks.com/radar/tools/tuple) ·
[Figma: cursor chat](https://help.figma.com/hc/en-us/articles/1500004414842-Send-messages-with-cursor-chat) ·
[Figma: run meetings](https://help.figma.com/hc/en-us/sections/1500000700042-Run-meetings) ·
[Figma: audio](https://help.figma.com/hc/en-us/articles/1500004414622--Coming-soon-Use-audio-to-chat-with-your-team)

AI-native:
[Macro](https://www.macro.com/) ·
[Macro docs](https://docs.macro.com/) ·
[TechCrunch: Dia](https://techcrunch.com/2025/06/11/the-browser-company-launches-its-ai-first-browser-dia-in-beta) ·
[iGeeksBlog: Dia](https://www.igeeksblog.com/dia-ai-browser-mac-launch/) ·
[Arc release notes 2023](https://resources.arc.net/hc/en-us/articles/20498377604887-Arc-for-macOS-2023-Release-Notes) ·
[Zapier: Arc](https://zapier.com/blog/arc-browser-review/) ·
[How-To Geek: Arc](https://www.howtogeek.com/888738/ways-arc-transforms-your-web-browser-experience/) ·
[Raycast AI](https://www.raycast.com/core-features/ai) ·
[Raycast: AI Commands](https://manual.raycast.com/ai/ai-commands) ·
[Raycast: AI Extensions](https://manual.raycast.com/ai/ai-extensions) ·
[Raycast Focus](https://raycast.com/core-features/focus) ·
[Cursor: checkpoints](https://docs.cursor.com/agent/chat/checkpoints) ·
[Cursor forum: checkpoints](https://forum.cursor.com/t/checkpoints-are-still-broken/169425) ·
[Claude: artifacts](https://support.claude.com/en/articles/9487310-what-are-artifacts-and-how-do-i-use-them) ·
[Claude in Chrome: permissions](https://support.claude.com/en/articles/12902446-claude-in-chrome-permissions-guide) ·
[ChatGPT agent](https://help.openai.com/en/articles/11752874-chatgpt-agent)

Visual identities and type:
[Things features](https://culturedcode.com/things/features/) ·
[MacStories: Things 3](https://www.macstories.net/reviews/things-3-beauty-and-delight-in-a-task-manager/) ·
[Benji Taylor: Family Values](https://benji.org/family-values) ·
[designwanted: Teenage Engineering](https://designwanted.com/teenage-engineering-creating-design-perspective) ·
[Wallpaper: OP-1](https://wallpaper.com/lifestyle/the-op-1-synthesiser-by-teenage-engineering) ·
[Wikipedia: Playdate](https://en.wikipedia.org/wiki/Playdate_(console)) ·
[GamesRadar: Playdate](https://gamesradar.com/playdate-how-the-publishers-of-untitled-goose-game-built-a-console-designed-to-spark-pure-joy) ·
[Engadget: Playdate](https://www.engadget.com/playdate-review-indie-games-crank-170054294.html) ·
[The Next Web: Poolsuite](https://thenextweb.com/news/retro-os-mac-windows-music-poolside) ·
[Boing Boing: Poolsuite](https://boingboing.net/2021/10/28/poolsuite-conjures-the-perfect-1990s-desktop-environment.html/amp) ·
[Instrument Sans](https://fonts.google.com/specimen/Instrument+Sans) ·
[Instrument Serif](https://fontsource.org/fonts/instrument-serif/about) ·
[IBM Plex](https://github.com/IBM/plex) ·
[Figtree](https://fonts.google.com/specimen/Figtree) ·
[Bricolage Grotesque](https://github.com/ateliertriay/bricolage)
