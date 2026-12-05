# Architecture

PsConnector is built from **purposes** (what a part is for), each one an interface, with **implementations**
plugged in behind it. Implementations vary along two axes:

- **Device or technique**: DualSense, DualSense Edge, Xbox Elite, any gamepad; VideoToolbox or software
  decoding; FSR or linear upscaling; HDR or SDR output.
- **Operating system**: macOS, Windows, others. What differs between them lives in one place, `platform`,
  never inside a purpose or a driver.

A part is chosen by asking what is there (the connected device's ids, the display's and GPU's capabilities),
in one place per purpose, not by scattered checks.

Why: almost every part has several options (pads, decoders, displays, operating systems), and more keep
coming. A new option must be a new implementation plugged into an existing interface, not a change
threaded through the code that uses it.

## `main`: the framework that connects them

`main` (with `app.rs`) is the composition root. It does no work of its own:

1. reads the settings and the command line,
2. builds what lives for the whole program (`app::outputs`: sound, and the controllers through
   `input::registry`) and hands each one the interfaces it needs (the session gets a `PadOutput`),
3. opens the window, which starts sessions,
4. and ends in order: `session::watch_quit_signal` for Ctrl+C / SIGTERM, `session::end_at_exit` once the
   window is gone (the session closed with the console before the program ends).

Nothing below `main` builds another purpose's implementation itself; it is given an interface.

## Rules

1. **No platform checks outside `platform/` and `video/hw/`.** `cfg(target_os)`, `cfg(unix)`,
   `cfg(windows)` and `cfg!(...)` appear only there and in the library's `platform.rs` (tests excepted).
   CI fails otherwise (`scripts/check-platform.sh`).
2. **Drivers do not know the OS.** A DualSense driver asks `platform::hid` to open a device shared; how
   macOS or Windows does that is the platform's business.
3. **Interfaces carry common ideas only.** Something only one device has (the DualSense's Bluetooth
   vibration mode) is exposed as one of that device's settings, which the UI lists without knowing them.
4. **Stages do not know each other's implementations.** Colour processing gets a texture and its colour
   space, whether it came from a zero-copy decoder buffer or a copy.
5. **Adding a device or a platform is adding a directory** (and one line in the registry that picks it).
6. **Measurement is part of the interface.** Timing that only some platforms can give (when a frame
   reached the screen) is an optional capability; others answer that they cannot.

## Layers

```text
psconnector-protocol   command port messages and settings shared by the viewer, MCP server and scripts
psconnector            the PS5 side: discovery, registration, session, stream, encryption, decoding
psconnector-view       the app: window, rendering, sound, controllers, macros, command port
psconnector-mcp        MCP server that talks to the viewer's command port
```

`psconnector` knows nothing of windows, controllers or displays: it takes input (buttons, sticks, touch,
motion) and gives out frames, audio, pad feedback and haptics.

## Purposes and their implementations

### Controllers (`psconnector-view/src/input`)

| Part | Interface | Implementations |
|---|---|---|
| Driver | `ControllerDriver`: started once with a `DriverContext` (the current connection, the pad name shown in the window, the recorder); sends its pads' input to the PS5 and returns where the console's output for them goes (`PadOutput`) | `drivers/generic` (gilrs: buttons and sticks of any pad), `drivers/dualsense` (touchpad, motion, haptics, trigger effects); later `drivers/dualsense_edge`, `drivers/xbox_elite`, `drivers/keyboard` |
| Output | `PadOutput`: feedback, haptics, reset, and the pad's own settings as a list (`Setting`) the window shows without knowing them | one per driver that plays output; `AllOutputs` when there are several; `NoPad` |
| Registry | the list of drivers, started in order | `registry.rs` |
| Mapping | back buttons and paddles to PS5 buttons, separate from drivers | later `mapping.rs` |

Drivers add to each other: `generic` drives buttons and sticks for every pad, and a driver for one kind of
pad adds what only it has. Each driver finds its own devices (by vendor and product id).

### Rendering (`psconnector-view/src/video`, decoders in `psconnector/src/video/hw`)

The stages form a graph, not one line: a stream takes one path through it, decided by a few branch
points. The path is known before connecting: `psconnector::decode_path` (`psconnector/src/video/path.rs`)
for the decoding and `video::plan` for the window's stages. The decoders take their output from it and the
settings offer only what it uses, so the settings cannot offer what a stream does not go through.

```text
                 ┌ H.264 ───────┐                     ┌ AI upscale (720p) ┐
stream ─ codec ──┼ H.265 SDR ───┴─ 8-bit 4:2:0 ── SDR ┴───────────────────┴─┐
                 └ H.265 HDR ─┬─ SDR window: BGRA, HDR mapped to SDR ───────┤
                              │                                             ├─ frame supply ─ picture pass ─┐
                              └─ HDR window: 10-bit HDR10 ──────────────────┘   (zero-copy   (SDR: adjust;  │
                                                                                 or copy)    HDR10: as sent)│
   ┌────────────────────────────────────────────────────────────────────────────────────────────────────┘
   └─ window larger: upscale ─ SDR: linear, FSR, MetalFX ───┬─ present ─ display control
                               HDR10: MetalFX (HDR mode) ───┤
      window not larger, or HDR10 with FSR: as it is ───────┘
```

| Branch point | Decided | By |
|---|---|---|
| Codec and size | when connecting (a change reconnects) | the Stream settings |
| HDR10 passed through or mapped to SDR | once, before the window opens | `video::hdr::decide` (the display) |
| Hardware or software H.264 | while decoding | the hardware decoder failing (software gives RGB, which AI upscaling skips) |
| AI upscale | each frame | the setting, `decode_path` (8-bit frames of a size the scaler takes) |
| Picture adjustment | each frame | the frame format (SDR only) |
| Window upscale | each frame | the setting, the window size, and for HDR10 the mode (`Mode::takes_hdr`) |

A new implementation goes in at its stage's interface below; a new branch (another codec, another
output format) goes in `decode_path` / `video::plan` first, so the decoders and the settings follow it
([video playbook](playbooks/video.md)).

| Stage | Where | Implementations |
|---|---|---|
| Decoder | `psconnector/src/video/hw` | VideoToolbox (H.264, H.265, HDR10), software H.264 (openh264); later Media Foundation / D3D11 |
| AI upscale | `psconnector/src/video/super_res.rs`, `hw::Upscaler` (`takes`, `new`, `scale`) | VideoToolbox super resolution (macOS 26: 720p SDR, H.264 or H.265, to 1080p, about 2.5 ms); none elsewhere |
| Frame supply | `video/gpu/supply.rs`, textures from `platform::video_surface` | Metal zero-copy; copy into a buffer; later D3D11 shared textures |
| Picture pass | `video/gpu/picture.rs` (picture.wgsl) | any format to the frame texture: 8-bit sRGB for SDR, linear float for HDR10 |
| Upscale | `video/upscale` (`Method`), the system's own from `platform::gpu_upscale` | linear, FSR (SDR frames), MetalFX spatial on macOS (SDR, and HDR10 in its HDR mode: 1080p to 5K 2.9 ms) |
| Present | `video/gpu/present.rs` (present.wgsl) | into the window, HDR fitted under the display's headroom |
| Display control | `platform::display` | macOS: EDR headroom, one more drawable in full screen, `presentedTime`; others: not available |

`video/gpu/mod.rs` only connects the stages. Each choice is made once, where its stage is set up: HDR
output from the display (`video::hdr::decide`, before the window), zero-copy when the platform gives
native frames (`FrameSupply::new`), the upscaler from the setting.

### Window (`psconnector-view/src/ui`)

| Part | Interface | Implementations |
|---|---|---|
| Screens | the start screen until connected, then the viewer (`app.rs` switches) | `setup.rs`, `viewer/` |
| Settings | one panel for choices kept between runs, the same on both screens; sections by purpose (Stream, Display, Controller) | `settings.rs` |
| Picture | the live adjustment panel beside the video | `viewer/picture_panel.rs` |
| Look | tokens and components from `design/tokens.json` | `theme.rs` |

Where each control goes, and how settings depend on the stream: [UI playbook](playbooks/ui.md).

### Sound and haptics

| Part | Interface | Implementations |
|---|---|---|
| Sound output | PCM in, played out (`sound.rs`) | cpal (on every system) |
| Haptics | the PS5's haptic stream, played on the pad | DualSense (USB and Bluetooth), rumble from haptics for pads without |

### Other purposes

| Purpose | Interface | Implementations |
|---|---|---|
| Text recognition (macros, MCP) | lines of text in an image | macOS Vision; later Windows OCR |
| Sign-in window | PSN sign-in in a web view | WebKit (macOS), WebView2 (Windows) |
| Processes and signals | quit signals, macro processes, stop a macro | Unix (signals, `/bin/sh`), Windows (Ctrl+C, `cmd`, kill) |
| Files | trash, private files (keys) | macOS Trash, Unix permissions; plain delete elsewhere |
| Desktop | open a URL, UI font | per OS |

## `platform/`

```text
psconnector-view/src/platform/
  mod.rs        the OS-facing interface (process, files, desktop, hid, display, video_surface, text,
                web_login) and the one place that picks an implementation
  macos/        display.rs (EDR), drawables.rs, present_time.rs, metal.rs, metalfx.rs, vision.rs, web_login.rs
  windows/      shell, signals, font, browser, sign-in window
  other.rs      other systems (Linux and other Unixes)
  unix.rs       shared by macOS and other Unixes: signals, sh, stopping a macro
  fallback.rs   what a system without a feature answers ("not available"), shared
  web_view.rs   the sign-in window (tao + wry) for systems with a web view

psconnector/src/platform.rs   file permissions
psconnector/src/video/hw/
  mod.rs        decoder interface
  macos/        vt.rs, hevc.rs, hdr10.rs, super_resolution.rs (VideoToolbox)
  none.rs       no hardware decoder
```

## Moving the code there

Each step keeps behaviour as it is, is checked on macOS (build, tests, clippy, a real session) and on
Windows through CI, and is its own commit.

1. Controllers: `ControllerDriver` and the registry; the DualSense and gilrs code become drivers. Done.
2. `platform/`: signals, processes, files, desktop and HID quirks; the CI check for rule 1. Done.
3. Rendering: `video/hw` in the library; the renderer's stages in the app; Metal, EDR and drawables
   into `platform/macos`. Done.
4. Text recognition and the sign-in window. Done.
5. `main` only composes: outputs, quit handling and the end of the program out of `app.rs`. Done.
6. New drivers (DualSense Edge back buttons, Xbox Elite) and `mapping.rs`, each tried on the device.
