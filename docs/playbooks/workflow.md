# Workflow

> Read this when: starting any task, diagnosing a failure, deciding whether a change is done, or about to
> try something on the console, a controller or the display.
> Parent: [architecture/README.md](../architecture/README.md)

## Before changing

- **Do** start from the [architecture README](../architecture/README.md): find the node the change belongs
  to in [components](../architecture/components.md), then follow its playbook.
- **Do** put a new branch of the video path in `decode_path` / `video::plan` and a new implementation behind
  its interface, before writing the code that uses it. A change that needs a new interface or crosses two
  nodes gets its contract written in components.md first.
- **Do** write an ADR in [decisions/](../decisions/README.md) for a choice between real alternatives that
  constrains later work.

## Diagnose before testing or changing

A test confirms or rejects a source-level explanation; it is not a substitute for finding one. For an
observed failure, do these in order before changing code or trying a fault on real hardware:

1. **State the incident.** Give the timeline, the visible symptom, what the user did, what the app and system
   did, and the last known-good and first known-bad events. Keep observations, interpretations and unknowns
   separate. A normal user-requested shutdown is not evidence that the failure ended the session.
2. **Define the failure signature.** Name every observation an explanation must account for, including
   negative evidence. Say exactly what a metric measures: submitted work is not completed work, a returned
   frame object is not proof that its pixels advanced, and one live connection is not proof that another
   stream is healthy.
3. **Split the path at its boundaries.** For each relevant edge in
   [components](../architecture/components.md), mark what the existing evidence proves and does not prove.
   Use logs and read-only system state first. Do not collapse arrival, assembly, decode callback, decoded
   content, GPU submission and presentation into one claim such as "video is healthy."
4. **Read the source path.** Follow the data and the success, failure and recovery state transitions through
   every boundary that can produce the signature. Check what each counter increments on, what clears a
   failure, which errors are ignored, object and buffer lifetimes, ordering, and the conditions that make a
   recovery branch reachable. Review the change claimed to fix the problem against this exact path.
5. **Write ranked causal hypotheses.** Each hypothesis names a mechanism in the source, explains the whole
   signature, identifies evidence against it, and states what would falsify it. Do not promote correlation
   (the nearest warning or timing gap) to a cause. Do not call a downstream event a cause when its timestamp
   makes it a consequence.
6. **Then simulate the cause.** Inject the hypothesised state at the narrowest owned interface and reproduce
   the same signature. Random loss, a forced reset or a different error does not reproduce the incident merely
   because the screen also stops. If no hypothesis yet explains the signature, return to source review or add
   the smallest boundary observation needed to distinguish the remaining hypotheses; do not start speculative
   fault tests.
7. **Fix the mechanism and prove both sides.** First make the causal simulation fail on the old code, then
   pass with the fix. Check that the fix's recovery branch is reachable and that normal, static and degraded
   inputs do not trigger it. Only after that run the broader checks and, with the required permission, the
   real-session check.

The diagnosis handed off with a change records the incident signature, the source path, the selected cause
and rejected alternatives, the causal simulation, and what remains unverified. Logs, captures and scratch
analysis stay in `.working/`; durable conclusions become this kind of rule, a regression test or an ADR.

## Done means checked

A change is done when all of these pass, run here, not assumed from a report:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `scripts/check-platform.sh` (no platform checks outside the platform modules)
5. `scripts/check-windows.sh` (the code for Windows, warnings as errors; it runs nothing)
6. `scripts/check-docs.py` (every link, heading and file path the documents name exists)
7. For video, controller, sound or protocol changes: a real session on the console (below).

CI runs the same on macOS and Windows. Windows builds the code paths macOS does not (`hw/none.rs`,
`platform/windows`), so:

- **Don't** leave an item that only one system's code uses without saying so: where that code is not built
  it is dead, and `-D warnings` fails. Keep such code in the system's module, or mark the shared item
  ([platform playbook](platform.md#checking)).
- **Do** make a test that needs a system ability ask for it first and skip without it. CI's virtual Macs have
  the super resolution API but offer no scale factor, and no PS5 is reachable from CI.
- **Do** keep measurements in ignored tests that print them (`upscale_gpu_time`,
  `scales_720p_to_1080p_where_the_mac_has_it`), run with `-- --ignored`; they are not pass/fail.
- **Do** know what Windows CI covers, since there is no Windows machine here. Its runners have no GPU, so
  CI also runs the GPU tests `upscale_every_window` and `metalfx_keeps_hdr_light` with `-- --ignored` on
  D3D12's software renderer (WARP, `WGPU_BACKEND=dx12`). That checks that the shaders compile for D3D12
  and pass wgpu's validation, not speed. A PS5 session, controllers, the display and hardware decoding
  are not checked on Windows at all.

## Working files

- **Do** put everything a task makes for itself in `.working/` at the root of the checkout (each worktree
  has its own): logs, measurement output, captures, notes, scratch scripts, settings backups. Git ignores
  it, so nothing there is committed.
- **Don't** leave such files anywhere else in the repository, and don't move them out of `.working/` into a
  commit: a finding that must last becomes a test, a rule or an ADR ([docs/README.md](../README.md)
  rule 5).

## A real session

- `scripts/macos-app.sh` makes `PsConnector.app` running this repository's release build;
  `cargo build --release -p psconnector-view` updates it. It logs to `~/Library/Logs/psconnector-view.log`,
  and keeps the run before as `psconnector-view.prev.log` next to it.
  When macOS keeps blocking the local network for that app, `scripts/macos-app.sh --copy <folder>` makes one
  with the viewer inside; it has to be made again after each build.
  macOS keeps that permission by the name the viewer is signed with and by its UUID: the script gives the copy a
  fixed name and a UUID of its own, so don't sign it another way.
  The permission to read a controller that is a keyboard too (Input Monitoring) belongs to the program Finder starts,
  as it was signed: after each build it has to be given again, and the first form, with its launcher, cannot have it.
- **Do** check the log lines the change should produce (the decoder's `video decoded by …`, `upscaling …
  with …`, the 10-second `window:` and `video:` stats for frames shown and skipped) and look at the picture.
- **Don't** quit or start a viewer over one the user is running; check first (`pgrep -x "psconnector-view|PsConnector"`).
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

## Structure review

Rules say how to change one part; a review looks at all of them together, so the structure keeps the
[direction](../architecture/README.md#direction) instead of drifting one change at a time.

- **When**: a [step](../architecture/overview.md#direction-and-steps) is done; a second or third
  implementation of the same kind is about to be added (the moment to make it an interface or an entry, not
  before); before starting another operating system; or when a change had to touch code outside its node.
- **What to check**, against [components](../architecture/components.md):
  1. Each part still owns only what components.md says, and stages read only what their edge carries.
  2. Logic repeated in two implementations (failure handling, statistics, threads) that belongs to the
     runtime or the interface.
  3. Conditions on the stream, the device or the system outside `decode_path`, `video::plan`, the
     registries and `platform/`.
  4. Performance on a real session against the last numbers (frames shown, decode and stage times,
     decoded-to-drawn), and the ignored measurement tests.
  5. `scripts/check-docs.py`, and the steps: what is done, what is next.
- **What comes out**: a rule (a playbook), a decision (an ADR), or a step in the overview. Nothing else is
  kept: no review notes in the repository ([docs/README.md](../README.md) rule 5).

## Working in sessions

A change that spans more than one node, or several independent pieces, is run by one managing session and
done by working sessions, one per piece.

- **The managing session** splits the work by node of [components](../architecture/components.md) and gives
  each piece its contract (what it may change, what its edge carries, what done means). When a piece comes
  back it checks, before anything is committed: that it does what was asked (the checks above and a real
  session where they apply); that it changed nothing outside its node; that it belongs where it was put and
  repeats nothing another part has; and that the numbers have not got worse. Then it reviews the whole as in
  the structure review and updates the steps.
- **A working session** does one piece in its own worktree or files: the code, its tests, its part of the
  documents, and the checks. It reports what it changed, how it checked it and what it could not check;
  it does not commit to the main branch or change another piece's files.
- Pieces that touch the same files, or need each other's results, go to one working session, one after
  the other.

## Commits

- Commit only when asked; push only when asked.
- One change per commit, with the documents it affects in the same commit ([docs/README.md](../README.md)
  rule 4). Messages, code and documents in English; no tool signatures in messages.
- Never commit secrets (registration keys, captures, tokens) or links to private pages.

## Releases

- `.github/workflows/release.yml` builds a release from a `vX.Y.Z` tag on master; `vX.Y.Z-rc.N` and similar
  make a pre-release. The tag is the version: `scripts/set-version.sh` writes it into the build, so `Cargo.toml`
  is not changed before tagging.
- **Do** update the README's Install section: it names what the last build does not have yet.
