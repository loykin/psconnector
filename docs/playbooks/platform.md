# Platform code

> Read this when: adding an operating system, a system feature, or code that differs between systems.
> Parent: [components § Platform code](../architecture/components.md#platform-code)

## Where it goes

- **Do** put everything that differs between systems in `psconnector-view/src/platform/` or, for hardware
  video decoding, `psconnector/src/video/hw/`. `cfg(target_os)`, `cfg(unix)`, `cfg(windows)` and `cfg!(...)`
  appear nowhere else (tests excepted); `scripts/check-platform.sh` fails the build otherwise.
- **Do** expose a feature as a module of `platform/mod.rs` (`process`, `files`, `desktop`, `hid`,
  `display`, `video_surface`, `gpu_upscale`, `text`, `web_login`) that the rest of the app calls; each
  system's module (`macos/`, `windows/`, `other.rs`) implements the same items.
- **Do** answer "not available" where a system has no way (`fallback.rs`), so callers ask instead of
  checking which system they are on. An optional capability says that it cannot (`presentedTime` where the
  system does not report it).

## Hardware video decoding

- **Do** implement the traits in `video/hw/mod.rs` (`Picture`, `H264`, `H265`, `SuperResolution`) in a module
  of the new system's own, and pick it at the end of that file. The decoder threads, AI upscaling and the
  window then use it without change.
- **Do** give the output `decode_path` asks for (`Decoded`): 8-bit video-range 4:2:0, BGRA with HDR mapped to
  SDR, or 10-bit 4:2:0 as sent.
- **Do** give the window a way to draw the decoder's buffers without a copy (`platform::video_surface`) where
  the system has one; without it, frames are copied, which works everywhere.

## Checking

- **Do** build the other systems' paths before pushing. Without their toolchains here, point the selector
  in `video/hw/mod.rs` at `none.rs` for one `cargo check -p psconnector` and put it back; CI builds Windows
  with `-D warnings` ([workflow](workflow.md#done-means-checked)).
