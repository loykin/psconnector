# Video stages

> Read this when: adding a codec, a decoder output, an upscaler or another stage branch, or a setting that
> depends on the stream.
> Parent: [components § Video pipeline](../architecture/components.md#video-pipeline)

## The path is decided in one place

- **Do** decide a new branch in `psconnector::decode_path` (`psconnector/src/video/path.rs`) when it is about
  decoding, or in `video::plan` (`psconnector-view/src/video/plan.rs`) when it is about the window's stages,
  first; then make the decoder or stage take it from there. The settings follow by themselves.
- **Don't** write a stream condition (`quality == 720p`, `codec != HDR`) in a decoder, a stage or the UI.
  Ask the plan. A stage may still branch on the frame it is given (its format), which is what the plan
  predicted.
- **Do** ask the system for limits it owns (the AI scaler's supported sizes: `super_res::takes`) instead of
  copying them; cache the answer when it is asked per frame.
- **Do** add a test next to `decode_path` or `plan` for the new branch (`path.rs`, `ui/settings.rs` tests).

## Implementations

- **Do** add a stage implementation behind its interface and pick it where the stage is set up: the `hw`
  traits for a hardware decoder or AI upscaler ([platform playbook](platform.md#hardware-video-decoding)),
  `upscale::Method` with a `Mode` for a window upscaler, `platform::gpu_upscale` for a system scaler.
- **Do** read and write what the stage's edge carries ([contracts](../architecture/components.md#contracts-between-stages)),
  nothing more. After the picture pass that is the frame texture's `Light`: a stage tells SDR from HDR10 by
  `Light::of(texture)`, and an upscaler says which light it takes in `Mode::takes`. A new kind of frame (a
  new `PixelFormat` or `Light`) changes the contract first, in components.md and the type together.
- **Don't** mix raw platform encoding with wgpu's in one encoder: use `Commands::separate`
  (`video/commands.rs`).
- **Do** keep platform code in `platform/` and `video/hw/` (`scripts/check-platform.sh`).
- **Do** measure a new stage (GPU or CPU time per frame) with an ignored test like `upscale_gpu_time`, and
  put the number in the setting's caption if users choose it.
