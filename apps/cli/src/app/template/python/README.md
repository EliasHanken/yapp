# {{title}}

A YAPP bot in Python, made with `yapp-cli app new --template python`. It answers
`/hello` with a button. Python 3.9 or newer runs it with its standard library alone: no
SDK, no `pip install`.

```sh
yapp-cli login <your username>        # once, on your server
yapp-cli app install "<workspace>"   # register and install it; saves the token and secret
python3 -m unittest                  # the signature checks
python3 bot.py                       # listens on 127.0.0.1:8787; Ctrl-C stops it
```

The server sends this bot its events as signed webhooks, so it needs an address the
server can reach. Point the app's webhook at it (`PUT /v1/apps/{id}/webhook`; the guide
shows how). A server sends webhooks to `http://` or local addresses only when it runs
with `--dev-webhooks`; anywhere else, put the bot behind HTTPS. Then type `/hello` in any
channel of that workspace.

- `yapp-app.toml` says what the bot is and what it may do (its scopes and commands).
  After changing it, raise `version` and run `yapp-cli app install` again.
- `bot.py` is the bot: an HTTP handler that checks each webhook and answers it.
  `http.server` is fine for a hobby bot; for anything bigger, put it behind a real web
  server, or move the handler into the framework you like: `verify.py` works anywhere.
- `verify.py` checks a webhook's signature (in constant time, five minutes either way,
  both secrets during a rotation) and drops repeated deliveries. Keep it as it is.
- `.yapp/` holds the bot's token and the app's webhook secret, readable by you alone.
  Never commit it (it's in `.gitignore`) or paste it anywhere; if it leaks, an admin
  rotates the token. On a server, use `YAPP_BOT_TOKEN_FILE` and
  `YAPP_WEBHOOK_SECRET_FILE` (or the variables themselves); `bot.py` lists them all.

Guide: `docs/guides/first-bot.md` in the YAPP repository.
