# Platform code

> Read this when: adding an operating system, a system feature, or code that differs between systems.
> Parent: [components § Platform code](../architecture/components.md#platform-code)

## Where it goes

- **Do** put everything that differs between systems in `psconnector-view/src/platform/` or, for hardware
  video decoding, `psconnector/src/video/hw/`. `cfg(target_os)`, `cfg(unix)`, `cfg(windows)` and `cfg!(...)`
  appear nowhere else (tests excepted); `scripts/check-platform.sh` fails the build otherwise.
- **Do** expose a feature as a module of `platform/mod.rs` (`process`, `files`, `desktop`, `hid`,
  `network`, `display`, `video_surface`, `gpu_upscale`, `text`, `web_login`, `guide_view`) that the rest of the app
  calls; each
  system's module (`macos/`, `windows/`, `other.rs`) implements the same items.
- **Do** solve a feature once, in shared code: first look for a way that is the same on every system (egui, wgpu,
  wry, winit or plain Rust). What is left for the systems is as small as it can be, and rules (which address gets
  which page) stay shared.
- **Do** shape the interface as the feature or a fact, not as one system's way of doing it: `display::prepare`,
  not "install drawables"; `network::PERMISSION` with its advice and page, not "macOS may be blocking" in a
  screen. Error numbers, settings pages and names of system parts belong to the system's module.
- **Do** write a feature for macOS and Windows in the same change. Give it a line in `platform/features.rs`, where
  every system answers: yes, not needed (why), or missing (what happens instead).
  [Systems](../reference/systems.md) is written from that list, a test keeps the two the same, and the app
  logs what is missing at the start. Say it before starting when a system will be left out.
- **Do** answer "not available" where a system has no way (`fallback.rs`), so callers ask instead of
  checking which system they are on. An optional capability says that it cannot (`presentedTime` where the
  system does not report it).

## Hardware video decoding

- **Do** register what the system has in a module of its own under `video/hw/`, picked at the end of
  `video/hw/mod.rs`: `DECODERS` (its `decode::Decoder`s, tried before software), `STAGES` (stages after
  decoding, such as AI upscaling) and `NativeBuf` (`Picture`: a decoded picture in the decoder's memory). The
  decode thread, `decode_path`, the settings and the window then use them without change.
- **Do** register the system's own window upscaler in `platform::gpu_upscale::UPSCALERS`; a system without one
  registers none (`fallback.rs`).
- **Do** give the output `decode_path` asks for (`Decoded`): 8-bit video-range 4:2:0, 10-bit 4:2:0 as sent, or
  HDR for an SDR window: mapped by the system (`BgraHdr8`), or as sent for the window to map (`Hdr10ToSdr`).
- **Do** give the window a way to draw the decoder's buffers without a copy (`platform::video_surface`) where
  the system has one; without it, frames are copied, which works everywhere.

- **Do** say which GPU interface the window must use for that where it matters (`video_surface::BACKEND`):
  Windows' decoder textures are opened with Direct3D 12, and wgpu would pick Vulkan.
- **Do** keep the frame until the GPU has read it, and write to a decoder's texture again only when no frame
  holds it (`Pictures::copy`, `SharedFrames::textures`).
- **Do** let a decoder's `takes` say no when this computer cannot do it, not only this system: H.265 on Windows
  needs a GPU that decodes it and an extension from the Microsoft Store (`works` in
  `hw/windows/decoders.rs`). The settings and the connection offer what `takes` accepts.
- **Do** tell Media Foundation's H.265 decoder that the stream is 10-bit (`MF_MT_VIDEO_PROFILE`); it offers only
  8-bit pictures otherwise.
- **Do** look up Media Foundation's functions at run time (`hw/windows/mf.rs`): Windows N does not have them, and
  a program linked to a missing library does not start.

## Checking

- **Do** run `scripts/check-windows.sh` before committing: it checks all the code for Windows on this computer,
  `platform/windows` and its tests included ([workflow](workflow.md#done-means-checked)). It runs nothing.
- **Do** give Windows code a test that CI can run there, with the real system part where it can be had
  (`each_page_is_asked_for_as_its_browser` opens a WebView2). CI has no PS5, controller or display to look at.
- **Do** mark a contract item that only some systems use (a `DecodeError` only hardware decoders make,
  `Commands::separate` for a system upscaler) `#[allow(dead_code)]` with a comment saying so, rather than
  a platform check.
