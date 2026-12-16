# yapp-gpui

The YAPP desktop app, on [GPUI](https://www.gpui.rs)
([ADR-0008](../../docs/adr/0008-desktop-ui-framework.md)). License: AGPL-3.0-only.

```sh
cargo run -p yapp-gpui                        # signs in to http://127.0.0.1:7171
scripts/dev-app.sh                            # macOS: wrap it in "YAPP Dev.app"
```

Settings such as `YAPP_SERVER`, `YAPP_DATA_DIR`, `YAPP_DISPLAY` and the offline fixture are
in [docs/running.md](../../docs/running.md).

## How it's built

The app holds no protocol or storage code: everything goes through
[`client-core`](../../crates/client-core), which the views read state from and send
commands to. Start reading at:

| Module | What |
|---|---|
| `main`, `root`, `lifecycle` | Start-up, sign-in or chat, the window's life |
| `shell` | The main window: rail, sidebar, header, message list, composer, panels |
| `message_list`, `views`, `selectable_text`, `selection` | The virtualized message list, selectable text |
| `composer`, `text_input`, `drafts`, `mentions` | Writing messages |
| `editing`, `replies`, `reactions`, `pins`, `saved` | What you can do to a message |
| `emoji_picker`, `gif_shelf`, `sticker_shelves` | The picker: emoji, GIFs, stickers |
| `search`, `palette`, `message_panel` | ⌘K search and commands; lists of messages across channels |
| `members`, `settings`, `profile_editor`, `user_card`, `status` | People, settings, presence |
| `voice`, `push_to_talk` | Voice channels |
| `theme`, `icons`, `form` | Design tokens, icons, shared form pieces |
| `ui` | The component kit: buttons, rows, menus, toasts, pills, empty states |

Colours, spacing and sizes come from `theme` (see
[`docs/design/README.md`](../../docs/design/README.md)); pages are built from the `ui`
kit; icons are Lucide, see [`assets/icons/README.md`](assets/icons/README.md).

## Tests

Logic is unit tested in each module; views use GPUI's `TestAppContext`. Run them with
`cargo test -p yapp-gpui`. Anything visible gets a screenshot in its pull request.
`examples/icon_sheet.rs` renders icon sets side by side for comparing styles.
