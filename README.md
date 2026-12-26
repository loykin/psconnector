# PsConnector

PS5 Remote Play client for macOS and Windows, written in Rust. Besides playing, it can be driven by macros
and by AI assistants over MCP.

![PsConnector window](docs/viewer.jpg)

## Features

- Picture and sound up to 1080p60. H.265 and HDR on macOS.
- DualSense support: adaptive triggers, haptics, light bar, touchpad, gyro.
- Macros: scripts (usually Python) that press buttons and read the screen.
- MCP server, so Claude Code, Codex and other MCP clients can see the screen and press buttons.
- Guide panel next to the video, with a web view and Markdown notes per game.

## Install

Download a build from [releases](https://github.com/loykin/psconnector/releases) (macOS Apple Silicon/Intel,
Windows x64).

The builds are not signed. On Windows, SmartScreen warns on first run ("More info" → "Run anyway"). On
macOS, remove the quarantine flag after unpacking:

```bash
xattr -dr com.apple.quarantine PsConnector.app psconnector-mcp
```

## Setup

Start PsConnector (`psconnector-view.exe` on Windows):

1. Pick your PS5 from the list, or type its address.
2. Sign in to PSN. This is needed once.
3. Pair: on the PS5, Settings → System → Remote Play → Pair Device, then enter the 8-digit PIN.
4. Connect. A console in rest mode is woken up.

After that it connects to the same console on start.

## Usage

Quality (360p, 720p, 1080p) is set in the bar. Changing it reconnects.

Any game controller connected to the computer works. On macOS over Bluetooth, DualSense haptics are sent as
rumble; ⋯ → Vibration over Bluetooth → Detailed sends the full waveform, with some loss.

Settings → Picture has brightness, shadows, highlights, contrast and colour controls, and presets you can
save per game. FSR upscaling is under Picture → Upscaling.

Disconnect and rest mode are in the ⋯ menu.

Options: `--quality low|720p|1080p`, `--no-pad`, `--mute`, `--no-audio`.

### Guide panel

Guide (left of the bar) opens a panel beside the video. Drag its edge to resize, or use Expand / Detach.

Pick the game you are playing, then:

- Guide tab: a web view with search, bookmarks and recently read pages, kept per game.
- In Notes, search by title or text, or star a note to pin it. Use « to narrow the panel.
- Choose New note and start typing. Preview shows how the Markdown will look. Save uses the first line
  if you leave the title blank. You can also press Command+Enter on Mac or Ctrl+Enter on Windows.
- Return to the list to keep a draft. Each game keeps one draft. Tick tasks while reading, or choose
  Edit to change the text. If another editor changed the file, Save as copy keeps both versions.
- Notes are Markdown files in `<id>/notes/` under the games folder (Settings → Folders; first
  `~/.psconnector/games`). The draft and pins are in a hidden file beside them. The game’s ⋯ menu switches the panel between dark and light.

An AI assistant can read and write the notes and open pages through MCP.

## Macros

A macro is a folder with a `macro.json` in the macros folder. Choose that folder in Settings → Folders;
until you do, it is `macros` next to the program, or `~/.psconnector/macros` when there is none. Recordings
made with Record are saved there too.

To add a macro from anywhere else, open the macro list in the bar and choose Add macro…, then its folder (or a
folder holding several). It runs where it is; nothing is copied. A folder without a `macro.json` asks for the
command to run and gets one. Remove from the list, in the macro options, leaves the files alone.


```json
{"name": "Code Vein farm", "cmd": ".venv/bin/python -u farm.py", "limit_min": 0, "after": "standby"}
```

Only `cmd` is required. Run it from the bar, or:

```bash
psconnector-view --run "Code Vein farm" --for 180 --after standby --at 01:00
```

Macros control the viewer through the [command port](docs/reference/command-port.md) (127.0.0.1:8650).
[`python/psconnector.py`](python/psconnector.py) wraps it:

```python
from psconnector import PS

ps = PS()
ps.tap('cross')
ps.stick('left', 0, -1); ps.sleep(0.5); ps.stick('left', 0, 0)
lines = ps.ocr(rel=(0.38, 0.63, 0.62, 0.75))  # macOS only
if ps.should_stop(): ...                        # time limit reached
```

See [macros/README.md](macros/README.md) for all fields and [macros/menu-walk](macros/menu-walk) for an
example.

## MCP

```bash
claude mcp add psconnector -- /path/to/psconnector-mcp --allow-input
```

Without `--allow-input`, controller input, running macros, rest mode and wake-up are refused. Tools:
[docs/reference/mcp.md](docs/reference/mcp.md).

## Build

```bash
cargo build --release
```

Builds `psconnector-view` and `psconnector-mcp` into `target/release/`. Debug builds decode video too slowly
to use. `scripts/macos-app.sh` makes a macOS app bundle.

Releases are built by `.github/workflows/release.yml` from `vX.Y.Z` tags on master; `vX.Y.Z-rc.N` and
similar make pre-releases.

- [docs/reference/library.md](docs/reference/library.md): the `psconnector` library
- [docs/reference/diagnostics.md](docs/reference/diagnostics.md): logs, measurements, test switches
- [docs/](docs/README.md): architecture and contribution rules

## Platform notes

H.265, HDR and OCR are macOS only for now.

## License

MIT, except the patched `third_party/opus-decoder` and `third_party/egui-wgpu` (MIT OR Apache-2.0).
