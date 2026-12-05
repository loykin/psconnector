# 0001. Picture, Settings and ⋯ are three homes, by how a control is used

- Status: Accepted
- Date: 2026-12-05

## Context

Settings had grown where each was added: the stream's codec on the start screen, the quality in the bar, the
codec, colour range, upscaling and picture sliders in one Picture panel, and the controller's settings in the
⋯ menu next to Disconnect. Merging them into one panel put the picture sliders, used for every game while
watching, under the stream and display choices made once, and still left a Settings button on the left of the
bar and a menu with settings on the right.

## Decision

A control's home follows how it is used:

- **Picture** (a panel beside the video): adjusted while watching, for this session or a game preset.
- **Settings** (a panel with sections Stream, Display, Controller): chosen once and kept between runs; the
  same panel on the start screen and in the viewer, opened from a gear at the top right of both.
- **⋯**: actions on the session only.

What a setting offers follows the stream's plan (`Stream::plan`), so the UI cannot offer a path the stream
does not take.

## Alternatives considered

- **One panel with everything**, sections stacked. Rejected: the most used group ends up last, and a once-off
  choice sits beside a live tool.
- **A modal Settings window.** Rejected: Display choices (FSR or MetalFX) are judged by watching the video,
  which a modal covers.
- **Tabs inside one panel** (Stream / Display / Picture). Rejected: Picture is a tool used while playing and
  deserves a bar button of its own, not a tab behind Settings.

## Consequences

- The bar is: state and macros on the left; Picture, sound, gear, ⋯ on the right.
- The controller's settings moved from ⋯ to Settings > Controller.
- Rules: [UI playbook](../playbooks/ui.md).
