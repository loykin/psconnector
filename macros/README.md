# Macros

Each folder here is one macro for the psconnector-view bar. A folder needs a `macro.json`:

```json
{
  "name": "Shown in the bar (defaults to the folder name)",
  "cmd": "python3 -u main.py",
  "env": {"KEY": "value"},
  "limit_min": 0,
  "after": "none"
}
```

| Field | Meaning |
|---|---|
| `cmd` | Command line to run (required, unless there is a `script` or `recording`). It runs inside the macro's folder, so relative paths work |
| `script` | Instead of `cmd`: a Python file in the folder, run in Pocketbox (below) |
| `needs` | Scripts only: what is installed for it, such as `["text", "text-kor"]` |
| `by`, `about` | `"by": "ai"` is on a macro that AI Chat wrote: the AI may change it, and the bar can delete it. Take it out to keep the macro as it is. `about` says what it does |
| `name` | Name in the bar. Defaults to the folder name |
| `cwd` | Run somewhere else instead (relative to the macro's folder) |
| `env` | Extra environment variables |
| `recording` | Instead of `cmd`: a recording made with **Record** in the bar (`recording.json`), played by psconnector-view itself |
| `repeat` | Recordings only: how many times one run plays it (0 = until stopped, the default for new recordings) |
| `options` | What you choose before a run, such as how many of something to make (below). Not for recordings |
| `limit_min`, `after` | Default run time limit (0 = none) and what to do afterwards (`none` / `standby`) |

Options changed in the bar are remembered per macro and used by the bar's Run button. A run from an AI or `--run`
uses what `macro.json` says, unless it gives others.

## Options of a macro

With `options`, the macro gets a button of its own beside Run. It shows what is chosen, and a click opens these options:

```json
"options": [
  {"key": "gold", "label": "Gold statues", "min": 0, "max": 99, "default": 0},
  {"key": "wood", "label": "Wood", "choices": ["Pine", "Cedar"]},
  {"key": "stop_on_fail", "label": "Stop after a failure", "default": true}
]
```

There are three kinds: a whole number (`min` is 0 and `max` 999 if not given), a list of `choices`, and a switch, which has
`true` or `false` as its `default`. Without a `default` it is the lowest number or the first choice. `label` is what the
player reads, and defaults to `key`. A macro has 12 at most. A script reads them when it starts:

```python
gold = ps.option('gold', 0)          # a number, a choice, or True or False
if not gold:
    print('Nothing chosen: set the numbers with the button beside Run')
    raise SystemExit
```

- Make an option of what the player may want different each time: how many, which kind, how far. Several kinds with a
  number each are several options.
- Print how far it is, such as `gold 3/10`: the bar shows the last line while the macro runs.
- They are chosen before a run and stay as they are during it. The bar cannot read the game: when something runs out,
  the script has to see it and stop.
- A `cmd` macro gets them too, as JSON in `PSCONNECTOR_OPTIONS`.

psconnector-view reads the macros folder set in Settings → Folders. Until one is set, that is the `macros`
folder next to the program (in a development build, this folder in the repository), or `~/.psconnector/macros`. Put a macro folder here, choose **Add macro…** in the bar's macro list for one that
is somewhere else, or link a whole repository:

```bash
ln -s ~/Project/codevein-macro macros/codevein
```

## Scripts in Pocketbox

A macro with `"script": "main.py"` runs in a small Linux inside psconnector-view, the same on every computer. It needs no
Python of yours, and a build with the `ai-chat` feature. The first run installs what it needs, which takes the internet
and a few seconds.

- It gets a copy of its folder, without links, hidden files and `__pycache__`: 2000 files and 64 MB at most. What it writes is gone when it ends, but for `ps.store` and `ps.keep`.
- It has the same `python/psconnector.py`, with the console's picture and controller. It has no network and none of your
  files, and cannot press PS or Share, change settings, use `snap` or `standby`. Rest mode afterwards is `after`.
- `needs` takes these names. Python, numpy and Pillow are always there.

| Name | Gives |
|---|---|
| `text` | `ps.ocr()` in English and digits |
| `text-chi-sim`, `text-chi-tra`, `text-deu`, `text-fra`, `text-ita`, `text-jpn`, `text-kor`, `text-pol`, `text-por`, `text-rus`, `text-spa` | `ps.ocr()` in that language |
| `opencv` | `cv2` |

To find things on the screen, here and in a `cmd` macro that has numpy and Pillow:

```python
ps.cut('ok.png', region=(600, 640, 40, 40))        # once, to have the picture
at = ps.find('ok.png', region=(500, 600, 300, 120)) # its center and how alike it is, or None
ps.wait_for('ok.png', region=(500, 600, 300, 120), timeout=10)
```

To read which of some symbols is in each place, such as buttons to press in a row, have a picture of each symbol and take
the one that is most alike:

```python
SLOTS = [(484, 554, 72, 72), (564, 554, 72, 72)]   # a region around each place, a little larger than the symbol
SYMBOLS = ('cross', 'circle', 'square', 'triangle') # cross.png and so on, each cut close around its symbol

def read(slot):
    found = {s: ps.find(s + '.png', region=slot, at_least=0.5) for s in SYMBOLS}
    alike, symbol = max((at[2] if at else 0, s) for s, at in found.items())
    return symbol if alike > 0.9 else None          # None: nothing there, or not all of it yet

before = pressed = None
while not ps.should_stop():
    row = [read(slot) for slot in SLOTS]
    if not any(row):
        pressed = None                              # gone: the next one may be the same again
    elif all(row) and row == before and row != pressed:
        ps.taps(*row)
        pressed = row
    before = row
```

To keep something, and to play a recording of its own folder:

```python
ps.store('rounds.txt', str(n))        # data/rounds.txt in the macro's folder, at once; 50 MB at most for all
n = int(ps.stored('rounds.txt') or 0) # in the next run
ps.keep('unknown screen')             # the screen as data/screens/01 unknown screen.png; 20 of the last run
ps.play('recording.json')             # or a list of its events, such as those of one part
```

What makes a script hold up:

- Look at a small region, and compare it with pictures cut from the game. Read text only where the words change.
- Read from the screen what differs each time. Play a recording only for a way that is always the same.
- Act on what two looks in a row agree on: a screen that is still moving reads wrong once.
- Press once for what was read, then wait until the screen changed before reading again.
- Check for the screen you expect after each part. Keep one you do not know, say so with `print`, and press nothing on it.
- Ask `ps.should_stop()` in every loop that waits.

Your own macros here are ignored by git; only the examples are part of the repository.

Then press **Reload list** in the bar. Macros get the command port in `PSCONNECTOR_PORT`; from Python, use
`python/psconnector.py`.
