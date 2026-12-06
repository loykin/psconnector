# Components

> Read this when: changing what a part owns, what it hands to the next part, or adding an implementation.
> Parent: [architecture/README.md](README.md)

Each section is a node of the tree (L1): what the part owns, its interfaces, what passes in and out, and its
implementations. The rules for changing a node are in the playbook it names.

## Video pipeline

Code: decoders in `psconnector/src/video` (`hw/` for the system's hardware), the window's stages in
`psconnector-view/src/video`. Rules: [video playbook](../playbooks/video.md).

The stages form a graph, not one line: a stream takes one path through it, decided by a few branch points.
The path is known before connecting: `psconnector::decode_path` (`psconnector/src/video/path.rs`) for the
decoding and `video::plan` (`psconnector-view/src/video/plan.rs`) for the window's stages. The decoders take
their output from it and the settings offer only what it uses, so the settings cannot offer what a stream
does not go through.

```text
                 ┌ H.264 ───────┐                     ┌ AI upscale (720p) ┐
stream ─ codec ──┼ H.265 SDR ───┴─ 8-bit 4:2:0 ── SDR ┴───────────────────┴─┐
                 └ H.265 HDR ─┬─ SDR window: BGRA, HDR mapped to SDR ───────┤
                              │                                             ├─ frame supply ─ picture pass ─┐
                              └─ HDR window: 10-bit HDR10 ──────────────────┘   (zero-copy   (SDR: adjust;  │
                                                                                 or copy)    HDR10: as sent)│
   ┌────────────────────────────────────────────────────────────────────────────────────────────────────┘
   └─ window larger: upscale ─ SDR: FSR, MetalFX ───────────┬─ present ─ display control
                               HDR10: MetalFX (HDR mode) ───┤
      window not larger, Off, or HDR10 with FSR: as it is ──┘
```

### Branch points

| Branch point | Decided | By |
|---|---|---|
| Codec and size | when connecting (a change reconnects) | the Stream settings |
| HDR10 passed through or mapped to SDR | once, before the window opens | `video::hdr::decide` (the display) |
| Hardware or software H.264 | while decoding | the hardware decoder failing (software gives RGB, which AI upscaling skips) |
| AI upscale | each frame | the setting, `decode_path` (8-bit frames of a size the scaler takes) |
| Picture adjustment | each frame | the frame's light (SDR only; `Plan::adjust`) |
| Window upscale | each frame | the setting, the window size, and the frame's light (`Mode::takes`) |

A new branch (another codec, another output format) goes in `decode_path` / `video::plan` first, so the
decoders and the settings follow it.

### Contracts between stages

What each edge of the graph carries. A stage reads only this from the stage before it, never which
implementation made it.

| Edge | Carries | Defined in |
|---|---|---|
| stream → decoder | Annex-B access units in order, with the console's frame index and when they were queued | `video::spawn_decoder` |
| decoder → AI upscale | a `hw::NativeBuf`: 8-bit video-range 4:2:0 of a size `SuperResolution::takes` | `video/super_res.rs` |
| decoder → window | `psconnector::Frame`: size, `PixelFormat` (`Rgb8`, `Bgra8`, `BgraHdr8`, `Nv12`, `Hdr10`), the pixels or the decoder's own buffer (`native_buffer`) | `video/frame.rs` |
| frame supply → picture pass | the frame bound as a storage buffer or as two texture planes, with picture.wgsl's format code | `gpu/supply.rs` |
| picture pass → upscale, present | the frame texture, at the stream's size, in one `Light`: `Sdr` (8-bit sRGB) or `Hdr` (16-bit float linear light, 1.0 = SDR white) | `video/light.rs` |
| upscale → present | a result texture in the same light, at the size the method chose; present scales it to the window | `video/upscale` |
| present → display | the window's surface; HDR fitted under the display's headroom | `gpu/present.rs`, `platform::display` |

### Interfaces and implementations

| Stage | Interface | Implementations |
|---|---|---|
| Decoder | `hw::H264`, `hw::H265` (traits; `hw::Picture` for the decoded buffer), picked in `video/hw/mod.rs` | VideoToolbox (`hw/macos`: H.264, H.265, HDR10); none (`hw/none.rs`); software H.264 (openh264, `video/h264.rs`) when hardware is missing or fails; later Media Foundation / D3D11 |
| AI upscale | `hw::SuperResolution` | VideoToolbox super resolution (macOS 26: 720p SDR, H.264 or H.265, to 1080p, about 2.5 ms); none elsewhere |
| Frame supply | `platform::video_surface::NativeFrames` (None: copy) | Metal zero-copy over IOSurfaces; copy into a buffer; later D3D11 shared textures |
| Picture pass | one shader for every format (picture.wgsl) | any format to the frame texture; the adjustment on SDR only |
| Upscale | `upscale::Method` (trait), a `Mode` for each, `Mode::takes(Light)` | FSR 1 (SDR); MetalFX spatial through `platform::gpu_upscale` (SDR, and HDR10 in its HDR mode: 1080p to 5K 2.9 ms) |
| Present | present.wgsl | into the window, HDR fitted under the display's headroom |
| Display control | `platform::display` | macOS: EDR headroom, one more drawable in full screen, `presentedTime`; others: not available |

`video/gpu/mod.rs` only connects the stages. Each choice is made once, where its stage is set up: HDR
output from the display (`video::hdr::decide`, before the window), zero-copy when the platform gives native
frames (`FrameSupply::new`), the upscaler from the setting.

## Controllers

Code: `psconnector-view/src/input`. Rules: [input playbook](../playbooks/input.md).

| Part | Interface | Implementations |
|---|---|---|
| Driver | `ControllerDriver`: started once with a `DriverContext` (the current connection, the pad name shown in the window, the recorder); sends its pads' input to the PS5 and returns where the console's output for them goes (`PadOutput`) | `drivers/generic` (gilrs: buttons and sticks of any pad), `drivers/dualsense` (touchpad, motion, haptics, trigger effects); later `drivers/dualsense_edge`, `drivers/xbox_elite`, `drivers/keyboard` |
| Output | `PadOutput`: feedback, haptics, reset, and the pad's own settings as a list (`Setting`) the window shows without knowing them | one per driver that plays output; `AllOutputs` when there are several; `NoPad` |
| Registry | the list of drivers, started in order | `registry.rs` |
| Mapping | back buttons and paddles to PS5 buttons, separate from drivers | later `mapping.rs` |

Drivers add to each other: `generic` drives buttons and sticks for every pad, and a driver for one kind of
pad adds what only it has. Each driver finds its own devices (by vendor and product id).

## Window

Code: `psconnector-view/src/ui`. Rules: [UI playbook](../playbooks/ui.md).

| Part | Interface | Implementations |
|---|---|---|
| Screens | the start screen until connected, then the viewer (`app.rs` switches) | `setup.rs`, `viewer/` |
| Settings | one panel for choices kept between runs, the same on both screens; sections by purpose (Stream, Display, Controller); it offers what `video::plan` says a stream uses | `settings.rs` |
| Picture | the live adjustment panel beside the video | `viewer/picture_panel.rs` |
| Look | tokens and components from `design/tokens.json` | `theme.rs` |

## Console protocol

Code: `psconnector/src` (`net/`, `stream/`, `crypto/`, `account/`). Rules:
[protocol playbook](../playbooks/protocol.md).

| Part | Port | Owns |
|---|---|---|
| Discovery and wake-up | DDP, UDP 9302 | the console's status, waking it (`net::ddp`) |
| Registration and sign-in | HTTPS (PSN), the console | the RP-Registkey and RP-Key, kept as private files (`account/`) |
| Session setup | TCP 9295 | `sess/init` (nonce), `sess/ctrl` (auth), then the control channel: session id, heartbeats, standby (`net/session.rs`) |
| Stream | UDP 9296, Takion | video, audio, haptics and pad feedback in; buttons, sticks, touch and motion out (`stream/`); one task writes the socket |
| Encryption | | the session cipher from the nonce and RP-Key (`crypto/`) |

The library's whole surface is `Client` (connect, input, frames, audio, feedback, close) and `Options`; the
app never touches the protocol below it.

## Sound and haptics

| Part | Interface | Implementations |
|---|---|---|
| Sound output | PCM in, played out (`sound.rs`) | cpal (on every system) |
| Haptics | the PS5's haptic stream, played on the pad (`PadOutput::haptics`) | DualSense (USB and Bluetooth), rumble from haptics for pads without |

## Other purposes

| Purpose | Interface | Implementations |
|---|---|---|
| Text recognition (macros, MCP) | lines of text in an image (`platform::text`) | macOS Vision; later Windows OCR |
| Sign-in window | PSN sign-in in a web view (`platform::web_login`) | WebKit (macOS), WebView2 (Windows) |
| Processes and signals | quit signals, macro processes, stop a macro (`platform::process`) | Unix (signals, `/bin/sh`), Windows (Ctrl+C, `cmd`, kill) |
| Files | trash, private files (keys) (`platform::files`) | macOS Trash, Unix permissions; plain delete elsewhere |
| Desktop | open a URL, UI font (`platform::desktop`) | per OS |
| Command port | commands from the MCP server and scripts (`psconnector-protocol`) | `commands.rs` in the app |

## Platform code

Rules: [platform playbook](../playbooks/platform.md).

```text
psconnector-view/src/platform/
  mod.rs        the OS-facing interface (process, files, desktop, hid, display, video_surface, gpu_upscale,
                text, web_login) and the one place that picks an implementation
  macos/        display.rs (EDR), drawables.rs, present_time.rs, metal.rs, metalfx.rs, vision.rs, web_login.rs
  windows/      shell, signals, font, browser, sign-in window
  other.rs      other systems (Linux and other Unixes)
  unix.rs       shared by macOS and other Unixes: signals, sh, stopping a macro
  fallback.rs   what a system without a feature answers ("not available"), shared
  web_view.rs   the sign-in window (tao + wry) for systems with a web view

psconnector/src/platform.rs   file permissions
psconnector/src/video/hw/
  mod.rs        the hardware decoding traits (Picture, H264, H265, SuperResolution) and the one place that
                picks an implementation
  macos/        vt.rs, hdr10.rs, super_resolution.rs (VideoToolbox)
  none.rs       no hardware decoder: types with no values
```
