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
- **Do** ask the system for limits it owns (the AI scaler's supported sizes: the stage entry's `takes`,
  through `stage::takes`, which caches it) instead of copying them.
- **Do** add a test next to `decode_path` or `plan` for the new branch (`path.rs`, `ui/settings.rs` tests).

## Implementations

- **Do** add an implementation as an entry in its list, not as a branch in the code that uses it
  ([components § Registration](../architecture/components.md#registration)):
  - a decoder: a `decode::Decoder` and a `DecoderEntry`, in `video/software.rs` if every system has it or in
    the system's `hw` module ([platform playbook](platform.md#hardware-video-decoding));
  - a stage after decoding: a `stage::FrameStage` and a `StageEntry` in `hw::STAGES`, with its switch in
    `VideoControls`;
  - a window upscaler: an `upscale::Method` and an `upscale::Entry`, in `video/upscale` if it is wgpu only,
    or in `platform::gpu_upscale::UPSCALERS` if it is the system's.
- **Don't** start a thread or a channel in a stage. A decoder and the stages after it run on the decode
  thread, one after another; the window's stages run in the render callback. What happens when decoding
  fails (key frame, reset, the next decoder) is the runtime's (`video/runtime.rs`): a decoder only says what
  went wrong (`DecodeError`).
- **Don't** wait for a key frame after a frame fails to decode. The PS5 does not answer a corrupt-frame
  report with one: a decoder that drops its pictures and waits shows nothing until the session ends. Keep the pictures, return
  `DecodeError::Failed`, and let the runtime report the picture damaged from the first failed frame
  (`KeyRequest::ask(Some(index))`); the console then codes the next frames from pictures before it.
  Reporting a later frame instead does not recover. `PSCONNECTOR_DAMAGE_VIDEO=0.005` tests it on a real
  session.
- **Don't** leave asking for a key frame to a decoder. The runtime asks with an IDR request
  (`KeyRequest::ask_key_frame`, sent at most once a second) whenever the decoder in use has given no picture
  since it started or was reset, whatever the decoder reports: that is the one message the console answers
  with a key frame, in about a second. Without it a reset stops the picture for good.
  `PSCONNECTOR_RESET_VIDEO=10` resets the decoder every 10 s to test it.
- **Do** make a decoder skip work a frame nobody will see does not need (`wanted` false: the unit is still
  decoded, but not converted).
- **Do** read and write what the stage's edge carries ([contracts](../architecture/components.md#contracts-between-stages)),
  nothing more. After the picture pass that is the frame texture's `Light`: a stage tells SDR from HDR10 by
  `Light::of(texture)`, and an upscaler's entry says whether it scales HDR (`scales_hdr`, read through
  `Mode::takes`). A new kind of frame (a new `PixelFormat` or `Light`) changes the contract first, in
  components.md and the type together.
- **Don't** mix raw platform encoding with wgpu's in one encoder: use `Commands::separate`
  (`video/commands.rs`).
- **Do** keep platform code in `platform/` and `video/hw/` (`scripts/check-platform.sh`).
- **Do** measure a new stage (GPU or CPU time per frame) with an ignored test like `upscale_gpu_time`, and
  put the number in the setting's caption if users choose it.
