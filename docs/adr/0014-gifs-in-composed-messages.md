# ADR-0014: GIFs in composed messages

- Status: proposed
- Date: 2026-12-15
- Deciders: founder (pending), founding engineer

## Context

Picking a GIF sent it at once, through `POST /v1/channels/{id}/gifs`, as a message with
nothing else in it. The founder wants to compose: pick a GIF into the draft, write under
it, keep replying, and send when ready, as one message.

Stored messages could already carry text, files and a GIF together (an edit can add text
to a GIF message, or a GIF to a text one), and search and mentions work from the text. What
was missing was a way to *send* all of it at once. The server must still look the GIF up
with its provider itself, so a message can't carry files from anywhere else.

## Decision

- **One send path.** `PostMessageRequest` gains an optional `gif: GifChoice { gif_id,
  query }`. The server checks the text and files first (the usual rules: length, NUL, at
  most 10 files), then, for a GIF, whether you may post there, then looks the GIF up with
  its provider, then posts. A message must carry text, files or a GIF; a GIF alone is
  enough. The provider is told of the send only when the message is new, not on a retry.
- **The old endpoint stays.** `POST /v1/channels/{id}/gifs` is now a thin shim over the same
  path, for apps that still send GIFs that way. New apps don't use it.
- **No protocol bump.** Adding an optional field is an addition (ADR-0007). An older
  server rejects the field (`PostMessageRequest` denies unknown fields), so a new app
  talking to it gets a clear `invalid_request` instead of a message without its GIF. We
  chose this over growing `SendGifRequest`, which accepts unknown fields: there an older
  server would have quietly dropped the text.
- **One GIF per message**, as stored (`messages.gif` is one value); picking another
  replaces it in the draft.
- **Not queued.** A message with a GIF needs a connection, as files do: the server looks
  the GIF up when it's sent. Offline, the send fails with an error and the app keeps the
  draft (GIF, text, files, reply) to send again; nothing waits in the outbox. Every try
  at sending the same draft uses the same `client_message_id`, so a send that reached
  the server but whose answer was lost isn't posted twice.

## Alternatives considered

- **Body and files on `SendGifRequest`:** two send paths with the same rules to keep in
  step, and an older server would drop the text without saying so.
- **Queue GIF messages in the outbox:** would let them go later while offline, but the
  outbox would have to hold the GIF, and the provider could refuse it by then. Not worth it
  while files aren't queued either.

## Consequences

A new app needs a server with this change to send GIFs. Old apps keep working. If GIF
messages are queued one day, the outbox stores a `GifChoice` next to the text.
