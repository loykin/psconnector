# PsConnector

Cross-platform PS5 Remote Play client written in Rust. It runs on macOS and Windows.

PsConnector finds the PS5 on the network, pairs with it, shows its video at up to 1080p60, plays its sound and
sends controller input back. It drives the DualSense's adaptive triggers, haptics, touchpad and gyro; other
controllers work as plain gamepads. A panel beside the video shows guide pages and Markdown notes, stored per
game. Macros are recorded input or scripts that press buttons and read the screen. Scripts and the MCP server
control the app through the same local port.

MIT licensed. [Releases](https://github.com/loykin/psconnector/releases)

![PsConnector window](docs/viewer.jpg)

## Platforms

| | macOS (Apple Silicon, Intel) | Windows (x64) |
|---|---|---|
| Video | H.264, H.265 and HDR, decoded in hardware | H.264, H.265 and HDR, decoded in hardware |
| Upscaling | FSR, MetalFX, AI (depends on the Mac) | FSR |
| Text recognition for macros | yes | not yet |
| Xbox Elite paddles | over Bluetooth | over Bluetooth, with the controller's newer firmware |

Everything else is the same on both. H.265 and HDR on Windows need Microsoft's HEVC Video Extensions
and a graphics card that decodes them; without either, H.264 is offered alone. HDR is shown as HDR on a display
with HDR turned on before the app starts, and mapped to SDR on others.

## Installation

Download a build from [releases](https://github.com/loykin/psconnector/releases) and unpack it.

The builds are not signed. On macOS, remove the quarantine flag; on Windows, choose "More info" → "Run anyway".

```bash
xattr -dr com.apple.quarantine PsConnector.app psconnector-mcp
```

## Quick Start

1. Start PsConnector (`psconnector-view.exe` on Windows). On macOS, allow local network access.
   While no PS5 is paired, the start screen goes through steps 2 and 3 and connects by itself.
2. Sign in to PSN, with the account used on the PS5.
3. Turn the PS5 on (it cannot be paired in rest mode) and type the 8-digit number it shows under Settings →
   System → Remote Play → Pair Device.
4. Choose Connect. A PS5 in rest mode is woken up.

Sign-in and pairing are saved, so later runs start at step 4.

## Settings

| Section | |
|---|---|
| Picture | brightness, contrast, colour; can be saved as presets |
| Stream | resolution (360p, 720p, 1080p), codec, HDR; a change reconnects |
| Display | upscaling: FSR, and MetalFX or AI upscaling on Macs that support it |
| Controller | Which one plays when several are connected; what each button does on the PS5, per controller; DualSense vibration over Bluetooth |
| Guide | search site |
| Folders | where macros, games and notes are kept |

To choose what the paddles of an Xbox Elite do, turn the controller's profiles off (no profile light on). If they are
not in the list on Windows, connect by Bluetooth and update the controller in the Xbox Accessories app.

Full screen, disconnect and rest mode are in the ⋯ menu.

## Guide panel

Guide in the bar opens the panel left of the video. It lists games; each game has its own pages, bookmarks and
notes. The Guide tab is a web view that remembers the pages read and how far down they were scrolled. The Notes
tab edits Markdown files in the games folder, with checklists that can be ticked while reading.

## Macros

A macro is a folder with a `macro.json`. Record in the bar makes one from controller input. For a script, the file
names the command to run:

```json
{"name": "Code Vein farm", "cmd": ".venv/bin/python -u farm.py", "limit_min": 0, "after": "standby"}
```

Only `cmd` is required. Add macro… in the bar's macro list adds a folder from anywhere; folders inside the macros
folder are listed by themselves.

The script talks to the app over the [command port](docs/reference/command-port.md).
[`python/psconnector.py`](python/psconnector.py) wraps it:

```python
from psconnector import PS

ps = PS()
ps.tap('cross')
ps.stick('left', 0, -1); ps.sleep(0.5); ps.stick('left', 0, 0)
lines = ps.ocr(rel=(0.38, 0.63, 0.62, 0.75))  # not on Windows yet
if ps.should_stop(): ...                        # time limit reached
```

`--run` starts a macro from the command line. `--for` is a time limit in minutes, `--after standby` puts the
PS5 in rest mode at the end, and `--at` sets the start time:

```bash
psconnector-view --run "Code Vein farm" --for 180 --after standby --at 01:00
```

[macros/README.md](macros/README.md) lists the other fields. [macros/menu-walk](macros/menu-walk) is a working
example.

## MCP

`psconnector-mcp` is an MCP server that connects to the running app.

```bash
claude mcp add psconnector -- /path/to/psconnector-mcp --allow-input
```

Without `--allow-input`, it refuses to press buttons, start, save or delete macros, or wake the PS5 and put it in rest mode. The
tools are listed in [docs/reference/mcp.md](docs/reference/mcp.md).

## Build

```bash
cargo build --release
```

It needs `cmake`, for the SDL library that reads the controllers.

The binaries are `target/release/psconnector-view` and `psconnector-mcp`. Debug builds are too slow to decode
video. `scripts/macos-app.sh` makes a macOS app.

[docs/](docs/README.md) covers the architecture and contribution rules,
[library.md](docs/reference/library.md) the `psconnector` crate, and
[diagnostics.md](docs/reference/diagnostics.md) logs and test switches.

## License

MIT. `third_party/opus-decoder` and `third_party/egui-wgpu` are MIT OR Apache-2.0.
