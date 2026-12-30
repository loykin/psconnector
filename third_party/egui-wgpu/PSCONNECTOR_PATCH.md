# egui-wgpu 0.37.0 (patched)

Copy of [egui-wgpu 0.37.0](https://crates.io/crates/egui-wgpu) (MIT OR Apache-2.0, https://github.com/emilk/egui),
used through `[patch.crates-io]` in the workspace manifest.

Changes:

- `SurfaceConfig::hdr`: when set, the window's surface is `Rgba16Float` in wgpu's `ExtendedSrgb` color space
  (on macOS a CAMetalLayer with extended dynamic range). Upstream always picks an 8-bit format, so values
  above SDR white could not reach an HDR display. egui's own drawing is unchanged: it writes sRGB-encoded
  values, which mean the same thing in extended sRGB. psconnector-view sets it when HDR output is on and
  draws HDR video above 1.0. Touched: `SurfaceConfig` and `RenderState::create` in `src/lib.rs`,
  `Painter::configure_surface` in `src/winit.rs`.
- Window screenshots (`src/capture.rs`) work with that surface: rows are sized by the format's bytes per pixel
  (upstream assumed 4, which wgpu rejected for `Rgba16Float`), and half floats are read back as 8-bit,
  clipping values above SDR white.
- Where the system's `Rgba16Float` surface takes only linear values (Windows: scRGB, 1.0 = 80 nits), egui draws
  into a texture as it would into the extended sRGB surface, and a last pass writes it to the surface as light,
  with SDR white as bright as the display's setting has it. The painter asks the display once a second;
  `display_headroom()` gives how far above SDR white it shows. In `src/scrgb.rs`, `src/scrgb.wgsl` and
  `hdr_color_space` and `paint_and_update_textures` in `src/winit.rs`. Its test runs with
  `cargo test --features winit scrgb` in this folder (which leaves a `target` and a `Cargo.lock` to delete).
