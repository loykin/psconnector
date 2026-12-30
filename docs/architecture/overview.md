# Overview: principles, rules, layers

> Read this when: deciding where a change belongs, or adding an interface.
> Parent: [architecture/README.md](README.md)

PsConnector is built from **purposes** (what a part is for), each one an interface, with **implementations**
plugged in behind it. Implementations vary along two axes:

- **Device or technique**: DualSense, DualSense Edge, Xbox Elite, any gamepad; VideoToolbox or software
  decoding; FSR or MetalFX upscaling; HDR or SDR output.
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
4. **Stages do not know each other's implementations.** A stage gets what the stage before it hands on, in
   the form its contract names ([components § Contracts](components.md#contracts-between-stages)), whether it
   came from a zero-copy decoder buffer or a copy.
5. **An interface is a trait the compiler checks, and implementations are registered.** Each
   implementation implements it (`ControllerDriver`, `PadOutput`, `decode::Decoder`, `stage::FrameStage`,
   `upscale::Method`, `hw::Picture`) and is an entry in a list (the driver registry, `hw::DECODERS`,
   `hw::STAGES`, `platform::gpu_upscale::UPSCALERS`). A system with nothing to add registers nothing; code
   that uses the stage reads the list, never a name.
6. **The path is decided in one place.** Which branch a stream takes is answered by
   `psconnector::decode_path` and `video::plan`, not by conditions in a stage or the UI
   ([video playbook](../playbooks/video.md)).
7. **Adding a device or a platform is adding a directory** (and one line in the place that picks it).
8. **Measurement is part of the interface.** Timing that only some platforms can give (when a frame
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

## Direction and steps

Where the structure is going, in order. Each step keeps behaviour as it is unless it says otherwise, is
checked on macOS (build, tests, clippy, a real session) and on Windows through CI, and is its own commit.
The commit that finishes a step marks it done here; a [structure review](../playbooks/workflow.md#structure-review)
revises the steps after it.

Done:

1. Controllers: `ControllerDriver` and the registry; the DualSense and gilrs code become drivers.
2. `platform/`: signals, processes, files, desktop and HID quirks; the CI check for rule 1.
3. Rendering: `video/hw` in the library; the renderer's stages in the app; Metal, EDR and drawables
   into `platform/macos`.
4. Text recognition and the sign-in window.
5. `main` only composes: outputs, quit handling and the end of the program out of `app.rs`.
6. The stream path in code (`decode_path`, `video::plan`) and the stage contracts as types
   (`video::light::Light`, [ADR 0002](../decisions/0002-stage-contracts-in-types.md)).
7. Video stages as registered entries and one runtime for the decode thread
   ([ADR 0003](../decisions/0003-registered-stages-and-one-decode-runtime.md)).
8. Decode thread priority: QoS class user-interactive on macOS, asked by the runtime through
   `hw::decode_thread_started()`. Measured on a real session: no difference on an idle Mac; with every
   core busy, decoding 25-30% faster per frame and the decode queue empty instead of up to 33 ms behind
   with skipped frames. `PSCONNECTOR_DECODE_QOS=0` turns it off.
9. Hardware decoding on Windows: Media Foundation's H.264 and H.265 decoders on a D3D11 device
   (`video/hw/windows`), the pictures in textures the window opens on D3D12
   (`platform/windows/shared_frames.rs`).
10. HDR on Windows: 10-bit H.265 through the same decoder, and a window in linear 16-bit float
    (`third_party/egui-wgpu`, `scrgb.rs`). Not tried yet on a display with HDR turned on.

Next:

11. New drivers (DualSense Edge back buttons, Xbox Elite) and a mapping module, each tried on the device.
12. Sound and haptics behind the same kind of runtime as video, if a second implementation of either
    appears.
