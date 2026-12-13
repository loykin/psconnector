# MCP server

`psconnector-mcp` lets an AI assistant with MCP support (Claude Code, Claude Desktop, Codex and others) see
the PS5 screen and play it. It talks to a running psconnector-view through the
[command port](command-port.md), so the viewer must be connected. No API key is needed.

## Setup

```bash
cargo build --release -p psconnector-mcp
```

```bash
claude mcp add psconnector -- /path/to/psconnector/target/release/psconnector-mcp
```

The assistant can only look by default. Add `--allow-input` at the end of the command to let it press
buttons, move sticks, run macros and put the console to sleep.

## Tools

| Tool | What it does | Needs `--allow-input` |
|---|---|---|
| `screenshot` | The current screen, or a zoomed region of it | |
| `console_status` | Whether the PS5 is on or asleep, and whether the viewer is connected | |
| `osd` | Shows text in the viewer window | |
| `quality` | Reports or changes the stream quality | |
| `release_all` | Releases every button | |
| `tap` / `taps` / `press` / `release` / `stick` | Controller input | ✔ |
| `macro_list` / `macro_status` / `macro_stop` | The macros, the one running and its output; stop it | |
| `macro_run` | Runs a macro, with an optional time limit, rest mode afterwards or start time | ✔ |
| `standby` / `wake` | Rest mode, wake up | ✔ |
| `guide_context` | What the guide panel knows: game, place, page, bookmarks | |
| `guide_suggest_game` | Asks the player whether they are playing a game it recognised | |
| `guide_set_place` | Records where the player is | |
| `guide_open` / `guide_search` | Shows a page or a search in the guide panel | |
| `guide_bookmarks` / `guide_bookmark_add` / `guide_bookmark_remove` | The game's bookmarks | |
| `guide_docs` / `guide_doc_read` / `guide_doc_write` / `guide_doc_append` / `guide_doc_check` | The game's notes: list, read, write, add to, tick a checklist item | |

Screen coordinates are always in 1280x720 space, whatever the stream quality.

Things to ask: "Look at the screen and tell me how to beat this boss", "Run the Code Vein farm", "Make a
checklist of the side quests in this chapter".
