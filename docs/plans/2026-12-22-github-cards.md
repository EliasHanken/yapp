# Live GitHub cards

A pasted link to a pull request, issue or workflow run becomes a card that stays current.
Builds on [incoming webhooks](2026-12-19-webhooks.md). **Status: slices 1 and 2 built
(see [as built](#as-built-slices-1-and-2)), [numbers](#numbers) like `#123` and
[more kinds of links](#more-kinds); the rest a plan.** Claims about our code were read in it. Claims about GitHub are linked, or marked **tried** (requests without
a token to a public repository, 2026-12-22) or **to verify**.

## Bot, app or built in?

**Built in.** The founder's rule makes a feature a bot if it only posts and reacts to
buttons. This does neither: it adds to *someone else's* message, and it decides who may see
a private repository's title. A bot would also have to read every message to find the links,
and post a second message under each. The roadmap's table says "(bot)"; this plan
changes that.

## What a person does and sees

1. Ada pastes a link and sends. The message appears at once; the card follows when GitHub
   answers.

   ```
   Ada  can someone look at this? https://github.com/acme/app/pull/412
     ┌ acme/app #412 · Open
     │ Make the login faster
     │ ✓ 11 checks passed · 1 running      Bo approved · waiting for Cy
     └ Updated a minute ago
   ```
2. Checks finish, Cy approves, it's merged: the card changes where it is. No new message,
   no ping, nothing unread.
3. An issue shows its title, state and who has it; a run its name, branch and result.
4. Ada, or a moderator, can choose **Show only the link** on the message.
5. If GitHub is down or the limit is used up, the card stays and says "As of 14:05". If
   there's nothing to show, there's only the link, and no error in the channel.
6. For a **private** repository there's a card only in channels an admin chose for it.
   Elsewhere it's a plain link, the same as a mistyped one.

## Goals, and what it leaves out

- Public links work with nothing to set up.
- A private title never shows in a channel nobody chose for it.
- Readers' apps never contact GitHub, so GitHub never learns who reads what.

**Left out:** merging or commenting from YAPP; pictures from GitHub; GitHub Enterprise
servers; other sites' previews; cards in direct messages (question 3).

**A failure if:** one private title reaches the wrong channel, a card says "passed" when it
failed, or a link makes our server call anything but GitHub's API.

## Three ways to build it

| | For | Against |
|---|---|---|
| An official bot | Proves the platform | Reads every message, needs the internet, and can't draw on Ada's message |
| Apps declare the sites they know and answer with a card | Would also do GitLab or Jira | An app would decide who sees private titles; a lot to design for one site |
| **In the server (picked)** | One place for the rules, the limit and the fetching | Each new site is our work |

## How it works

### The link and the fetch

- `link_cards/` in the server reads at most three links per message, exactly
  `https://github.com/{owner}/{repo}/` followed by `pull`, `issues` or `actions/runs` and a
  number. It keeps those parts and **never fetches the address itself**: each request is
  built from the constant `https://api.github.com` and checked parts.
- The client that follows no redirects (`tls::service_client`) and the check for private
  addresses at connect time (`apps/guard.rs`) exist already. A renamed repository answers
  `301` to `api.github.com/repositories/{id}/…` (**tried**); that exact shape is followed
  once. Answers are cut off at 1 MB and 5 seconds, and "not found" is kept for an hour.
- GitHub's text is someone else's: one line, bounded, nothing hidden, no mentions
  (`webhooks/github.rs` has this already).
- A pull request takes four requests: itself, its reviews, its check runs and its older
  commit statuses. All four work without a token on public repositories (**tried**).

### Staying current within the limits

[GitHub allows][rl] 60 requests an hour without credentials, counted for our whole server,
and 5,000 with an app's. With credentials, an [unchanged answer (`304`)][bp] is free.

| | Without credentials | With an app's |
|---|---|---|
| Shows | Title and state, one request | Everything, four requests |
| Refreshed | When someone opens the channel, at most hourly | Below |
| Room for | 60 cards an hour | About 1,250 changed cards an hour, unchanged ones free |

- **Checks running:** every minute for half an hour, then every five. **Open:** every ten
  minutes for a day, hourly for a week, then only when someone opens the channel.
  **Merged or closed:** only when opened, at most daily.
- One request at a time, as GitHub asks. One card is fetched once however many channels
  show it. When a tenth of the hour's limit is left, only new links are fetched.
- One person's links cause at most 20 new fetches in 10 minutes; a workspace's, 100 an hour.
- **Webhooks make it instant.** When a signed delivery reaches one of our webhooks about an
  item with a card, that card is refreshed now, at most once a minute. Added to `push`,
  `pull_request`, `issues` and `workflow_run`: `pull_request_review`, `check_suite` and
  `repository`, which [repository webhooks can send][wh]. They update cards and post
  nothing. GitHub [doesn't resend failed deliveries][rd], so the timetable stays as backup.

### Private repositories: the channel decides

**Whoever manages webhooks chooses the channel, and everyone who can read it sees the
card.** The choice says so: "Everyone in # dev, 14 people now and anyone who joins later,
will see titles, states, reviewers and checks from acme/secret." It covers the whole
repository, since anyone in the channel can paste any number.

- **First step, with no new connection:** a GitHub webhook *is* that choice; it already
  posts private titles into its channel today. What its signed deliveries say about an item
  is kept **for that channel only** and becomes the card there. It can't show an item
  GitHub hasn't told us about since the webhook was made.
- **Second step, a real connection:** a GitHub App with read-only access to pull requests,
  issues, checks, statuses and actions, on repositories picked on GitHub. An admin then
  picks channels for each repository in Settings › This workspace › GitHub. Tokens
  [last an hour][it]; the app's key is sealed like webhook secrets. GitHub warns that the
  [`installation_id` it sends back can be forged][su], so we confirm that the person
  connecting really has that installation before linking it.
- **A webhook's word is never used elsewhere.** Its admin knows its secret and could write
  anything, so for public repositories a delivery only says "look again".

**Why it can't leak sideways:** a card isn't part of the message. The message stores the
link's parts, and the card is looked up **by channel** each time it's sent. So a message
forwarded to # general loses a private card by itself. Cards aren't in search, bots'
messages, AI tools or notifications. Taking away a channel or a connection removes its cards
at once, and so does a public repository that stops being public, at the next look. What
people have read can't be taken back.

*Turned down:* showing it to each reader by their own GitHub account. More exact, but
everyone must sign in to GitHub, we'd hold a token for each, and a channel would no longer
look the same to everyone. Question 2.

### Data, protocol, app

- `github_items`: the channel it's for (none for public), the parts, what's shown, `ETag`s,
  `rev`, when to look next. `message_links`: the message, the parts, whether hidden. About
  1 KB a card; items no message links to are deleted daily.
- **`link_cards.v1`:** `cards` on `MessageDto`, and a `link_card.changed` frame to a
  channel's readers, applied only if its `rev` is newer, as `poll.changed` is.
  `PUT …/messages/{id}/cards/hidden` for the sender and those who may delete messages. An
  older app shows the link, as today; an older server sends no cards.
- **Who may do what:** reading is `authz::can_read` on the channel; choosing channels is
  the webhooks' power, `ManageWebhooks`, and needs access to that channel. Both are audited.
- **client-core** keeps the last card with the message, so it shows offline with its time.
  **The app** draws it in the look of messages' cards from the
  [official bots plan](2026-12-22-official-bots.md), sharing its drawing code.
- **Switches:** a workspace can turn cards off; an operator runs `--no-link-cards`, for
  servers that mustn't call out. Self-hosters can add their own app's credentials.

## Privacy, abuse, accessibility

- GitHub sees our server's address and which item, never the person, channel or message.
  Asking about a private link without a connection tells GitHub only that someone here has it.
- **Blocked people:** the card goes with their message, and is folded away with it.
- State is always a word and an icon, not only a colour. Read out as one line: "Pull request
  412, open, 11 checks passed, 1 running". Changes aren't announced.
- "Passed" shows only when every check finished well. With more than 100 it says "100+".
- **Threat model:** new rows for our server being used to reach others, private titles,
  forged deliveries, and using up the limit.

## Slices

| | What | Useful alone |
|---|---|---|
| 1 | Links read, public items fetched, `link_cards.v1`, tests against a stand-in for GitHub | Cards over the API |
| 2 | The card in the app, Show only the link, the workspace's switch | Public cards |
| 3 | Credentials, reviews and checks, the timetable | Cards that stay current |
| 4 | Webhooks: instant updates, and private items in the webhook's channel | Private cards with no new connection |
| 5 | The GitHub App: connecting, choosing channels | Every private item, on our server |
| 6 | Self-hosters make their own app by [GitHub's manifest flow][mf] | The same for them |

Slices 5 and 6 wait until slice 4 has been used and found too little.

## Decided here

Built in, not a bot; no pictures from GitHub, since they'd need another host; REST for all
of it, because it works with and without credentials and unchanged answers are free; no hint
in the channel that a private repository could be connected.

## As built: slices 1 and 2

Where the code differs from the plan above, and why:

- **`link_cards`, not `cards`,** on `MessageDto`, and `…/link-cards/hidden`: bots' messages
  are getting cards of their own.
- **A card's change takes the message's next `rev`,** as a poll's vote does, so an app that
  was away gets it by the replay it has. Every message showing an item takes one; only the
  newest 100 hear of it live, the others when an app next connects.
- **Shares fit 60 an hour:** 15 looks an hour for a person and 30 for a workspace, not 20 in
  ten minutes and 100, and every request counts, retries too. Opening channels has its own,
  5 and 10, and never what's kept for new links. Raise them with credentials (slice 3).
- **Each workspace has items of its own:** a shared answer would tell one workspace, by its
  time or by being there at once, that another links to the item. It costs a request for each
  workspace that links to the same thing.
- **"Not found" is good for a day,** so dead links aren't asked about over and over. A
  repository made public, or an item made after its link, gets its card up to a day later.
- **A card shows only while its message's text has the link.** The two are compared whenever
  cards are read, and an edit goes out with the cards that are left.
- **Cards turned on again reach one channel after the other.** If that stops halfway, turning
  them on once more finishes it.
- **`POST /v1/channels/{id}/link-cards/refresh`** is new: an app opens a channel it holds
  without asking the server for anything, so it says so, at most every 15 minutes.
- **The card always says "As of 14:05",** never "Updated a minute ago": without credentials
  it isn't live, and this is true whenever it's read.
- **Bots' and webhooks' messages get none.** Our GitHub webhook already says the title and
  state, and its links alone could use up the hour.
- **Hiding is for good** for the links a message has then, also if an edit takes one out and
  puts it back; another link added by an edit gets a card.
- A public repository that goes private loses its cards at the next look, so not before
  someone opens a channel that shows one an hour (a merged one: a day) after the last.

## Numbers

`#123` in a message is a link to that issue or pull request, in a channel that has a
repository (#916). Channels without one are as they were.

- **Someone chooses it.** Until now nothing said which repository a channel is about: our
  GitHub webhook doesn't keep it, and one webhook can serve many. So whoever may manage
  webhooks (`ManageWebhooks`) and can read the channel sets it, under Run … in the
  workspace's menu, on GitHub: `PUT /v1/channels/{id}/repository`. It's audited, and the log's entry shows only
  to those who can read the channel. Everyone who can read the channel sees the name.
- **One repository a channel,** so a number never means two things (question 4).
- **The app makes the link,** from the channel's repository and the number, for everyone's
  messages, bots' and webhooks' too. The server changes no text and gets no more requests:
  writing `#123` asks GitHub nothing, so a channel full of numbers doesn't use up the hour.
- **What is a number:** `#` and up to nine digits, by itself. Not in code or in a link
  that's there already, not `word#123`, `acme/app#123`, `#0`, `#007` or `#1.5`. A
  forwarded message keeps its text: its numbers were about the channel it came from.
- **The title comes when the pointer rests on it:** `GET /v1/channels/{id}/repository/{n}`,
  answered from what's held, or by a look for it. Those looks have a share of their own (10
  an hour for a person, 20 for a workspace) and never use the tenth kept for new links.
- **Choosing a repository gives nobody a private title.** Only public items have one. For a
  private or a missing one, and past the limit, the hint says only `acme/app #123`, and the
  server gives the same answer for all three. The link is there either way.
- **Cards off** (the workspace's switch or `--no-link-cards`) means no titles: numbers are
  still links, for which nobody asks GitHub.
- **`channel.repository.v1`:** an older app shows the text as before, and an older server
  names no repository, so there are no links and no page to choose one.

Known gaps: a colour such as `#333333` reads as a number in these channels; a message with
custom emoji has no links at all yet, so none of these either; links in messages can't be
reached by keyboard yet; and choosing another repository changes what the numbers in older
messages lead to.

## More kinds

Commits, releases and lines of a file have cards too (#916), by the rules of the others:
public ones, one request each, one of the three links in a message, the same shares.

| Link | The card |
|---|---|
| `commit/{id}` | The first line of its message, its short id, who wrote it |
| `releases/tag/{tag}` | Its name and tag, who made it, "Released" or "Pre-release" |
| `blob/{branch}/{path}#L3-L9` | The file's path and those lines, ten at most |

- **They go by a name, not a number:** `github_items.name`, of letters, digits and `._-+@/#`
  alone, at most 200 characters. A link with others in its name (a space, `[id].tsx`) stays a
  link.
- **A file has a card only with lines.** Its first part is taken for the branch, tag or
  commit: nothing in the address says where a name with a slash (`feature/x`) ends, and
  asking for each guess would cost a request each. Those links stay links.
- **Lines are plain text in a monospace font,** each cut at 160 characters, with nothing
  hidden in them. A link to a branch shows what's on it now, not what was there when it was
  posted: the card says as of when, and a link to a commit (`y` on GitHub) never changes.
  Files over 1 MB and those that aren't text have none.
- **They count as settled,** so they're looked at again a day later at the earliest.
- **An older app** reads the new kinds as one it doesn't know and shows only the link.

**Not yet:** a link to a comment (`#issuecomment-…`) shows its issue's or pull request's
card, and showing the comment instead would take a second request to say what it's on. A
comparison of branches (`compare/a...b`) answers with every commit and file in it, and has
the same trouble with slashes.

## Questions only the founder can answer

1. **May I register a GitHub App in your GitHub account, for our server?** (a) Yes, (b) no,
   run without. My pick: **(a)**. It's free and takes about 10 minutes of yours. Without it
   there's room for 60 lookups an hour for everyone together, and cards show no checks or
   reviewers. That a GitHub App's id and secret raise the limit for public repositories, as
   GitHub states for OAuth apps, is **to verify**; if not, it's an OAuth app instead.
2. **Who may see a private repository's cards?** (a) Everyone in the channels an admin
   chose, (b) only people who sign in to GitHub and have access there. My pick: **(a)**, the
   same promise webhooks make today. It costs trust in the admin's choice; (b) costs about
   a week and a sign-in for each person.
3. **Cards in direct messages?** (a) No, (b) yes, for public links. My pick: **(a)** for
   now. The server must read a link to make a card, and encrypted direct messages are
   planned, so we'd be giving something we'd later take away. Costs: plain links there.
4. **Several repositories in one channel?** (a) One each, as built, (b) several: the first is
   the one `#123` means, and the others are written `app#123`. My pick: **(a)** until a
   channel asks for more. The server would answer (b) with a second table column and the app
   with another form of number; nothing built now stands in its way.

[rl]: https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api
[bp]: https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api
[wh]: https://docs.github.com/en/webhooks/webhook-events-and-payloads
[rd]: https://docs.github.com/en/webhooks/using-webhooks/handling-failed-webhook-deliveries
[it]: https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app
[su]: https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/about-the-setup-url
[mf]: https://docs.github.com/en/apps/sharing-github-apps/registering-a-github-app-from-a-manifest
