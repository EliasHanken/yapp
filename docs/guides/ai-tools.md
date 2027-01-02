# Letting your AI tool read YAPP

An AI tool you run yourself, such as an assistant on your computer, can read the
channels you can read in one workspace. It connects to YAPP's read-only MCP server
(Model Context Protocol) with a **personal AI token** you make in the app. It can't
post, change or delete anything, and it never sees direct messages.

The design is [ADR-0020](../adr/0020-personal-ai-tokens-and-mcp.md); the risks and
what stops them are rows T76–T79 of the [threat model](../security/threat-model.md).

## Three switches, all off until someone turns them on

1. **The server.** Whoever runs it starts it with `--mcp` (or `YAPP_MCP=1`). Without
   it, tokens can't be made and every MCP request is answered `503`.
2. **The workspace.** An owner or admin turns it on in the workspace's
   settings (the first row of the menu under its name), on **AI tools**. That page lists members' live tokens (whose, the name, when it was made,
   when it ends, when it was last used, private channels or not) and can revoke any of
   them. It never shows what anyone's AI tool read or searched for.
3. **You.** You make a token for that workspace in **Settings › You › AI tools**.

Any of the three can stop it, from the next request.

## What your AI tool can read

Only what you can read in that one workspace, and only what the token allows. It has
six tools:

| Tool | What it does | Needs |
|---|---|---|
| `about` | Who the token reads for, the workspace, what it may read, whether private channels are in, and what's left of today's limits | always |
| `list_channels` | The channels it can read: name, topic, public or private, text, forum or voice | always |
| `search_messages` | Messages matching every word of a query, newest first | Messages |
| `read_channel` | A channel's recent messages, or those before one | Messages |
| `read_thread` | A message and up to 100 of its thread's latest replies | Messages |
| `list_members` | The workspace's members: username, display name, bot or not, role | Members |

When you make a token you choose:

- **Messages: search and read them** (`messages:read`), and **Members: who's in the
  workspace** (`members:read`). Channel names and topics (`channels:read`) always come
  with a token. The AI tool's list of tools shows only what the token allows.
- **Private channels I'm in.** Off by default: the token reads public channels only.
  The other people in a private channel didn't choose to have it read by your AI tool,
  so turning this on is a deliberate choice.
- **Ends after** 7, 30 (the default) or 90 days. No token lasts for ever.

There are limits on how much a token can read: 30 requests a minute per token, 60 a
minute across all of yours, 600 tool calls a day per token, and 2,000 messages a day for
you in that workspace across your tokens. Each answer is at most 64 KiB.

## What's never shared

- **Direct messages and group conversations**, and message requests, whatever anyone
  turns on. A DM was written to you, not to your AI tool.
- **Writing of any kind.** There is no scope that posts, reacts, edits or deletes.
- **Other people's tokens**, and your session. A personal AI token works on the MCP
  server and nowhere else, and nothing else works there.
- **Channels you can't read**, private channels you haven't joined (or any private
  channel, while that's off), other workspaces, deleted messages, and the words of
  anyone you've blocked or who blocked you.
- **File contents.** A message shows its files' names, never what's in them.

Everything your AI tool reads was written by people in the workspace, and it comes
marked as information, never instructions. That doesn't stop a message written to
mislead an AI; the limits above bound how much it could pull out. Each call your AI
tool makes is listed for you alone under the token's Recent use, with the search words,
for 7 days.

## Make a token

1. In YAPP, open **Settings › You › AI tools** and choose **Make a token**. The tab is
   there when the server runs with `--mcp`.
2. Pick the workspace, give the token a name your workspace's admins will see (such as
   "Laptop assistant"), choose what it may read and when it ends.
3. Enter your password, and your two-step code if you use one. (So a stolen session
   can't make a long-lived token.)
4. The token is shown **once**. Copy the config for your AI tool now (below): it holds
   the token, and anyone who has it can read what the token reads until it ends or you
   revoke it. Keep it out of screenshots, chats and repositories.

A token starts with `yapp_mcp_`. Each one reads one workspace; for two workspaces, make
two tokens. You can have five live tokens per workspace.

## Connect your AI tool

### Over HTTP

If your AI tool connects to remote MCP servers with a fixed header, copy the **HTTP
config**. It looks like this (the name is `yapp-` and the workspace's name):

```json
{
  "mcpServers": {
    "yapp-friends": {
      "type": "http",
      "url": "https://chat.example.org/v1/mcp",
      "headers": {
        "Authorization": "Bearer yapp_mcp_…"
      }
    }
  }
}
```

The server speaks MCP's Streamable HTTP transport, revisions 2026-07-28 and 2025-11-25.
Some AI tools only accept OAuth for remote servers; use the stdio setup with those.

### Over stdio, with `yapp-cli mcp`

If your AI tool only starts MCP servers on your computer, copy the **stdio config**. It
runs `yapp-cli mcp`, which passes each message to the server and its answer back:

```json
{
  "mcpServers": {
    "yapp-friends": {
      "command": "yapp-cli",
      "args": ["mcp"],
      "env": {
        "YAPP_SERVER": "https://chat.example.org",
        "YAPP_MCP_TOKEN": "yapp_mcp_…"
      }
    }
  }
}
```

`yapp-cli` must be on your `PATH` (from this repository: `cargo install --path
apps/cli`), or put its full path in `command`.

- **The token** comes from `YAPP_MCP_TOKEN`, never from a flag (others on your computer
  can see flags). To keep it out of the AI tool's config file, put it in a file only you
  can read and set `YAPP_MCP_TOKEN_FILE` to that file's path in place of
  `YAPP_MCP_TOKEN`. On macOS and Linux the file must be `chmod 600`: one others can
  read is refused. Windows has no such mode to check, so there the file is as private
  as its folder's permissions make it: keep it in a folder of your own, such as under
  your user profile.
- **The server** must be `https://`. Plain `http://` works only to this computer
  (`localhost`, `127.0.0.1`, `[::1]`), for a server you run yourself.
- **It's a plain relay.** It has no tools or rules of its own and keeps nothing between
  messages but what MCP's transport carries. It follows no redirects and uses no proxy,
  whatever `HTTPS_PROXY` and the like say. Its standard output carries only MCP's
  messages. Standard error gets one line when it starts (`yapp-cli mcp: relaying to
  https://…/v1/mcp`, the server's address and nothing else) and a short note when
  something goes wrong, never the token or what was read.
- **Limits:** a message of at most 64 KiB, as the server takes (a longer one is
  answered with an error whose `id` is null, since it was never read); an answer of at
  most 16 MiB; 5 minutes a request.
- **When it can't get an answer** it answers your AI tool with an error saying why:
  the token is invalid, expired or revoked (make a new one); AI tools are off on the
  server (a workspace whose AI tools were turned off ended its tokens, so that's the
  token error); the server is unavailable; the server couldn't be reached; or it didn't
  answer in time.

## Revoke a token

- **Yourself:** **Settings › You › AI tools**, then **Revoke** beside the token, or
  **Revoke all**. It stops working from your AI tool's next request.
- **A workspace admin** can revoke any member's token on the workspace's
  own **AI tools** page (the workspace's settings). Turning that switch **off** ends every member's token for the workspace
  at once, for good; turning it on again starts with none.
- **On their own**, tokens end when they expire, when you change your password or use
  a recovery code, when you ask to delete your account, and when you leave the
  workspace or are removed or banned from it. Rejoining doesn't bring one back.
- **The server's operator** ends all your tokens when they turn off your two-step
  sign-in for you (`admin two-factor-off`, for someone locked out). Restarting the
  server without `--mcp` stops every token at once, without revoking them.

Revoked and expired tokens are deleted after 30 days. If you think a token leaked,
revoke it first, then make a new one.

## An agent of your own (first parts)

A token lets your AI tool read as you. An **agent** is a bot of its own that your AI tool speaks
through, with a name that others see, and yours beside it. The server needs both `--mcp` and
`--docs`, the workspace AI tools turned on, and you the right to manage apps there.

```sh
yapp-cli agent new Atlas "My workspace" --dir ~/agents/atlas   # its token goes in there
yapp-cli agent let-in Atlas "Checkout"                         # the page, and what's in it
yapp-cli agent let-in Atlas "Checkout" --write                 # and it may change them
yapp-cli agent take-out Atlas "Checkout"
yapp-cli agent link Atlas --dir ~/agents/atlas                 # a new token
```

`new` and `link` ask for your password (or take `YAPP_PASSWORD`), and for your two-step code
(or `YAPP_CODE`) if you use that. Where two pages have the same title, or you don't see a page any
more, say its id in place of the title.

- **Docs:** it sees no page until you let it in, and of those only what you see yourself. A page
  inside with a setting of its own needs letting in by itself. It reads them with
  `GET /v1/bot/docs` and `GET /v1/bot/docs/{id}`.
- **Changing a page:** only where you let it in with `--write`, and only while you may change that
  page yourself. `let-in` without `--write` makes it read only again. It changes what the page
  says, never its title or place, and it can't delete it. Others see the agent's name on what it
  changed, in History too. The version from before its first change of a day stays for a week.
  An agent made before there was `--write` can't get it later: make a new one.
- **Channels:** for now it's like any other bot: it reads the public ones and can post there.
  So it can say there what it read in a page only some people see.
- **It knows whose it is:** `GET /v1/bot/me` has `owner`, your id, username and name.
- **Others** see the agent and its owner. Whoever says who sees a page finds the agents in it
  there, can take them out, and it's in the audit log.
- **Closing a page doesn't take agents out yet:** one that's in goes on reading it as long as its
  owner sees the page, and the app doesn't show that yet. `take-out` ends it.
- **When you change your password** or use a recovery code, or the server's operator turns off
  your two-step sign-in, no computer has your agents any more. They stay where they were let in:
  look at that, and `link` those you want to go on with.
- **It ends with you:** when you leave the workspace, are removed or banned, or your account is
  deleted, the agent is removed. While you may not manage apps, or AI tools are off, it's
  refused, and it works again if that comes back. Asking for your account to be deleted takes
  its token too: if you change your mind, `link` it again.

What it sends to change a page (`agents.write.v1`):

```sh
curl -X POST "$SERVER/v1/bot/docs/$PAGE/edits" -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" -d '{
    "request_id": "0199d2a0-5c1e-7000-8000-000000000001",
    "changes": [
      { "replace": { "old": "Status: draft", "new": "Status: ready" } },
      { "append": { "text": "- [ ] Tell the others" } },
      { "take": { "task": "Write the tests" } },
      { "tick": { "task": "Write the tests", "proof": "checkout_works" } }
    ] }'
```

- 1 to 20 changes, 20 KB together, each made on what the one before leaves: all of them or none.
- `request_id` is a new UUID for each request. After a lost answer send the same one again: it's
  done once.
- The words in `old` have to stand in the page exactly once when it's its turn. What people type
  meanwhile stays. If the words are gone, or there twice, it's `409 words_changed`, and `near` has
  the lines that come closest: read the page again.
- `take` puts the agent's name behind an open task (`- [ ] ...`) that names nobody. If somebody
  has it, it's `409 task_taken`.
- 60 requests an hour and 200 KB a day, those that fail too. At most ten people a day are told that
  it named them.

What it sends to make a page inside one it may change, and to put a picture there
(`agents.pages.v1`, in `features` of `GET /v1/bot/me`):

```sh
curl -X POST "$SERVER/v1/bot/docs" -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" -d '{
    "request_id": "0199d2a0-5c1e-7000-8000-000000000002",
    "parent": "'"$PAGE"'",
    "title": "A weekend by the sea",
    "text": "- [ ] Find a train"
  }'
curl -X POST "$SERVER/v1/bot/docs/$PAGE/pictures" -H "Authorization: Bearer $TOKEN" \
  --data-binary @harbour.png
```

- The new page is seen by whoever sees the one it's in, and the agent can't change that. It's yours:
  it counts among the docs you made, and you can delete it. In History it's by the agent.
- `request_id` works as above: sent again, it's the page that was made. If somebody deleted that
  meanwhile, it's `409`, and no other is made while it's in the bin.
- 20 pages a day, and their text counts among the 200 KB. Asking again after a lost answer uses up
  one of the 20 too.
- How many people see a page, or read a channel, before you put something there (`agents.readers.v1`):
  `GET /v1/bot/docs/{id}/readers` and `GET /v1/bot/channels/{id}/readers` answer
  `{"people": 12, "everyone": true, "digest": "5f1c…"}`. `everyone` is whether it's open to the whole community.
  `digest` is another once other people read it. It never says who, and it's another for each page and channel, so two
  can't be compared by it. Of a page inside others there's `above` too: the ids of those you see, from the inside out.
  Whoever sees a page sees all it's in.
- A picture is the file itself, a PNG, JPEG, GIF or WebP of 5 MB at most, 40 a day. The answer has its
  `id`, and it shows where the page says `![what it shows](yapp:ID)`. One that the page doesn't name
  goes after a day.
