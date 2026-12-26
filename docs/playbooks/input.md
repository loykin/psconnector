# Controllers

> Read this when: adding a kind of controller, a button mapping, or something a pad plays (feedback,
> haptics, a pad setting).
> Parent: [components § Controllers](../architecture/components.md#controllers)

## A new kind of controller

- **Do** make it a driver: a directory under `input/drivers/` with a type implementing `ControllerDriver`,
  and one line in `input/registry.rs`. Nothing else learns that it exists.
- **Do** add to what other drivers do instead of repeating it. `generic` (gilrs) already sends the buttons
  and sticks of any pad; a driver for one kind of pad adds only what that pad has (touchpad, motion, haptics,
  trigger effects, back buttons).
- **Do** find the driver's devices by vendor and product id, through `platform::hid`. A driver does not know
  the operating system ([overview rule 2](../architecture/overview.md#rules)).
- **Do** send sticks through `input::sticks` (only when they move), so an idle pad does not override a
  macro's stick commands, and hand everything sent to the recorder while Record is on (`DriverContext`).
- **Do** try a new driver on the device itself before it counts as done.

## What the console sends to a pad

- **Do** play it through `PadOutput` (feedback, haptics, reset). A driver that plays nothing returns no
  output; `AllOutputs` fans out to several.
- **Do** expose something only one pad has as one of its `Setting`s; the Settings panel lists them without
  knowing them ([overview rule 3](../architecture/overview.md#rules)).
- **Do** report a battery the driver can read through `PadOutput::battery`, only for the pad the window names.
- **Do** reset the pad when the session ends (`PadOutput::reset`): no trigger resistance or rumble left on.

## Output reports

- **Do** write only the report layouts the app already sends: USB 0x02, Bluetooth 0x31 (state) and 0x32
  (control + one haptics block), as the Linux driver (hid-playstation) writes them
  (`drivers/dualsense/report.rs`, `haptics.rs`).
- **Don't** try another layout without naming the risk and getting a yes: a Bluetooth 0x33 report hung a
  DualSense Edge until a pin reset ([workflow](workflow.md#never-without-asking-first)).
