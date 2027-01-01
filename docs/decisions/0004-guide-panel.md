# 0004. A guide panel that knows the game and the place, open to AI through the command port

- Status: Accepted; the Notes tab superseded by [0005](0005-notebook.md)
- Date: 2026-12-12

## Context

Players look up guides while playing, today in a browser beside the window or on a phone. The viewer could
show the guide beside the stream, know roughly which game is played and where the player is in it, remember
the last guide per game, and let an AI help: read the screen, say where the player is, and write an answer
beside the stream.

What shapes the design:

- **It must work for any game, with no code per game.** Whatever is known about a game is data the player
  (or an AI) builds up while playing, not something shipped.
- **The console does not say which game is running.** The PS5's status reply (`net/ddp.rs`) has no
  `running-app-name` or `running-app-titleid`, even while a game is running (checked on system version
  14400005), and the stream carries no title. The game has to come from the player, the screen or an AI.
- **Screens say where you are only now and then.** A place name shows on entering an area, a boss name on
  its health bar, a quest in the menu; a fight or a cutscene shows no text. Knowing the place means
  catching those moments and keeping the last one, with how old it is.
- **The pieces exist.** The system web view (`platform/web_view.rs`: wry, WebKit on macOS, WebView2 on
  Windows) can be a child of the main window (`build_as_child`, `set_bounds`); eframe's `Frame` gives the
  window handle. Text recognition (Vision) is behind `ocr::read_text`; Vision also makes image feature prints
  (`VNGenerateImageFeaturePrintRequest`) on the device, with no model to ship. AI clients already drive the
  viewer through `psconnector-mcp`, which speaks the command port (`psconnector-protocol`, `Command`).
- **An AI has no channel into the window yet**, and MCP is pull only: a client calls tools; the window
  cannot call the AI.

## Decision

### The parts

The guide is a module `guide/` in the app with five parts, each behind one interface, and one panel that
shows them. The library (`psconnector`) does not change.

| Part | Holds | Fed by |
|---|---|---|
| `guide::Profiles` | one file per game the player has chosen (`games/<id>.json` in the settings folder): its name and other names, when it was played (each session it was chosen in, and for how long), remembered guide pages, bookmarks; later the screen regions where its place text shows and feature prints | the player, the recognizers, AI tools |
| `guide::Context` | what is known now: the game and the place, each a `Fact` (value, source, confidence, when); the last lines read from the screen; what the panel shows | every source below |
| `guide::Recognizer` | a way to learn a `Fact` from the screen: `ScreenText` (OCR), `ScreenPrint` (feature prints), and the AI (through the port) | frames, on request |
| `guide::Memory` | per game, the newest five guide pages read (address, title, how far down, when) | the guide view |
| `guide::Bookmarks` | per game, the pages the player keeps (title, address), in the player's order; in the game's profile | the panel, AI tools |
| `guide::Docs` | per game, Markdown documents: plain `.md` files in the game's folder (`games/<id>/notes/`), which the player can also open and drop files into; checklists in them | the panel, AI tools, the player's own editor |

A `Fact` keeps its source (`Player`, `Preset`, `ScreenText`, `ScreenPrint`, `Ai`), so tools can see why
it is believed (the panel does not show it). The game is only ever the player's (below); for the place, a newer fact from a stronger
source wins: the player over an AI over the recognizers.

### Which game, and where (generic)

- **Game: the player chooses, others suggest.** The game is the one the player picks in the panel or the
  picture preset chosen this session (presets are named per game already, `video/presets.rs`). While no
  game is chosen, the top of the panel asks for it: the games played most recently first, and a name can
  be typed. An AI only suggests (`guide_suggest_game`): the suggestion shows as a question ("Playing
  name?", Yes or No), only while no game is chosen; Yes makes it the player's choice, and a name answered
  No is not suggested again this session. Later, optional steps may add suggestions from the screen
  (`ScreenText`, `ScreenPrint`, which compares a frame's feature print with the prints saved for a game);
  they too are only suggestions. PSN presence is not used (see Alternatives).
- **The game is the key of its history.** Each game's profile is its own store: pages read, notes, and
  when it was played. A name given later (by the player or a suggestion) that matches a game's name or
  other names is that game, and the player can give a game another name.
- **Place.** The place is the last place text seen, with its age. `ScreenText` reads the screen when asked
  (a button, an AI tool) and, for a game that has learned regions, also every few seconds in those regions
  only. Regions are learned, not written: when the player picks a line read from the screen as the place
  (or an AI sets a place and names the region it read), the region is saved in the game's profile. An AI
  can also set the place directly, from what it sees in a screenshot.
- **Scene** (menu, map, fight, dialogue) is not part of this decision; `ScreenPrint` can grow it later as
  another `Fact`.

### What is shown: the guide panel

A panel on the **left** of the video, open or closed on its own (`Viewer::guide_open`, the Guide button in
the bar). The right side keeps the settings, so the guide and the settings can be open together; the video
takes what is left between them, at 16:9. To make room on the right, the Picture panel becomes the first
section of the settings panel (shown only while streaming), still beside the video and applied live: this
replaces ADR 0001's separate Picture panel, not its split between kept settings and live tools.

The player sets the guide's width by dragging the edge between the panel and the video; the width is kept
between runs. It is at least wide enough for a phone layout (a page of 375 CSS pixels), at most half the
window, and never so wide that the video gets less than 320 points; the video takes the rest at 16:9 and
the page follows the panel every frame. "Expand" in the panel's header widens it to about 60% of the
window (the video shrinks into what is left, never hidden); turning it off returns to the width set.

The panel is for a player in the middle of a game, not for someone managing data: it reads like a
phone's browser and notes app, says nothing about where things are kept, and never shows where a fact
came from (player, preset, AI). Those stay in `guide_context` for tools.

```text
 guide (left), no game chosen yet       guide (left), a game chosen
┌ Guide ───────────────────────── × ┐  ┌ Guide ───────────────────────── × ┐
│ Playing Like a Dragon 8? [Yes][No]│  │ Like a Dragon 8 [Aloha Beach]   ⋯ │  game, place chip
│                                   │  ├───────────────────────────────────┤  (only when known)
│ Which game?                       │  │  Guide │ Notes ●                  │  ● = an AI wrote
│ ┌───────────────────────────────┐ │  ├───────────────────────────────────┤
│ │ Like a Dragon 8     2 h ago   │ │  │ ← → ⌂ [search or address   ] ☆ ☰ │  one input, star, list
│ ├───────────────────────────────┤ │  │                                   │
│ │ Elden Ring          3 d ago   │ │  │  the page (system web view)       │
│ └───────────────────────────────┘ │  │                                   │
│ Other game…                       │  │  or the start page:               │
│                                   │  │   Bookmarks                       │
│                                   │  │   Recently read  · 40% · 2 h ago  │
└───────────────────────────────────┘  └───────────────────────────────────┘
```

- **One step at a time:** choose the game, see its start page, open a page. Until a game is chosen the
  panel shows only the games, with no search input or page under them (except a page an AI client opened).
- **Choosing the game:** while no game is chosen (or after a click on ← before the game's name), the
  panel shows the games played most recently on one card, newest first, one click each, with Rename and
  Delete as icons at the end of each game's row; typing a
  name is behind "Other game…" (shown at once when there is no game yet). An AI's suggestion is a
  question above them, "Playing <name>?" with Yes and No: Yes makes it the player's choice, No dismisses
  it for this session.
- **The game line:** the game's name, the place as a small chip only when a place is known (hovering
  shows how long ago it was seen; a click changes or clears it), and a ⋯ menu: reload the page and Settings…. A pencil beside the game's name renames it in place. Another name for the game is in Settings, Guide. Nothing is shown for an unknown place.
- **Two tabs, Guide and Notes.**
- **Guide tab is a small browser per game:** back, forward, home, one input, a star and a list button
  (reload is in the ⋯ menu, to leave the input room), like a phone's browser. The input opens what looks like a web address (http or https; a bare
  host such as `example.com/x` gets `https://`; other schemes are refused) and searches anything else,
  with the game's name added, on the search site chosen in the settings (no search API, no key). Like a
  browser's, the input shows only the page's site (`ko.wikipedia.org`) until it is clicked, then the whole
  address, selected; on the start page it is empty, with a hint. The
  star is lit for a page that is kept: a click keeps the page shown as a
  bookmark of this game or removes it. The list button shows the game's bookmarks above the page, where
  they can also be renamed, moved, removed and sorted by name (each one's ⋯ menu); they are above the page so that nothing
  egui draws lies under the native view. While an egui popup is open, the page is hidden so the popup is
  not drawn behind it.
- **The start page** replaces an empty page: before anything is opened, and after a click on home, the
  tab shows (drawn by egui, the web view hidden) the input, the pages read recently (how far down, how long
  ago; each can be forgotten) and this game's bookmarks. Clicking one opens it where it was left. The
  browser's buttons show only with a page; the start page has one, back to the page, when there is one. A
  game with no pages or bookmarks shows a "Search for guides" button instead.
- **The page** is the system web view placed over the tab's area (moved with `set_bounds` when the area
  changes), hidden when the panel is closed, the start page shows, or the window is in full screen. A
  system without a web view opens addresses in the default browser. The view keeps its site data
  (cookies, consents, a site's sign-in), unlike the PSN sign-in window, which keeps nothing. It presents
  itself as Safari on an iPhone, so sites serve the narrow layout the panel's width needs
  (a search on Google gets the page for a computer, which fits and keeps its search box in place).
- **Notes tab is a notebook per game:** the game's Markdown documents, picked by name, one shown rendered
  by egui (headings, lists, links, checklists). A checklist is edited in place: a checkbox ticks an item,
  a click on an item's text edits it, × removes it, and "+ Add item" under the checklist adds one; each
  change is written back to the file. Editing the whole document as Markdown is an advanced mode in the
  document's ⋯ menu, beside Delete (to the system's trash where there is one) and opening the
  folder to add files with any editor; a file changed outside is read again. Documents never run
  anything: only http and https addresses become links, and they open in the Guide tab. The notes kept in
  the profile by the first version are moved into files once.
- **When the game becomes known** (picked, preset, a suggestion accepted), its start page shows and nothing
  is loaded. A setting, off by default, opens its last page at the place it was left instead; a search never
  opens by itself. (Changed 2026-12-26: it opened the last page or a search at once, which hid the start
  page and left the player unsure whether to choose a game or search.) A page asked for (by the port, or by
  that setting) opens the guide panel whatever the right side shows, except in full screen.
- **Words stay English** for now, like the rest of the app.
- **Prototype, not decided:** "Detach" moves the guide into a window of its own (an egui viewport; the
  platform module finds its native window by title and moves the web view into it with wry's
  `reparent`), which can go to another screen and keeps its place and size; "Attach" or closing it
  puts the guide back. It is kept only if the main window's frame pacing (frames per 10 s,
  decoded-to-drawn p50/p95/max) is the same with the guide detached as attached.
- Later (step 3): lines read from the screen as chips to add to a search or to set as the place, and
  "Send screen to AI", in the Guide tab.

### Open to AI: the command port and MCP

New commands on the command port (`psconnector-protocol`), each with an MCP tool in `psconnector-mcp`, so an
AI client sees the same context the panel shows and can add to it:

| Tool | Does |
|---|---|
| `guide_context` | the game and the place (value, source, age), whether the player chose the game, a pending suggestion, the last lines read, the open page, the notes' count, pending requests |
| `guide_read_screen` | runs `ScreenText` now (a region optional) and returns the lines |
| `guide_suggest_game` | suggests the game (e.g. from a screenshot); the player confirms it in the panel, it never sets the game |
| `guide_set_place` | records the place the AI recognised, as source `Ai` (a place may name the region it was read from, which the game's profile learns) |
| `guide_open` / `guide_search` | opens an address or a search in the Guide tab |
| `guide_bookmarks` / `guide_bookmark_add` / `guide_bookmark_remove` | the current game's bookmarks: list, add (an address, or the page shown), remove |
| `guide_docs` / `guide_doc_read` | the current game's documents: their names; one document's text |
| `guide_doc_write` / `guide_doc_append` | creates or replaces a document; adds text to its end (an answer, a summary, steps). Marks the Notes tab |
| `guide_doc_check` | ticks or clears a checklist item of a document (by its number among the document's items) |
| `guide_requests` | what the player sent to the AI: a question and, with "Send screen to AI", the frame as an image; each taken once |

The existing `screenshot` tool stays the way an AI looks at the screen whenever it wants. "Send screen to
AI" in the panel queues a request with the frame and an optional question; because MCP is pull only, an AI
client answers it the next time it calls `guide_requests` (the player asks it to, or a client loop does),
and what it writes with `guide_doc_append` shows up in the Notes tab with a mark. A direct AI connection (the window calling a
model with the player's key) is a later decision of its own: it changes who pays and what leaves the Mac.

### Rules

- **Nothing leaves the Mac until the player asks.** A search or a page load happens on a click; the one
  load the panel can make by itself is a chosen game's last page, when the setting is on. The screen is read on request, or every few
  seconds only inside a game's learned regions, and the text stays in the window. A frame goes to an AI
  only through the port, which only local clients reach (127.0.0.1), and only when that client asks for it
  or the player sends it.
- **The game keeps the input.** The pad never goes to the page (our drivers read it, not key events). The
  keyboard goes to the page or the panel's input only while it has focus; a click on the video gives it back.
- **The stream does not pay for the panel.** The web view draws in its own layer and periodic reading is
  limited to small regions. With the panel open, the window's frame and latency logs (`window: … frames
  shown`, `decoded to drawn`) must stay as they are with it closed, checked on a real session.
- **No game is special in code.** Anything per game is in its profile.
- **Documents are the player's files.** The port reads and writes only the current game's documents, by
  name inside its folder (no paths, no other folders); a name is a plain file name ending in `.md`.

### Order of work

1. Profiles (with play history and other names), `Context` with the player's pick and presets, the panel
   with the game choice up front, the Guide and Notes tabs, search, `Memory`, and the port:
   `guide_context` (with the suggestion and whether the player chose the game), `guide_open`,
   `guide_search`, `guide_suggest_game`, `guide_set_place`.
2. The per-game browser and notebook: the address field, back, forward and reload; bookmarks; Markdown
   documents with checklists in the game's folder (the first version's JSON notes moved into files); the
   port: `guide_bookmarks`, `guide_bookmark_add`, `guide_bookmark_remove`, `guide_docs`, `guide_doc_read`,
   `guide_doc_write`, `guide_doc_append`, `guide_doc_check` (these replace `guide_note`).
3. Optional, later: `ScreenText`: reading on request, chips, learned regions, periodic reading in them;
   `guide_read_screen`; "Send screen to AI" and `guide_requests`; game suggestions from screen text.
4. Optional, later: `ScreenPrint`: game suggestions from feature prints (macOS).

## Alternatives

- **Open guides in the default browser only.** Simplest, works everywhere, but the player arranges the
  windows and loses the guide in full screen. Kept as the fallback where there is no web view.
- **Draw pages in egui** (a Rust HTML renderer). Guide sites need a full browser. Not viable.
- **A separate web window** (like the sign-in window). Easier focus, but its own event loop and process, and
  it does not follow the stream's window or full screen.
- **Ask the console or PSN for the game.** The console's reply does not carry it. PSN presence does, but
  the viewer would keep and refresh the player's account token: a security decision of its own, later.
- **Code or a trained model per game.** Recognises more, but must be written or shipped for every game.
  Profiles learned while playing cover any game, and an AI can do the hard cases through the port.
- **AI only, no local recognizers.** Most capable, but costs tokens on every look and needs a client
  running. Local text and prints are free and keep working without one; the AI is added, not required.
- **Push to the AI** (the window calls the model). Not possible over MCP, which is pull only; needs a direct
  connection with a key, left for its own decision.
- **Notes in the web view as HTML.** One view for everything, but AI text would become a page that can run
  scripts. Drawing notes in egui keeps them inert.

## Consequences

- New: `guide/` (profiles, context, recognizers, memory, notes), `ui/viewer/guide_panel.rs`, a child web
  view in `platform/` beside the sign-in window, commands in `psconnector-protocol`, tools in
  `psconnector-mcp`.
- The window gains a native view egui does not draw: the panel reserves the space, the view follows it.
- Feature prints are macOS only at first (Vision); text reading is where `ocr::read_text` is (macOS today).
  Elsewhere the game comes from the player, the presets and an AI.
- Per game, this Mac keeps the game's name, regions, prints, pages read, bookmarks and play history in
  `games/<id>.json`, and its documents in `games/<id>/notes/`, in the settings folder; the search words are
  not kept. The player can remove a page or a bookmark, and delete a document or a whole game.
