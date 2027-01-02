# Command port

psconnector-view listens on `127.0.0.1:8650` (`--port` to change). One JSON object per line; each gets one
reply line starting with `ok` or `err`. [`python/psconnector.py`](../../python/psconnector.py) wraps it.
Macros started from the bar get the port in `PSCONNECTOR_PORT`. A macro with a `script` runs in Pocketbox and reaches only
`button` (not `ps` and `share`), `stick`, `touch`, `swipe`, `release_all`, `frame`, `osd`, `should_stop` and reading `quality`.

## Controller

| Command | Reply |
|---|---|
| `{"button":"cross","action":"tap","hold":0.08}` (also `press`, `release`) | `ok` |
| `{"stick":"left","x":0.3,"y":-1}` (up is negative) | `ok` |
| `{"release_all":true}` | `ok` |
| `{"input_bench":{"seconds":12,"interval_ms":10,"burst":4}}` sends input below the dead zone and logs latency | `ok input benchmark started ...` |

Buttons: `up down left right l1 r1 l2 r2 cross circle square triangle options share ps l3 r3 touchpad`.

## Screen

| Command | Reply |
|---|---|
| `{"snap":"path.png"}` saves the console's frame | `ok` |
| `{"picture_snap":"path.png"}` saves the frame with the window's picture adjustment | `ok` |
| `{"screen_snap":"path.png"}` saves the whole window as drawn | `ok` |
| `{"frame":true}` the current frame | `ok WIDTH HEIGHT BYTES`, then the raw RGB bytes |
| `{"frame":[x,y,w,h]}` only that part, in 1280 × 720 coordinates at any quality, in the stream's own pixels | the same, for the part |
| `{"ocr":[x,y,w,h],"scale":2}` reads text in a region (macOS only); with `"rel":true` the region is `[x0,y0,x1,y1]` in fractions | `ok ["line", ...]` |
| `{"osd":"text"}` shows text in the top-left of the window | `ok` |

## Stream and picture

An empty string only reports the current value.

| Command | Reply |
|---|---|
| `{"quality":"1080p"}` reconnects at `low`, `720p` or `1080p` | `ok {"quality", "width", "height", "reconnecting"}` |
| `{"video_codec":"h264"}` reconnects with `h264`, `h265` or `h265-hdr` | `ok reconnecting h265-hdr` |
| `{"video_range":"full"}` overrides wrong H.264 range metadata: `auto`, `limited`, `full` | `ok full` |
| `{"picture":{"shadows":0.5,"highlights":0.7}}` or `{"picture":"preset name"}`, for this session | `ok {values}` |
| `{"picture_save":"game name"}` / `{"picture_delete":"game name"}` | `ok saved game name` |

## Settings

The app's settings by name, as in its settings panel. Unlike the commands above, these are kept for the next start.
None is changed when one of them cannot be.

| Command | Reply |
|---|---|
| `{"settings":true}` every setting, its value and what it can be | `ok [{"name","about","value","choices" or "min","max","unavailable","reconnects"}, ...]` |
| `{"settings":{"picture.shadows":0.5,"appearance.theme":"dark"}}` | `ok {"changed":[{"name","before","after"}],"reconnecting":false}` |

## Console

| Command | Reply |
|---|---|
| `{"status":true}` | `ok playing` or `ok idle` |
| `{"standby":true}` puts the console in rest mode | `ok` |

## Macros and recordings

| Command | Reply |
|---|---|
| `{"macros":true}` / `{"macro_status":true}` / `{"macro_stop":true}` | `ok {JSON}` |
| `{"macro_run":"name","limit_min":60,"after":"standby","values":{"count":10},"at":"23:00"}` (only the name is needed) | `ok started` or `ok scheduled for ...` |
| `{"macro_read":"name"}` its `macro.json` (without the values under `env`) and its files | `ok {"macro.json","files","other_files"}` |
| `{"macro_read":"name","file":"main.py"}` a Python file, `README.md` or a `.png` of it | `ok {"file","text"}`, or `ok {"file","png"}` in Base64 |
| `{"macro_read":""}` how a macro is written and what a script can call | `ok {"guide"}` |
| `{"macro_save":"name","script":"...","about":"...","needs":["text"],"limit_min":30,"options":[...]}` a new macro, or the new script of one an AI made (only the name and the script are needed) | `ok {"name","new"}` |
| `{"macro_delete":"name"}` one an AI made, to the trash; not while a macro runs or is scheduled | `ok {"name","deleted"}` |
| `{"macro_test":"name","recording":3,"values":{"count":10}}` tries an AI's macro against a recording of the current game (the newest if not given); nothing reaches the PS5 | once it ended, `ok {"passed","result","printed","recording"}`, and `at` and `png` (the screen there) if it did not pass |
| `{"should_stop":true}` whether the time limit is reached | `ok yes` or `ok no` |
| `{"play":"recording.json"}` / `{"stop":true}` | `ok` |

The list has `by_ai` and `options` for each macro. `values` are for those options, by key, and the defaults count for what is
not given; what is set in the bar does not ([how options are written](../../macros/README.md#options-of-a-macro)). `macro_read`, `macro_save`, `macro_delete` and `macro_test` are there in a build with
`ai-chat`, and answer `err` in one without. The recordings are those AI Chat makes, the last two
([ADR 0007](../decisions/0007-macros-by-ai.md)). A trial takes up to 200 seconds, and longer when something the macro needs
is installed first; there is one at a time.

## Guide panel

These act on the game selected in the guide panel.

| Command | Reply |
|---|---|
| `{"guide_context":true}` the game, a pending suggestion, the place, the page shown, recent pages, bookmarks | `ok {JSON}` |
| `{"guide_open":"https://..."}` / `{"guide_search":"words"}` | `ok` / `ok ADDRESS` |
| `{"guide_suggest_game":"name","confidence":0.8}` asks the player "Playing name?" | `ok suggested ...` or `ok not shown: ...` |
| `{"guide_set_place":"text","confidence":0.8}` where the player is; a place the player set recently is kept | `ok set`, `ok same` or `ok kept: ...` |
| `{"guide_bookmarks":true}` | `ok [JSON]` |
| `{"guide_bookmark_add":"https://...","title":"Map"}` (an empty address keeps the page shown) | `ok kept ...` |
| `{"guide_bookmark_remove":"address or title"}` | `ok` |
| `{"guide_docs":true}` the game's notes | `ok ["name", ...]` |
| `{"guide_doc_read":"name"}` | `ok {"name","text"}` |
| `{"guide_doc_write":"name","text":"..."}` creates or replaces a note | `ok wrote ...` |
| `{"guide_doc_append":"name","text":"..."}` | `ok appended to ...` |
| `{"guide_doc_check":"name","item":0,"checked":true}` ticks checklist item 0 (without `checked` it flips) | `ok checked` or `ok unchecked` |
