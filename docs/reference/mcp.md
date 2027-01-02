# MCP server

`psconnector-mcp` is an MCP server for Claude Code, Claude Desktop, Codex and other MCP clients. It talks to
a running psconnector-view over the [command port](command-port.md).

## Setup

```bash
cargo build --release -p psconnector-mcp
```

```bash
claude mcp add psconnector -- /path/to/psconnector/target/release/psconnector-mcp
```

Without `--allow-input`, the tools marked below are refused.

## Tools

| Tool | Description | `--allow-input` |
|---|---|---|
| `screenshot` | The current screen, or a zoomed region of it | |
| `console_status` | Whether the PS5 is on or asleep, and whether the viewer is connected | |
| `osd` | Shows text in the viewer window | |
| `quality` | Reports or changes the stream quality | |
| `settings` | Every setting of the app, or one group, with its value and what it can be | |
| `settings_set` | Changes settings and keeps them; reports what they were | for `folders.*` |
| `picture_preset_save` / `picture_preset_delete` | Saves the picture in use as a preset; deletes one | |
| `release_all` | Releases every button | |
| `tap` / `taps` / `press` / `release` / `stick` | Controller input | ✔ |
| `macro_list` / `macro_status` / `macro_stop` | The macros, the one running and its output; stop it | |
| `macro_run` | Runs a macro, with an optional time limit, rest mode afterwards, start time or values for its options | ✔ |
| `macro_read` | A macro's `macro.json` and files, or one of them; without a name, how a macro is written | |
| `macro_save` | Saves a new macro, or changes one an AI made; it is not run | ✔ |
| `macro_test` | Tries an AI's macro against a recording of the game; nothing reaches the PS5 | |
| `macro_delete` | Deletes a macro an AI made | ✔ |
| `standby` / `wake` | Rest mode, wake up | ✔ |
| `guide_context` | What the guide panel knows: game, place, page, bookmarks | |
| `guide_suggest_game` | Asks the player whether they are playing a game it recognised | |
| `guide_set_place` | Records where the player is | |
| `guide_open` / `guide_search` | Shows a page or a search in the guide panel | |
| `guide_bookmarks` / `guide_bookmark_add` / `guide_bookmark_remove` | The game's bookmarks | |
| `guide_docs` / `guide_doc_read` / `guide_doc_write` / `guide_doc_append` / `guide_doc_check` | The game's notes: list, read, write, add to, tick a checklist item | |

The settings' groups are `picture`, `stream`, `display`, `controller`, `sound`, `guide`, `appearance` and `folders`.
A setting that cannot be changed now says why, such as the picture adjustment while HDR is on. Changing one marked
`reconnects` interrupts the picture for a few seconds.

Screen coordinates are always in 1280x720 space, whatever the stream quality.

## Writing a macro

An AI reads how a macro is written (`macro_read` without a name), saves one (`macro_save`), tries it (`macro_test`) and
starts it (`macro_run`). These are the tools of AI Chat in the app, with these differences:

- There is no card in the app: the client asks you before a tool is used, if it is set to.
- A change is not undone in the app. The script before it is gone unless the AI read it first.
- Recordings to try a macro against are made by AI Chat, which keeps the last two. Without one of the current game,
  `macro_test` says so.
- A trial can take some minutes. A client that gives up on a tool sooner needs a longer time limit for it.

It changes, tries and deletes only macros an AI made (`by_ai` in `macro_list`). Yours it can read and run. Scripts run in
Pocketbox, and the app has to be built with `ai-chat`.
