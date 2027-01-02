# Video stages

> Read this when: diagnosing a video failure, adding a codec, a decoder output, an upscaler or another stage
> branch, or a setting that depends on the stream.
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

## A picture that stops

Follow the source-first procedure in [workflow](workflow.md#diagnose-before-testing-or-changing). For this
pipeline, keep these boundaries distinct:

`video packet arrival → assembled AccessUnit → decoder callback → decoded pixel content → frame publication →
GPU supply/picture/upscale commands → window present`

- **Don't** infer moving picture content from packet, decode, shown or GPU-upload counts. Those counters may
  prove that objects crossed their boundaries while every object still contains the same picture. State the
  exact increment site in the diagnosis.
- **Don't** infer a healthy video stream from a live control connection or a shutdown message. They establish
  only the channel that carried them. Likewise, timestamp a controller disconnect before treating it as a
  cause: an idle disconnect after the picture stopped is a consequence compatible with the user ceasing input.
- **Do** inspect both halves of a successful-but-stale path. At the decoder boundary check access-unit identity
  and content, sample timing, callback status and flags, the returned surface and when decoder failure state is
  cleared. At the renderer boundary check surface lifetime, texture rebinding, command ordering, upscaler
  execution and presentation. A successful API return alone does not select either half as the cause.
- **Do** require a freeze hypothesis to reproduce success counters continuing while visible content stops.
  A test that damages a frame, forces a decoder reset or stops packet arrival exercises a different state and
  cannot validate that hypothesis.
- **Don't** add periodic resets or IDR requests as a generic cure. Make the simulation express the identified
  stuck state, then make the runtime recognize or prevent that state without mistaking a legitimately static
  scene for a freeze.
- **Don't** remove or bypass the session restart at the top of recovery (`PictureWatch` in
  `psconnector-view/src/session.rs`): when no picture is published for 5 s, whatever the cause, the viewer
  starts a new session, waiting longer after each restart that brings none back. Every `video stalled` line
  in a log is an incident to diagnose by the procedure above; the restart only ends the freeze. It does not
  see a stale picture that keeps being published.
- **Do** use a capture or new content-progress observation only after source review shows which unresolved
  boundary it distinguishes. Record what it can falsify before collecting it; a pile of extra counters is not
  a diagnosis.

## Drawing a frame in time

- **Don't** ask egui for a repaint without a delay when a video frame comes: it draws twice then, and the next frame
  waits behind the copy (`ONCE` in `session.rs`; 31-34 ms from decoded to on screen in a window, 17-20 ms without it).
- **Do** see what a frame waits for with `PSCONNECTOR_MEASURE_PRESENT=1` before changing anything there. Apple's
  `MTL_HUD_ENABLED=1` shows how often the window draws.
- **Do** compare GPU times at the same GPU speed. macOS keeps the GPU at its lowest speed (444 of 1398 MHz on an M2 Pro)
  while each frame is done in time, and the same work then takes up to three times as long. Short runs differ for that
  reason alone. `time_to_scale` (`video/gpu`) times the scaling at 60 frames a second.
- **Don't** scale a frame up to more pixels than the screen has (`within` in `video/gpu`).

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
- **Do** resynchronise after a long break between assembled frames even when the next decode succeeds. A
  temporal discontinuity can otherwise leave an inter-frame decoder successfully presenting a concealed old
  picture, which never reaches the ordinary failure recovery. The stream task asks for one independent frame
  after `VIDEO_RESYNC_GAP`; its existing one-second limiter prevents repeated IDR requests.
- **Do** give a system decoder a monotonic sample timeline and carry a source-frame identity through its
  callback. Reject a dropped frame, a callback for another source frame or a timestamp that did not advance;
  an image-buffer pointer by itself is not a successful decode contract. Do not use the console's wrapping
  16-bit frame index as that timeline.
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
