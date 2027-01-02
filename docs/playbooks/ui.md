# UI and UX

> Read this when: adding or moving a control, a setting, a panel or a screen, or writing UI text.
> Parent: [components § Window](../architecture/components.md#window)

## Where a control goes

Every control has one home, chosen by **how often it is used and whether its effect must be watched**
([ADR 0001](../decisions/0001-settings-split-by-role.md)).

| Home | Holds | Code |
|---|---|---|
| Bar, left | what is used while playing: the Guide toggle (first, above the panel it opens) and the macro widget | `ui/viewer/bar.rs` |
| Bar, right | the stream's state (pad and its battery, size, frame rate), then the tools, in this order: sound, Settings (gear), ⋯ | `ui/viewer/bar.rs` |
| Picture section (first in Settings, while streaming) | adjustments made while watching the game: game presets, colour range, brightness and colour sliders; what the player sets there is kept for the next session; a game picked in the guide brings the preset with its name, else Original | `ui/viewer/picture_panel.rs` |
| Guide panel (left of the video) | the game guide used while playing: game and place, the Guide / Notes tabs: a small browser with a start page, and a notebook ([ADR 0004](../decisions/0004-guide-panel.md)); with `ai-chat`, an AI Chat tab ([ADR 0006](../decisions/0006-embedded-pocketbox.md)) | `ui/viewer/guide_panel.rs` |
| Settings panel | choices made once and kept between runs, in sections: Stream, Display, Controller, Guide (with the other names of the chosen game), Appearance, Folders (and Picture first, which is live) | `ui/settings.rs` |
| ⋯ menu | actions on the session, not settings: full screen, reload macros, disconnect, rest mode | `ui/viewer/bar.rs` |
| Start screen | finding, pairing and connecting; while no PS5 is paired, the steps of the first pairing (`theme::step`), each opening by itself once the one before is done; Settings at the top right, the same panel as in the viewer | `ui/setup.rs`, `ui/setup/` |

- **Do** keep what the player chose for the next start: sound off, the macro and its options, the picture. What a
  macro or script sets through the command port is for that session, except with `settings`, which works as the panel does. A new setting gets its line in `options.rs`, from which the command port, the MCP server and AI Chat take it. Open panels, full screen and a start time are
  not kept.
- **Do** put a new kept-between-runs choice in a Settings section; add a section only for a new purpose
  (a section per node in [components](../architecture/components.md)), not per control.
- **Don't** put a setting in ⋯ or a session action in Settings. The ⋯ menu has no toggles and no choices.
- **Don't** append one group under another to save a panel. Two things used differently (a once-off choice
  and a tool used while watching) get two homes.
- **Do** keep the Settings panel identical on the start screen and in the viewer (one function,
  `settings::panel`). What only makes sense while streaming says so instead of disappearing.
- **Do** open panels beside the video, never over it: Picture and Settings change what the video looks
  like, and the guide is read while watching it. The guide is on the left and opens on its own; the right
  side has one panel, the settings (Picture is its first section while streaming). Both can be open; the
  video takes what is left between them, at 16:9.
- **Do** draw a text whose numbers change (times, counts) with `steady_label`, so the controls
  after it stay in place.
- **Do** put a panel's toggle on the side the panel opens: Guide first on the left of the bar, Settings
  on the right.

## The guide panel

- **Do** write the panel for a player in the middle of a game: few words, one obvious action, nothing
  about storage or about where a fact came from (that is for `guide_context`). A choice the player makes
  often (the game, a recent page, a bookmark) is one click; typing is the fallback ("Other game…").
- **Do** take one step at a time: choose the game, then its start page, then a page. Show only what the
  current step needs: no search input before the game, no browser buttons on the start page.
- **Do** check a change by going through the whole panel in the order it is used, not one screen at a time:

  | Step | Shows | Goes on by | Goes back by |
  |---|---|---|---|
  | Choose the game | the list of games, Other game… | a click on a game | (the top) |
  | The game's start page | the input, Recently read, Bookmarks | a click on a page, a search | ← to all games |
  | A page | the browser's buttons and the page | links, the input | ⌂ to the start page |
  | Notes | the search, New note, the list of notes | a click on a note | ← to all games |
  | A note | the note, Edit | Edit | ← to all notes |

- **Do** put what contains above what it contains: the game, then its Guide and Notes tabs, then the tab's
  content. Nothing of a game shows over the list of games. Each level starts with `level_title`: ← goes up
  one level, then the name of where the player is. (On a page, ← and → are the browser's; ⌂ goes up.)
- **Do** make the same thing look and work the same in every step. A list is `list_row`s in a `list`; a
  click opens a row. A row with one or two actions has their icons at the end, one with more has ⋯. A name is edited in
  place (`name_row`: Enter or the check saves, Escape or × leaves). "Remove" takes an entry off a list at
  once; "Delete" loses the player's data (a game, a note) and asks once, in a dialog over the window (`theme::confirm`); never a menu in a menu. A title the player named has a pencil beside it. ⋯ always opens a menu.
- **Do** show a fact only when it is known: the place is a small chip beside the game, and no row at all
  while it is unknown. Rare actions (reload the page, new chat, delete a note) go in a ⋯ menu,
  which ends with Settings….
- **Do** let the player size the guide by dragging its edge, and keep the width; never let it break a
  page's phone layout (375 CSS pixels) or hide the video (`guide_panel::panel_width`). "Expand"
  widens it for reading (about 60% of the window) without changing the width kept.
- **Do** make the Guide tab behave like a phone's browser: one input that opens an address or searches
  (with the game's name added), a star (lit for a page kept) that keeps or drops the page shown, a list button for the
  bookmarks, and a start page (the input, recently read pages, bookmarks) instead of an empty page.
- **Do** keep the game's name in the panel header, its tabs under it. Compact notes use 320 points including padding. Switching
  back to the browser restores its minimum width. The panel has the app's theme, chosen in Settings, Appearance.
- **Do** put New note beside search and focus the body immediately. Keep Write and Preview together.
  Let the player check tasks while reading. Put formatting and changes to the wording in Edit.
  Keep the draft when leaving the editor and check for changes on disk before replacing a note.
- **Do** leave the keyboard with the window: the page has it only after a press on the page, and a press beside it takes
  it back (`GuideView::new`, `release_keyboard`), the same on every system.
- **Do** keep the page a native view over the space the panel reserves (`platform::guide_view`): egui does
  not draw it, so the stream's drawing does not change. It hides when the panel closes, another tab shows,
  the start page shows, the window goes full screen, or an egui popup is open (it would be drawn under the page). It asks sites for their phone layout (an iPhone Safari user agent), since
  the panel is narrow; a site that still overflows is the site's own layout. A search on Google gets the page for
  a computer: it fits, and its search box stays in place when clicked (`user_agent_for`).
- **Do** end each window's `ui` with `platform::text_input::follow` if it has text fields, and try Korean in a
  new field: right after changing the input source, and after a click in the guide's page.
- **Don't** let the page take the game's input: the keyboard goes to the page or the panel's input only while it
  has focus, and a click on the video gives it back. Pads are read by our drivers, never as key events.
- **Don't** load anything the player did not ask for, except a chosen game's last page
  when the player turned that setting on. Never start a search unasked. A page asked for opens the guide panel (not in full screen, where the guide
  panel is not drawn).
- **Do** draw documents with egui using the same Markdown parser for task numbering and rendering.
  Only HTTP and HTTPS links open, in the Guide tab. Keep image loaders off. Documents are the
  player's files (`games/<id>/notes/*.md`): read and written by name inside the game's folder only, read
  again when they change outside, and deleted into the system's trash where there is one. With `ai-chat` they are
  on the notes disk ([ADR 0006](../decisions/0006-embedded-pocketbox.md)), under the same names and rules.
- **Do** keep anything per game in its profile, never in code; the game is the key that keeps one game's
  pages, notes and play time apart from another's.
- **Don't** let anything but the player set the game: the player picks it in the panel (asked for up front
  while there is none) or by a preset. An AI only suggests, as a question ("Playing name?" Yes / No, shown while no
  game is chosen; a name answered No not again this session). A name matching a game's name or other names is that game.
- **Do** keep one chat input, in AI Chat. The Guide tab only has Ask AI, which takes the page there. Say above
  the chat which game it belongs to and whether it is new or saved.
- **Do** keep one conversation and one list of notes per game, whichever AI answered or wrote. Never split them by
  AI or by where they are stored. Name a note by its title everywhere.
- **Do** move a sent question into the chat and empty the input at once. A failed one stays in the chat with the
  reason (a usage limit in the AI's own words, which say when it ends) and Try again. Stop beside an answer under way works at once,
  whatever still has to end behind it.
- **Do** keep choosing an AI apart from managing it, below the chat's input. The menu with its name only chooses. ⋯ beside
  it manages the chosen one: update, switch account, sign out and remove (asked about first, as its sign-in goes too).
  What it has to have before it can be asked is a button of its own there, Sign in, which downloads its program first
  where that is missing. Don't put a screen or a list of the other AIs before that.
- **Do** keep all that is under way with an AI (a download, a sign-in) with that AI, so that another one can be chosen and
  asked meanwhile. The panel asks what an AI offers (`Accounts`, `Installs`, models) and never which one it is.
- **Do** give up an account in use only when the new one works. The chat stays through all of it.
- **Do** offer Undo below an answer that changed a note of the player's.
- **Do** let the AI decide when to look at the PS5 screen, and say in the chat when it took a frame. The eye button
  turns that off, and it stays off when the game or the AI changes. Asked for what a button that is off would allow,
  the AI names that button.
- **Do** keep the AI off the controller until the player turns on the controller button beside the eye, and let go at
  once when they touch their own controller, press Stop or turn it off. Say in the chat when it was used.
  The button is filled with the warning colour while on (`icon_toggle_strong`), unlike the eye.
- **Do** ask before an AI runs or deletes a macro, each time, with a card over the chat's input (`chat_view::asks`), where it is in view
  wherever the chat is scrolled to. It says what the macro is and how long it may run from the macro itself, never in
  the AI's words, and a line over the game says that it asks. No answer is a no.
- **Do** keep a fact's source for the place: the player's wins over an AI's, and a place an AI reports
  replaces the player's only after five minutes (`guide::context::PLACE_HOLD`).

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

- **Do** build with `ui/theme.rs` (`side_panel`, `nav_item`, `segmented`, `select`, `number`, `stepper`, `slider`, `checkbox`, `menu_item`, `menu_item_danger`, `compact`, `compact_menu`, `compact_ghost`, `link`, `state_strip`, `end_button`, `section_label`, `caption`,
  `toggle_button` and `icon_toggle` for what opens a panel (lit while it is open),
  `icon_button`, `icon_menu`, `text_menu`, `icon_primary`, `chip`, `chat_question`, `chat_speaker`, `chat_step`, `chat_scroll`, `chat_composer`, `chip_removable`, `list`, `item_card`, `list_row`, `choice_row`, `chip_menu`, `progress`, `text_area`, `panel_scroll`, the colour
  tokens). Its tokens come from `design/tokens.json`; the web pages use the same
  file (checked by the `web_tokens_are_generated_from_the_same_file` test).
- **Don't** draw a one-off widget or colour; add the variant to `theme.rs`. A screen never makes an egui button, list,
  number, slider, checkbox, menu or text field itself: the test `screens_use_the_shared_controls` fails on one.
- Menus and lists close on any press beside them, also on the title bar, the menu bar and in another app, (`MenusClose`, for all of
  them at once). Don't add closing to a single menu.
- **Don't** put a border around a row to click: an outlined box reads as a text field. Put
  `list_row`s in one `list`. Don't draw lines between them: a hovered or chosen row fills with round corners,
  as every other control does, and a straight line beside it doesn't fit. Don't box the list either: inside a card its rows
  stop lining up with the search field and labels around it, and it looks separate from the panel.
- **Do** use the icons in `theme::icon` (Phosphor), never a text character such as ← or ★ (another weight and
  height), and name each icon button with a tooltip.

## Words

- General writing rules are in [writing](writing.md); these add what is specific to UI text.
- Sentence case for labels and titles; no full stop on labels; captions are sentences.
- Name the effect, not the technique: "Resolution", "Dynamic range", "Scaling". A technical term (H.265,
  FSR, MetalFX) is a choice's label, explained in its caption.
- State a cost the user feels (delay, a reconnect) where the choice is made, with the measured number.
