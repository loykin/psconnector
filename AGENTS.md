# PsConnector: notes for agents

PsConnector plays a PS5 over Remote Play: `psconnector` (the console's protocol and decoding),
`psconnector-view` (the native app), `psconnector-mcp` (an MCP server driving the app), and
`psconnector-protocol` (what they share). The user-facing overview is [README.md](README.md).

## Read first

1. [docs/architecture/README.md](docs/architecture/README.md): the root of the documentation tree, and
   where each kind of change starts.
2. [docs/playbooks/workflow.md](docs/playbooks/workflow.md): what "done" means, the real-session check, and
   what must never be tried on the console, a controller or the display without asking.
3. The playbook for the area you change ([docs/playbooks/](docs/playbooks/README.md)).
4. [docs/playbooks/writing.md](docs/playbooks/writing.md): how to write replies, documents, commits and UI
   text.

The documents are the source of truth for structure and rules; this file only points at them.

## Commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/check-platform.sh
scripts/check-windows.sh
scripts/check-docs.py
```

## Never

- Commit or push unless asked.
- Commit captures, registration keys or links to private pages.
- Leave working files (logs, measurements, captures, notes, scratch) outside `.working/`, which git
  ignores.
- Send HID output reports the app does not already send, or try presentation modes other than vsync,
  without naming the risk and getting a yes ([workflow](docs/playbooks/workflow.md#never-without-asking-first)).
