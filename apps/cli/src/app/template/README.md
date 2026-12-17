# {{title}}

A YAPP bot, made with `yapp-cli app new`. It answers `/hello` with a button.

```sh
yapp-cli login <your username>        # once, on your server
yapp-cli app install "<workspace>"   # register and install it; saves the token
yapp-cli app dev                     # run it; Ctrl-C stops it
```

Then type `/hello` in any channel of that workspace.

- `yapp-app.toml` says what the bot is and what it may do (its scopes and commands).
  After changing it, raise `version` and run `yapp-cli app install` again.
- `src/main.rs` is the bot, on the `yapp-bot` SDK.
- `.yapp/` holds the bot's token and the app's webhook secret, readable by you alone.
  Never commit it (it's in `.gitignore`) or paste it anywhere; if it leaks, an admin
  rotates the token.

Guide: `docs/guides/first-bot.md` in the YAPP repository.
