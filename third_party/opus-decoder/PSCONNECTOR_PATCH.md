# opus-decoder 0.1.1 (patched)

Copy of [opus-decoder 0.1.1](https://crates.io/crates/opus-decoder) (MIT OR Apache-2.0,
https://github.com/TadeuszWolfGang/Rusopus), used through `[patch.crates-io]` in the workspace manifest.

Changes:

- `flat_fft_forward` in `src/celt/kiss_fft.rs` was a direct O(n²) DFT computed in f64 (first with
  `sin_cos` for every element, later from a table). It now runs a `rustfft` plan cached per size, which is
  O(n log n). Measured on 16 224 frames from a PS5 (CELT, 48 kHz stereo, 10 ms): 154.6 µs per frame
  before, 17.9 µs after; libopus 1.6.1 takes 11.2 µs. Output differs from libopus's by at most 1 in 16 bits,
  as it did before.
- Upstream's debugging traces opened a log file under its author's home directory on every frame (a failed
  `open` system call each time). Those opens now go through `debug_log_file()` in `src/lib.rs`, which never
  touches the file system.

Remove this directory and the patch entry once upstream has equivalent fixes.
