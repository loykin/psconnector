# UI and UX

> Read this when: adding or moving a control, a setting, a panel or a screen, or writing UI text.
> Parent: [architecture.md § Window](../architecture.md#window-psconnector-viewsrcui)

## Where a control goes

Every control has one home, chosen by **how often it is used and whether its effect must be watched**
([ADR 0001](../decisions/0001-settings-split-by-role.md)).

| Home | Holds | Code |
|---|---|---|
| Bar, left | what is used while playing: the stream's state (pad, size, frame rate) and the macro widget | `ui/viewer/bar.rs` |
| Bar, right | the tools, in this order: Picture, sound, Settings (gear), ⋯ | `ui/viewer/bar.rs` |
| Picture panel | adjustments made while watching the game: game presets, colour range, brightness and colour sliders; this session only | `ui/viewer/picture_panel.rs` |
| Settings panel | choices made once and kept between runs, in sections: Stream, Display, Controller | `ui/settings.rs` |
| ⋯ menu | actions on the session, not settings: full screen, reload macros, disconnect, rest mode | `ui/viewer/bar.rs` |
| Start screen | finding, pairing and connecting; Settings at the top right, the same panel as in the viewer | `ui/setup.rs` |

- **Do** put a new kept-between-runs choice in a Settings section; add a section only for a new purpose
  (a section per purpose in [architecture.md](../architecture.md)), not per control.
- **Don't** put a setting in ⋯ or a session action in Settings. The ⋯ menu has no toggles and no choices.
- **Don't** append one group under another to save a panel. Two things used differently (a once-off choice
  and a tool used while watching) get two homes.
- **Do** keep the Settings panel identical on the start screen and in the viewer (one function,
  `settings::panel`). What only makes sense while streaming says so instead of disappearing.
- **Do** open side panels beside the video, never over it: both Picture and Settings change what the video
  looks like. One side panel is open at a time.

## Settings that depend on each other

- **Do** derive what is offered from the stream's plan (`Stream::plan`, see the
  [video playbook](video.md)), never from a condition written in the UI. A control the plan does not use is
  shown disabled with one line saying why and what would enable it ("Only for 720p SDR streams…").
- **Don't** hide a control that is unavailable for the current choice; hide only what this computer can
  never have (MetalFX without MetalFX, AI upscaling before macOS 26).
- **Do** turn off a dependent setting the plan no longer uses, so a quick setup still matches what is shown.
- **Do** say when a change reconnects (Stream, while streaming) and keep the controls disabled while it does.
- **Do** put the common combinations in Quick setup at the top of Stream, and keep every setting they set
  changeable below it; editing one shows "Custom".

## Components and look

- **Do** build with `ui/theme.rs` (`side_panel`, `nav_item`, `segmented`, `section_label`, `caption`,
  `toggle_button` and `icon_toggle` for what opens a panel (lit while it is open),
  `icon_button`, the colour tokens). Its tokens come from `design/tokens.json`; the web pages use the same
  file (checked by the `web_tokens_are_generated_from_the_same_file` test).
- **Don't** draw a one-off widget or colour; add the variant to `theme.rs`.
- **Do** use the icons in `theme::icon` (Phosphor) and name each icon button with a tooltip.

## Words

- Sentence case for labels and titles; no full stop on labels; captions are sentences.
- Name the effect, not the technique: "Resolution", "Dynamic range", "Scaling". A technical term (H.265,
  FSR, MetalFX) is a choice's label, explained in its caption.
- State a cost the user feels (delay, a reconnect) where the choice is made, with the measured number.
