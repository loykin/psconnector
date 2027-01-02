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
                 └ H.265 HDR ─┬─ SDR window: HDR mapped to SDR ─────────────┤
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
| Which decoder | when the decode thread starts, and while decoding | the first registered decoder for the codec and output; the next one when it cannot decode the stream (`video/runtime.rs`; software H.264 gives RGB, which AI upscaling skips) |
| AI upscale | each frame | the setting, `decode_path` (8-bit frames of a size the scaler takes) |
| Picture adjustment | each frame | the frame's light (SDR only; `Plan::adjust`) |
| Window upscale | each frame | the setting as the stream's plan allows it (`Plan::upscaler`, from `Mode::takes`), and the window size |

A new branch (another codec, another output format) goes in `decode_path` / `video::plan` first, so the
decoders and the settings follow it.

### Contracts between stages

What each edge of the graph carries. A stage reads only this from the stage before it, never which
implementation made it.

| Edge | Carries | Defined in |
|---|---|---|
| stream → decoder | `AccessUnit` (Annex-B, the console's frame index, when it was queued), every one in order (`UnitTx`) | `video/decode.rs` |
| decoder → stream | `KeyRequest`: the picture is damaged from a frame on (or no picture yet), or the decoder needs a key frame; the stream task sends a corrupt-frame report or an IDR request | `video/decode.rs` |
| decoder → stages after it → window | `psconnector::Frame`: size, `PixelFormat` (`Rgb8`, `Bgra8`, `BgraHdr8`, `Nv12`, `Hdr10`, `Hdr10ToSdr`), the pixels or the decoder's own buffer (`hw::NativeBuf`, `native_buffer`); on the decode thread, then the latest one only (`FrameTx`) | `video/frame.rs`, `video/runtime.rs` |
| frame supply → picture pass | the frame bound as a storage buffer or as two texture planes, with picture.wgsl's format code | `gpu/supply.rs` |
| picture pass → upscale, present | the frame texture, at the stream's size, in one `Light`: `Sdr` (8-bit sRGB) or `Hdr` (16-bit float linear light, 1.0 = SDR white) | `video/light.rs` |
| upscale → present | a result texture in the same light, at the size the method chose; present scales it to the window | `video/upscale` |
| present → display | the window's surface; HDR fitted under the display's headroom | `gpu/present.rs`, `platform::display` |

### Interfaces and implementations

| Stage | Interface | Implementations |
|---|---|---|
| Decoder | `decode::Decoder`, registered as a `DecoderEntry` (`hw::DECODERS`, then the software ones) | VideoToolbox H.264 and H.265 with HDR10 (`hw/macos/decoders.rs`); openh264 (`video/software.rs`); Media Foundation H.264 and H.265 with HDR10 on a D3D11 device (`hw/windows/decoders.rs`: pictures in shared textures) |
| After decoding | `stage::FrameStage`, registered as a `StageEntry` (`hw::STAGES`), switched by `VideoControls` | AI upscaling: VideoToolbox super resolution (`hw/macos/ai.rs`; macOS 26: 720p SDR, H.264 or H.265, to 1080p, about 2.5 ms); none elsewhere |
| Frame supply | `platform::video_surface::NativeFrames` (None: copy) | Metal zero-copy over IOSurfaces; the decoder's D3D11 textures opened on D3D12 (`platform/windows/shared_frames.rs`); copy into a buffer |
| Picture pass | one shader for every format (picture.wgsl) | any format to the frame texture; HDR10 mapped to SDR for an SDR window; the adjustment on SDR only |
| Upscale | `upscale::Method`, registered as an `upscale::Entry` (FSR in `video/upscale`, the system's in `platform::gpu_upscale::UPSCALERS`); a `Mode` is one entry or `OFF` | FSR 1 (SDR); MetalFX spatial (`platform/macos/metalfx.rs`: SDR, and HDR10 in its HDR mode: 1080p to 5K 2.8 ms) |
| Present | present.wgsl | into the window, HDR fitted under the display's headroom; on Windows a last pass turns the whole window into linear light (`third_party/egui-wgpu`, `scrgb.rs`) |
| Display control | `platform::display` | macOS: EDR headroom, one more drawable in full screen, `presentedTime`; Windows: the headroom (`platform/windows/display.rs`); others: not available |

`video/gpu/mod.rs` only connects the window's stages: each gets the frame's `Commands` (device, queue, the
commands recorded so far) and the typed output of the stage before it. Each choice is made once, where its
stage is set up: HDR output from the display (`video::hdr::decide`, before the window), zero-copy when the
platform gives native frames (`FrameSupply::new`), the upscaler from the setting and the stream's plan.

### Registration

What a stage can be is a list, not a match: decoders (`decode::decoders`), stages after decoding
(`stage::stages`) and window upscalers (`upscale::Mode::registered`). Each list is the common entries plus what
the system registers in one place (`video/hw/mod.rs` for decoding, `platform::gpu_upscale` for upscaling).
An entry carries its name, whether it can run here, what it takes (codec and output, light) and how it is
made; the decode thread, `decode_path`, `video::plan` and the settings panel read those, so a new entry
needs no change anywhere else. Entries are fixed when the program is built (no plugins loaded at run time),
and a stage is picked once per stream or setting, not per frame, so calling it through `dyn` costs nothing
next to its work.

### Threads

Stages do not start threads; the runtime that runs them does, and the edges between threads are fixed:

| Thread | Runs | In | Out |
|---|---|---|---|
| stream task (tokio) | packets, decryption, FEC, unit assembly | the socket | every access unit, in order (a queue: later pictures refer to earlier ones) |
| decode thread (`psconnector-video`, `video/runtime.rs`) | the decoder, then the stages after it, one after another with no channel between them | the queue | the latest frame only (a watch channel: a window that falls behind skips frames instead of showing them late); key frame requests back to the stream task |
| window (egui's render callback) | frame supply, picture pass, upscale, present | the latest frame | the display |

The decode thread decides what to do when decoding fails (report the first damaged frame, so the console
codes from pictures before it; reset a stuck decoder; move to the next registered decoder) and keeps the
timing for the log, the same for every decoder. It calls
`hw::decode_thread_started()` once before the first unit, so the system can set the thread's priority: on
macOS QoS class user-interactive (`hw/macos/thread.rs`; `PSCONNECTOR_DECODE_QOS=0` keeps the default
class), elsewhere nothing. A new stage joins a thread that already runs; one more thread boundary is one
more wake-up and queue on every frame.

## Controllers

Code: `psconnector-view/src/input`. Rules: [input playbook](../playbooks/input.md).

| Part | Interface | Implementations |
|---|---|---|
| Driver | `ControllerDriver`: started once with a `DriverContext` (the current connection, `Pads`, the recorder); reports its pads' input as `Change`s to `Pads` and returns where the console's output for them goes (`PadOutput`) | `drivers/generic` (any pad, through SDL), `drivers/dualsense` (all of a DualSense: buttons, touchpad, motion, haptics, trigger effects, battery), `drivers/switch2` (the Switch 2 Pro on a cable, which SDL 3.4 cannot open on macOS; `generic` hands it over); later `drivers/dualsense_edge`, `drivers/keyboard` |
| Output | `PadOutput`: feedback, haptics, reset, the pad's battery, and the pad's own settings as a list (`Setting`) the window shows without knowing them | one per driver that plays output; `AllOutputs` when there are several; `NoPad` |
| Registry | the list of drivers, started in order | `registry.rs` |
| Shared input | `Change`: a button, how far a trigger is pulled, a stick, the same for every pad; a button without a place on a PS5 controller keeps the system's name (`Control::Other`) | made by every driver |
| Mapping | `Pads`: applies the player's choice of buttons (kept per pad name, `controller_buttons` in the settings) and sends the result to the PS5 and the recorder; finds the button pressed next for the Settings panel; knows which pads there are, and which one the player chose to play with (`controller`) | `pads.rs` |
| Names | `Labels`: what is printed on a pad's buttons, by its `Kind`, which the driver says (SDL knows it for the pads it reads) | `labels.rs` |
| USB commands | `platform::usb_pad`: sends a pad commands on a USB interface beside its HID one | macOS (IOUSBHost); none elsewhere |

Each pad is read by one driver: `generic`, unless the pad has one of its own, which finds its devices by vendor and
product id. SDL is built from source into the program (`sdl3-sys`), without its parts for windows, sound and the like.

## Window

Code: `psconnector-view/src/ui`. Rules: [UI playbook](../playbooks/ui.md).

| Part | Interface | Implementations |
|---|---|---|
| Screens | the start screen until connected, then the viewer (`app.rs` switches) | `setup.rs`, `viewer/` |
| Settings | one panel for choices kept between runs, the same on both screens; sections by purpose (Stream, Display, Controller, Guide, Folders); it offers what `video::plan` says a stream uses | `settings.rs` |
| Picture | the live adjustment, the settings panel's first section while streaming | `viewer/picture_panel.rs` |
| Guide | the guide panel on the left of the video, open on its own beside the settings: the game (one click on a recent one) and the place, a small browser with a start page (bookmarks, recently read pages), and a searchable notebook with a list, reader and Markdown editor (`viewer/guide_panel/notebook.rs`; ADRs [0004](../decisions/0004-guide-panel.md) and [0005](../decisions/0005-notebook.md)) | `viewer/guide_panel.rs` |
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
| Processes and signals | quit signals, macro processes, stop a macro, where the output goes (`platform::process`) | Unix (signals, `/bin/sh`), Windows (Ctrl+C, `cmd`, kill, the terminal or a log file) |
| Scripts in Pocketbox | a macro's Python script in a guest with its own files only; the one list of commands it may use (`macros/script.rs`, `passes`) and of what can be installed (`macros/parts.rs`, `PARTS`); [ADR 0007](../decisions/0007-macros-by-ai.md) | `--script FOLDER`, a child process of the app like a replay, with `ai-chat` |
| A macro's options | what the player chooses before a run, from `"options"` in `macro.json`: kinds, limits and values (`macros/options.rs`, `Opt`) | their button in the bar, which is there only with such a macro (`viewer/bar.rs`, `option_rows`), the values an AI gives, the card, and the macro, which gets them all in `PSCONNECTOR_OPTIONS` (`ps.option`) |
| Macros by an AI | what AI Chat may save, read and give back, and whose macros it may change (`macros/keep.rs`, `made_by_ai`) | `Kept`, over the macros folder; what was there before is kept with the chat (`guide/shelf.rs`). Programs on the command port come to the same `Kept` through `Desk` (`macros/port.rs`), without a card or Undo |
| The player's yes to an AI | what a card asks and its answer (`agent/card.rs`, `Card`); while it waits it is with the game's chat (`Shelf::put_card`) | `macro_run` and `macro_delete` in `agent/writer.rs` wait for it, the panel answers (`guide_panel/chat.rs`). The runner starts it (`Runner::start_approved`) |
| Files | trash, private files (keys) (`platform::files`) | Trash (macOS), Recycle Bin (Windows), plain delete elsewhere; Unix permissions |
| Desktop | open a URL, UI font (`platform::desktop`) | per OS |
| One instance | a second start brings the first window to the front and ends, or waits while the first is closing; the lock is on `app.lock` in the settings folder and goes with the process | `instance.rs` in the app |
| Recordings for AI Chat | the screen and the presses together, kept per game (`macros/watch.rs`, `Watches`), and a script tried against one (`macros/tryout.rs`) | `macro_watch` and `macro_test` in `agent/writer.rs`; the presses come from `Recorder` (`macros/record.rs`), which hears the player's pad and the AI's |
| AIs | what the panel knows of any AI: opening, models, asking, kinds of failure and, where it has them, accounts and installing (`agent/ai.rs`, trait `Ai`) | `Cli` (`agent/cli.rs`), an AI that is a program in a guest |
| AI programs | what differs between those programs: commands, hosts, output, errors, models, downloads (`agent/cli.rs`, trait `Program`) | `Codex`, `Claude`, a folder each in `agent/providers/` |
| Command port | commands from the MCP server and scripts (`psconnector-protocol`) | `commands.rs` in the app |
| Guide | what is known about the game and the place, per-game profiles, one store per game (`games/<id>.json` in the settings folder: names, the newest 5 pages read, play history, bookmarks; documents in `games/<id>/notes/*.md`, draft and pins in `games/<id>/notes/.notebook.json`; with `ai-chat`, documents, draft, pins and the chat of a game together on the notes disk, `guide/shelf.rs`), searches (`guide/`, [ADR 0004](../decisions/0004-guide-panel.md)) | `Profiles`, `Context` (the game is the player's or a preset's; an AI only suggests it; the place may come from an AI), `Memory`, `Notes` |
| Presses beside the window | a mouse press the window gets no event for: title bar, menu bar, another app (`platform::outside_press`); open menus close on it | macOS (event monitors), Windows (a mouse hook; another app takes the focus); none elsewhere |
| Typing | the system's input method stays connected to the window while one of its text fields has the keyboard (`platform::text_input`) | macOS (`NSTextInputContext`); elsewhere winit does it |
| Guide page | a system web view inside the main window, placed over the Guide tab (`platform::guide_view`). With `ai-chat`, Ask AI requests a bounded text excerpt from that page for review. Send or Enter passes the question and reviewed text to a worker running the chosen AI in Pocketbox. The conversation is the game's, kept with its notes: each AI resumes its own session and is told what another answered since. The embedded MCP server can read one fresh decoded frame on request, and list, read, create and change the game's notes. While the player lets it, it also plays the controller (`agent::controller`), until they touch their own. The guest has no access to the viewer command port. Notes, chat and both MCP servers use one store in memory (`Shelf`), written to the notes disk behind them and at the latest when the program ends. | WKWebView (macOS), WebView2 (Windows); elsewhere pages open in the default browser |

## Platform code

Rules: [platform playbook](../playbooks/platform.md).

```text
psconnector-view/src/platform/
  mod.rs        the OS-facing interface (process, files, desktop, network, hid, display, video_surface, gpu_upscale,
                text, text_input, web_login, guide_view) and the one place that picks an implementation
  macos/        display.rs (EDR), drawables.rs, present_time.rs, metal.rs, metalfx.rs, vision.rs, web_login.rs,
                guide_page.rs, text_input.rs (Korean and other input methods)
  windows/      shell, signals, output, font, browser, sign-in window, guide page, Recycle Bin
  features.rs   what each system has, needs not or lacks (docs/reference/systems.md is written from it)
  other.rs      other systems (Linux and other Unixes)
  unix.rs       shared by macOS and other Unixes: signals, sh, stopping a macro
  fallback.rs   what a system without a feature answers ("not available"), shared
  web_view.rs   the sign-in window (tao + wry) and the guide page (a wry child view) for systems with a
                web view
  guide_page.js runs in every guide page: drops a double click's second press where the page moved its
                search box away

psconnector/src/platform.rs   file permissions
psconnector/src/video/hw/
  mod.rs        what a system registers for decoding (DECODERS, STAGES, NativeBuf: Picture) and the one
                place that picks it
  macos/        decoders.rs, ai.rs (registered); vt.rs, super_resolution.rs (VideoToolbox)
  windows/      decoders.rs (registered); transform.rs (one decoder on the GPU), picture.rs (its pictures
                in shared textures: NativeBuf), gpu.rs (its D3D11 device), mf.rs (Media Foundation's functions, looked
                up at run time)
  none.rs       nothing registered; NativeBuf has no values
```
