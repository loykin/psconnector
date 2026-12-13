# Command port

While psconnector-view is connected, it listens on `127.0.0.1:8650` (`--port` changes it). Macros, the MCP
server and your own scripts use it. Send one JSON object per line; each gets one reply line that starts with
`ok` or `err`. The Python module [`python/psconnector.py`](../../python/psconnector.py) wraps these commands.

Inside a macro started from the bar, the port is in the `PSCONNECTOR_PORT` environment variable.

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
| `{"ocr":[x,y,w,h],"scale":2}` reads text in a region (macOS only); with `"rel":true` the region is `[x0,y0,x1,y1]` in fractions | `ok ["line", ...]` |
| `{"osd":"text"}` shows text in the top-left of the window | `ok` |

## Stream and picture

An empty string only reports the current value.

| Command | Reply |
|---|---|
| `{"quality":"1080p"}` reconnects at `low`, `720p` or `1080p` | `ok {"quality", "width", "height", "reconnecting"}` |
| `{"video_codec":"h264"}` reconnects with `h264`, `h265` or `h265-hdr` | `ok reconnecting h265-hdr` |
| `{"video_range":"full"}` overrides wrong H.264 range metadata: `auto`, `limited`, `full` | `ok full` |
| `{"picture":{"shadows":0.5,"highlights":0.7}}` or `{"picture":"preset name"}` | `ok {values}` |
| `{"picture_save":"game name"}` / `{"picture_delete":"game name"}` | `ok saved game name` |

## Console

| Command | Reply |
|---|---|
| `{"status":true}` | `ok playing` or `ok idle` |
| `{"standby":true}` puts the console in rest mode | `ok` |

## Macros and recordings

| Command | Reply |
|---|---|
| `{"macros":true}` / `{"macro_status":true}` / `{"macro_stop":true}` | `ok {JSON}` |
| `{"macro_run":"name","limit_min":60,"after":"standby","at":"23:00"}` (only the name is needed) | `ok started` or `ok scheduled for ...` |
| `{"should_stop":true}` whether the time limit is reached | `ok yes` or `ok no` |
| `{"play":"recording.json"}` / `{"stop":true}` | `ok` |

## Guide panel

These act on the game chosen in the guide panel.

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
