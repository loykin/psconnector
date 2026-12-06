# 0002. Stage interfaces are traits, and what passes between stages is a type

- Status: Accepted. How implementations are picked (one type per system, named in `hw/mod.rs`) is superseded
  by [0003](0003-registered-stages-and-one-decode-runtime.md); the contracts between stages stand.
- Date: 2026-12-06

## Context

The video path had grown behind interfaces that only existed by convention. The hardware decoder was a set of
items with the same names in `hw/macos` and `hw/none.rs` (`NativeBuf`, `HwH264`, `Upscaler`, two constants
and a whole H.265 decoding thread on macOS), so a missing or mistyped item showed only when building for the
other system. After the picture pass, the renderer, the upscalers and MetalFX each compared the frame
texture's format with `Rgba16Float` to tell HDR10 from SDR, and the UI asked `Mode::takes_hdr`. A Windows
decoder was next, and it would have had to copy that convention from reading the macOS code.

## Decision

- The hardware decoding interface is four traits in `video/hw/mod.rs`: `Picture` (a decoded buffer),
  `H264`, `H265` and `SuperResolution`. Each system implements them with one type each; the stand-in with
  types that have no values. The H.265 decoding thread is shared (`video/hevc.rs`); a system provides only
  the decoder.
- The frame texture between the picture pass and the stages after it is `video::light::Light` (`Sdr`,
  `Hdr`): its texture format, its extra views, and `Light::of(texture)`. Upscalers declare which light they
  take (`Mode::takes`), and `video::plan` predicts the light of a stream (`Plan::light`).
- [components.md § Contracts](../architecture/components.md#contracts-between-stages) lists what every edge
  of the graph carries, next to the type that carries it.

## Alternatives

- **Keep the name convention and document it.** Cheaper now, but the compiler checks nothing on the system
  being built, and the convention is learnt by reading another system's code.
- **Trait objects (`Box<dyn Decoder>`) picked at run time.** Allows several decoders on one system, which
  nothing needs yet; static types keep the uninhabited stand-ins free.
- **A boolean `hdr` passed alongside the texture.** Two sources of truth that can disagree; the texture's own
  format is the one that cannot.

## Consequences

- A new system's decoder is a module implementing four traits; the compiler lists what is missing.
- A new kind of frame after the picture pass is a new `Light` variant, and every stage that matches on it
  has to say what it does with it.
- Code that is unreachable where a type has no values must not bind it to a variable first, or the Windows
  build warns ([workflow](../playbooks/workflow.md#done-means-checked)).
