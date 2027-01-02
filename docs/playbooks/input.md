# Controllers

> Read this when: adding a kind of controller, a button mapping, or something a pad plays (feedback,
> haptics, a pad setting).
> Parent: [components § Controllers](../architecture/components.md#controllers)

## A new kind of controller

- **Do** make it a driver: a directory under `input/drivers/` with a type implementing `ControllerDriver`,
  and one line in `input/registry.rs`. Nothing else learns that it exists.
- **Do** see first what `generic` (SDL) makes of the pad. A driver of its own is for a pad SDL cannot read, or for what
  a plain gamepad does not have (touchpad, motion, haptics, trigger effects).
- **Do** have one driver read all of a pad. Its ids go to `Sdl::start`, so that SDL neither opens nor writes to it, and
  the driver tells `Pads` when the pad comes and goes (`connected`, `gone`).
- **Do** find the driver's devices by vendor and product id, through `platform::hid`. A driver does not know
  the operating system ([overview rule 2](../architecture/overview.md#rules)).
- **Do** report buttons, triggers and sticks as `Change`s to `DriverContext::pads`, never to the client: the
  player's choice of buttons is applied there, once for all pads. A button without a place on a PS5 controller is a
  `Control::Other` with a name that stays the same; the player gives it a job in Settings → Controller.
- **Do** ask `Pads::plays` before sending what goes past `Pads` (touch, motion): with several pads connected the
  player may have chosen another.
- **Do** put what is printed on a kind of pad's buttons in `input/labels.rs`, by `Kind`, never by the pad's name.
- **Don't** write a driver only to name a pad's buttons. An unknown pad works as it is, and its buttons are found by
  pressing them.
- **Do** send sticks through `input::sticks` (only when they move), so an idle pad does not override a
  macro's stick commands. What goes past `Pads` (touch) is handed to the recorder by the driver.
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
- **Do** send a Switch 2 Pro only the commands in `drivers/switch2`: read its stick calibration, set the report format,
  start. They were tried on the pad. SDL sends more, some of an unknown purpose; they are not needed. Windows gives that
  interface to WinUSB by itself (`platform/windows/usb_pad.rs`).
- **Do** hold `platform::hid::one_at_a_time` while listing or opening HID devices: hidapi has one list for the program.
- A pad that is a keyboard too (an Xbox Elite on Bluetooth) needs the user's permission on macOS: `generic` has the
  system ask (`platform::hid::ask_to_read_keyboards`) and names the pad in `Pads::blocked`, which the window shows.
- On Windows SDL gets no paddles of an Xbox Elite (XInput has none). `platform::hid::PaddleReader` reads them over
  Bluetooth LE, which the pad has since its newer firmware (product 0B22; tried with 5.23), and writes only the switch
  for their notifications. Only one program at a time can read them.
- While a profile of the pad is on, its paddles press that profile's buttons and are not passed on, as in SDL. Settings
  has one line on it (`Pads::advise`); don't add a second place to choose, or a display of the pad's state.
- SDL writes to the pads it reads, as it does in every game that uses it (an Xbox pad's start, a DualShock 4's light).
  The DualSense is not among them.
- **Do** tell USB from Bluetooth by `report::is_usb_input`. Windows fills a DualSense's short Bluetooth report up to 78
  bytes, so a length of 64 or more does not mean USB.
- **Do** keep the reports to a Bluetooth DualSense few. It shares one radio link with the buttons, and macOS gives it a
  slot every 15 ms, or every 7.5 ms with Game Mode, which full screen turns on. `dualsense` sends a start, a stop and a
  stronger rumble at once, and lets the rest wait (`can_wait`).
- **Don't** list the HID devices while a pad is played with and nothing was plugged in (`Pads::may_be_new`).
- **Don't** try another layout without naming the risk and getting a yes: a Bluetooth 0x33 report hung a
  DualSense Edge until a pin reset ([workflow](workflow.md#never-without-asking-first)).
