# PsConnector

Play your PS5 from a Mac or a Windows PC over Remote Play, and let macros or an AI assistant play it too.

![The PS5 screen in the PsConnector window, with the bar on top](docs/viewer.jpg)

## What you can do

- **Play.** The console's picture and sound in a window, up to 1080p at 60 fps, with H.265 HDR on Macs that
  show it. Plug in a DualSense and the triggers, haptics, light bar, touchpad and gyro work as on the console.
- **Run macros.** A macro is a small program, usually Python, that presses buttons and reads the screen. Pick
  one in the bar and press ▶. It can stop after a set time and put the console to sleep.
- **Let an AI play or help.** Claude Code, Codex and other MCP clients can look at the screen and press
  buttons.
- **Keep a guide beside the game.** A panel next to the video with a small browser and notes for each game:
  bookmarks, the pages you read, and checklists you tick off as you play.

## Get it

Download the archive for your system from the
[releases page](https://github.com/loykin/psconnector/releases): macOS (Apple Silicon and Intel) or
Windows (x64).

The programs are not signed with a paid certificate. On Windows, SmartScreen may warn on the first run:
choose "More info", then "Run anyway". On macOS, run this once in the folder you unpacked:

```bash
xattr -dr com.apple.quarantine PsConnector.app psconnector-mcp
```

## First run

Open PsConnector (`psconnector-view.exe` on Windows). The start screen takes you through four steps:

1. **Find the console.** PS5s on your network are listed, on or asleep. You can also type an address.
2. **Sign in to PSN**, once. Sony's sign-in page opens in a small window; your password goes only to Sony.
3. **Pair**, once per console. On the PS5, go to Settings → System → Remote Play → Pair Device and type the
   8-digit number it shows.
4. **Connect.** A sleeping console is woken first.

The next time, it connects to the same console straight away. macOS asks for permission to use the local
network on the first run.

## Playing

- **Quality**: 360p (for macros), 720p or 1080p, in the bar. Changing it reconnects, which usually takes a
  few seconds.
- **Controller**: any game controller connected to the computer drives the PS5. Over Bluetooth on macOS,
  DualSense haptics are played as rumble by default; ⋯ → Vibration over Bluetooth → Detailed plays the full
  waveform.
- **Picture**: Settings → Picture adjusts brightness, shadows, highlights, contrast and colour while you
  watch. Save it as a preset named after the game. A new session always starts without adjustment. Upscaling
  to a large window can use FSR for sharper edges.
- **HDR**: with HDR turned on for the display in System Settings, the H.265 HDR stream shows as HDR. On other
  displays it is mapped to SDR. Macros and screenshots always get SDR pictures.
- **Sound** plays on the computer's default output. The speaker button mutes it.
- **Disconnect** and **Rest mode** are in the ⋯ menu.
- Start options: `--quality low|720p|1080p`, `--no-pad` (ignore local controllers), `--mute`, `--no-audio`.

## The guide panel

Press **Guide** at the left of the bar. The panel opens beside the video; drag its edge to make it wider,
press **Expand** to give it most of the window, or **Detach** to move it to a window of its own.

Choose the game you are playing from the list. Everything after that belongs to that game:

- **Guide**: a browser. Type an address or a few words to search. ☆ keeps the page; home shows your
  bookmarks and the pages you read recently.
- **Notes**: Markdown notes. Tick checklist items, add new ones with **+ Add item**, or edit the whole note.
  Notes are plain files in `~/.psconnector/games/`, so any editor can open them.

An AI assistant can read and write the notes, open pages, and ask whether you are playing a game it
recognised. It never changes the game without asking.

## Macros

Every folder with a `macro.json` in the `macros` folder next to the program is a macro:

```json
{"name": "Code Vein farm", "cmd": ".venv/bin/python -u farm.py", "limit_min": 0, "after": "standby"}
```

Only `cmd` is required. After adding one, choose ⋯ → Reload macro list. When a macro ends, however it ends,
every button is released. On Windows, macros run through `cmd /C`.

Macros talk to the viewer through the [command port](docs/reference/command-port.md). In Python, use
[`python/psconnector.py`](python/psconnector.py), which needs nothing outside the standard library:

```python
from psconnector import PS

ps = PS()
ps.tap('cross')
ps.stick('left', 0, -1); ps.sleep(0.5); ps.stick('left', 0, 0)
lines = ps.ocr(rel=(0.38, 0.63, 0.62, 0.75))   # text on screen (macOS)
if ps.should_stop(): ...                         # the time limit is reached
```

[macros/README.md](macros/README.md) describes every field, and [macros/menu-walk](macros/menu-walk) is a
complete example. A macro can also be started from the command line:

```bash
psconnector-view --run "Code Vein farm" --for 180 --after standby --at 01:00
```

## AI assistants

```bash
claude mcp add psconnector -- /path/to/psconnector-mcp --allow-input
```

Without `--allow-input` the assistant can only look. The tools are listed in
[docs/reference/mcp.md](docs/reference/mcp.md).

## Building from source

```bash
cargo build --release
```

This builds `psconnector-view` and `psconnector-mcp` in `target/release/`. Use release builds: video
decoding is slow in debug builds. On macOS, `scripts/macos-app.sh` wraps the build in an app with an icon.

CI (`.github/workflows/ci.yml`) checks formatting, lints, builds and tests on macOS and Windows, and audits the
dependencies. Pushing a tag `vX.Y.Z` on master builds a release (`.github/workflows/release.yml`); a tag with a
suffix such as `v0.1.0-rc.1` makes a pre-release.

More for developers:

- [docs/reference/library.md](docs/reference/library.md): using the `psconnector` library
- [docs/reference/diagnostics.md](docs/reference/diagnostics.md): logs, measurements and test switches
- [docs/](docs/README.md): how the program is built and the rules for changing it

## Platforms

macOS and Windows. Two things are macOS-only for now: H.265 (and so HDR), and reading text on screen
(`ocr`).

## License

MIT, except the patched `third_party/opus-decoder` and `third_party/egui-wgpu` (MIT OR Apache-2.0 each).
