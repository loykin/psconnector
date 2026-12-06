# Workflow

> Read this when: starting any task, deciding whether a change is done, or about to try something on the
> console, a controller or the display.
> Parent: [architecture/README.md](../architecture/README.md)

## Before changing

- **Do** start from the [architecture README](../architecture/README.md): find the node the change belongs
  to in [components](../architecture/components.md), then follow its playbook.
- **Do** put a new branch of the video path in `decode_path` / `video::plan` and a new implementation behind
  its interface, before writing the code that uses it. A change that needs a new interface or crosses two
  nodes gets its contract written in components.md first.
- **Do** write an ADR in [decisions/](../decisions/README.md) for a choice between real alternatives that
  constrains later work.

## Done means checked

A change is done when all of these pass, run here, not assumed from a report:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `scripts/check-platform.sh` (no platform checks outside the platform modules)
5. For video, controller, sound or protocol changes: a real session on the console (below).

CI runs the same on macOS and Windows. Windows builds the code paths macOS does not (`hw/none.rs`,
`platform/windows`), so:

- **Don't** leave an item that only one system's code uses without saying so: where that code is not built
  it is dead, and `-D warnings` fails. Keep such code in the system's module, or mark the shared item
  ([platform playbook](platform.md#checking)).
- **Do** make a test that needs a system ability ask for it first and skip without it. CI's virtual Macs have
  the super resolution API but offer no scale factor, and no PS5 is reachable from CI.
- **Do** keep measurements in ignored tests that print them (`upscale_gpu_time`,
  `scales_720p_to_1080p_where_the_mac_has_it`), run with `-- --ignored`; they are not pass/fail.

## A real session

- `scripts/macos-app.sh` makes `PsConnector.app` running this repository's release build;
  `cargo build --release -p psconnector-view` updates it. It logs to `~/Library/Logs/psconnector-view.log`,
  and keeps the run before as `psconnector-view.prev.log` next to it.
- **Do** check the log lines the change should produce (the decoder's `video decoded by …`, `upscaling …
  with …`, the 10-second `window:` and `video:` stats for frames shown and skipped) and look at the picture.
- **Don't** quit or start a viewer over one the user is running; check first (`pgrep -x psconnector-view`).
  Put back any setting a test changed (`~/.psconnector/settings.json`) once the viewer has exited.

## Never without asking first

These have hurt real hardware. Say the risk and get a yes before any of them.

| Never | Because |
|---|---|
| HID output reports the app does not already send (layouts other than USB 0x02, Bluetooth 0x31 state, 0x32 control + one block) | a Bluetooth 0x33 report with three haptic packets hung a DualSense Edge: no input, no reconnect, dead on USB too, until a pin reset |
| `PresentMode::Immediate` (no vsync) or other presentation experiments (present mode, layer properties), above all in full screen | a full-screen run with Immediate present and 3 drawables kernel-panicked the Mac (`mismatched swapID's` in the display driver) |
| changes to system settings (display mode, Game Mode, network) | they are the user's |

Changing the drawable count (2 windowed, 3 full screen) was fine.

## Connection problems

- **Do** capture our own session first and diff it with a capture of the official Remote Play app, step by
  step (init, ctrl, stream, close: order and timing), before changing retry policy or blaming the console.
  A refusal that looked like the console holding a session was ours: the ctrl connection opened 0.6 ms
  after init, where the official app waits 0.8 s.
- **Do** treat the console's error text as a symptom, not a diagnosis.
- **Don't** commit a capture or print key values from one: captures hold the RP-Registkey (`*.pcap` is
  ignored).

## Commits

- Commit only when asked; push only when asked.
- One change per commit, with the documents it affects in the same commit ([docs/README.md](../README.md)
  rule 4). Messages, code and documents in English; no tool signatures in messages.
- Never commit secrets (registration keys, captures, tokens) or links to private pages.
