# 0003. Stage implementations are registered entries, and one runtime runs the decoding stages

- Status: Accepted
- Date: 2026-12-06
- Supersedes: how implementations are picked in [0002](0002-stage-contracts-in-types.md)

## Context

[0002](0002-stage-contracts-in-types.md) put the stages' interfaces into traits, but each system still
provided exactly one type per trait, named in `video/hw/mod.rs` (`HwH264`, `HwHevc`, `Upscaler`), and the
window's upscalers were a closed `Mode` enum matched in the renderer, the settings panel and the saved
setting. Video stages are where the program grows most, and they differ between systems: a Windows decoder
(Media Foundation, D3D11), another system upscaler, another stage after decoding. Each of those meant editing
the code that uses the stages.

Threads had the same problem. The H.264 and H.265 decoders each started their own thread, with their own
channel handling, failure counting, reset and statistics, and AI upscaling was switched through a
process-wide flag.

## Decision

- **Implementations are entries in lists.** A decoder is a `decode::Decoder` registered as a `DecoderEntry`
  (name, hardware or not, which codec and output it takes, how it is made); a stage after decoding is a
  `stage::FrameStage` registered as a `StageEntry`; a window upscaler is an `upscale::Method` registered as
  an `upscale::Entry` (id kept in the settings, label, hint, whether it sharpens or scales HDR, whether this
  GPU has it). The lists are the common entries plus what the system registers in one place:
  `hw::DECODERS` and `hw::STAGES` in `video/hw/`, `platform::gpu_upscale::UPSCALERS` in `platform/`.
- **One runtime runs the decoding stages** (`video/runtime.rs`). It owns the decode thread, takes the first
  registered decoder for the stream, runs the stages after it on the same thread with no channel between
  them, and decides what a failure means (ask for a key frame, reset, the next decoder). Its two edges are
  fixed: every access unit in order in (`UnitTx`), the latest frame only out (`FrameTx`), and key frame
  requests back (`KeyRequest`).
- **Switches are a handle, not a global.** `VideoControls` is made by the app, passed in `Options`, and
  shared by every connection, so AI upscaling can be switched while streaming and stays switched across a
  reconnect.
- **The window runs what the plan picks.** The renderer takes the upscaler from `Plan::upscaler` and logs a
  frame whose light is not the one the plan said, so the settings (offered from the plan) and what is drawn
  agree. The window's stages all get the frame's `Commands` (device, queue, commands).

## Alternatives

- **A general graph runtime (nodes connected at run time).** Lets any stage feed any other, which nothing
  needs: the graph has a few fixed branch points, and the contracts between stages are types. It would add
  a channel or a dynamic lookup per edge per frame.
- **Plugins loaded at run time (dynamic libraries).** Nothing outside this repository adds stages, and
  Rust has no stable ABI for trait objects across libraries.
- **A thread per stage.** Each boundary is one more queue and wake-up on every frame; the decoder and AI
  upscaling together take about 5 ms of a 16.7 ms frame, so one thread keeps up.
- **Keep one type per system (0002) and add a match per new implementation.** The compiler checks it, but
  every new implementation edits the users, and a system with two decoders (hardware and software) needs a
  second mechanism anyway (openh264 was already a special case inside the H.264 thread).

## Consequences

- A new decoder, stage or upscaler is one implementation and one entry. The settings panel, `decode_path`,
  `video::plan` and the decode thread take it from the list.
- Calls through `dyn` happen once per stage per frame; a stage is picked per stream or setting, not per
  frame. Measured after the change: the same frame rate, decode time and upscaler GPU time as before.
- Contract items that only some systems use (a `DecodeError` variant only hardware decoders return,
  `Commands::separate` for a system upscaler) are marked `#[allow(dead_code)]` with a comment, since the
  Windows build has nothing that uses them yet.
- The log names the decoder by its entry: `video decoded by VideoToolbox H.265 (hardware): 1920x1080 (…)`.
- The saved upscaler ids (`off`, `fsr`, `metalfx`) are the entries' ids, so existing settings still load.
