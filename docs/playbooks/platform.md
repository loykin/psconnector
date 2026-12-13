# Platform code

> Read this when: adding an operating system, a system feature, or code that differs between systems.
> Parent: [components § Platform code](../architecture/components.md#platform-code)

## Where it goes

- **Do** put everything that differs between systems in `psconnector-view/src/platform/` or, for hardware
  video decoding, `psconnector/src/video/hw/`. `cfg(target_os)`, `cfg(unix)`, `cfg(windows)` and `cfg!(...)`
  appear nowhere else (tests excepted); `scripts/check-platform.sh` fails the build otherwise.
- **Do** expose a feature as a module of `platform/mod.rs` (`process`, `files`, `desktop`, `hid`,
  `display`, `video_surface`, `gpu_upscale`, `text`, `web_login`, `guide_view`) that the rest of the app
  calls; each
  system's module (`macos/`, `windows/`, `other.rs`) implements the same items.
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
- **Do** give the output `decode_path` asks for (`Decoded`): 8-bit video-range 4:2:0, BGRA with HDR mapped to
  SDR, or 10-bit 4:2:0 as sent.
- **Do** give the window a way to draw the decoder's buffers without a copy (`platform::video_surface`) where
  the system has one; without it, frames are copied, which works everywhere.

## Checking

- **Do** build the other systems' paths before pushing. Without their toolchains here, point the selectors
  in `video/hw/mod.rs` and `platform/mod.rs` at `none.rs` and the fallback (`cfg(any())` / `cfg(not(any()))`)
  for one `cargo clippy -p psconnector -p psconnector-view --all-targets -- -D warnings` and put them back;
  CI builds Windows with `-D warnings` ([workflow](workflow.md#done-means-checked)).
- **Do** mark a contract item that only some systems use (a `DecodeError` only hardware decoders make,
  `Commands::separate` for a system upscaler) `#[allow(dead_code)]` with a comment saying so, rather than
  a platform check.
