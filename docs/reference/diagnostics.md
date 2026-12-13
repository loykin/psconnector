# Logs, measurements and test switches

## What the viewer logs

Every 10 seconds psconnector-view logs how many frames arrived, were decoded and were drawn, the time from
decode to draw, audio buffer gaps and input timing. The macOS app built by `scripts/macos-app.sh` writes
them to `~/Library/Logs/psconnector-view.log` and keeps the previous run's log beside it.

Lines worth searching for:

| Line | Means |
|---|---|
| `video stalled: no picture for ...` | No picture for 5 s; the session was restarted |
| `picture back ... after it stopped` | A restart brought the picture back |
| `stream key position passed N GiB` | The stream went past another 4 GiB (normal in long sessions) |
| `video decoder stuck ...; starting a fresh one` | The decoder was reset after failing frames |
| `video frames: zero-copy ...` | Decoded frames go to the GPU without a copy |

## Measurements

Apple Silicon Mac, 1080p at 60 fps, release build, PS5 home screen. CPU is the viewer process, 100 % being
one core. These are measurements of the program, not input-to-screen latency, and they change with the Mac,
the scene and the network.

| | Result |
|---|---|
| CPU, H.264 (VideoToolbox, no copy) | about 22–27 % |
| CPU, H.265 SDR / HDR | about 32 % / 33 % |
| Opus audio decoding | about 1.3 % of a core |
| Frames shown | 60 per second |
| Pad input to the packet sent | about 0.01 ms |
| Sound behind the picture (audio buffer) | about 35 ms on average |
| FSR upscaling, 1080p stream to 1440p / 4K (M2 Pro) | 1.0 / 2.1 ms of GPU time per frame |

How recovery holds up in tests:

| Test | Result |
|---|---|
| 0.5 % of video units dropped | 60 fps; FEC rebuilds them, no key frame needed |
| 0.5 % of frames damaged so the decoder rejects them | The picture goes on; 15–90 of 600 frames fail per 10 s |
| Decoder reset every 10 s (H.265) | Back in about 1 s (535 of 598 frames shown per 10 s) |
| Stream decrypted 4 GiB off (the state behind a late-session freeze) | Session restarted after 5 s, picture back in about 13 s |

## Test switches

Environment variables for testing recovery against a real console. All are off unless set.

| Variable | Does |
|---|---|
| `PSCONNECTOR_H264=software` | Decodes H.264 with openh264 instead of the hardware |
| `PSCONNECTOR_DROP_VIDEO=0.005` | Drops that share of video units |
| `PSCONNECTOR_NO_FEC=1` | Ignores FEC units |
| `PSCONNECTOR_DAMAGE_VIDEO=0.005` | Damages that share of frames |
| `PSCONNECTOR_RESET_VIDEO=10` | Resets the decoder every 10 s |
| `PSCONNECTOR_SKEW_KEYSTREAM=60` | Decrypts 4 GiB off once, 60 s in, so video and sound turn to noise |
| `PSCONNECTOR_DUMP_VIDEO=file` | Writes 4000 decrypted video units, for `PSCONNECTOR_FEC_DUMP=file cargo test -p psconnector --release real_capture -- --ignored` |
| `PSCONNECTOR_AUDIO_FIXED=1` | Uses the old fixed audio buffer |
| `PSCONNECTOR_DECODE_QOS=0` | Leaves the decode thread at the default priority (macOS) |
| `PSCONNECTOR_HDR=0` or `1` | Forces the window's HDR off or on |
