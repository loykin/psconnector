# 0007. Macros an AI writes, run in Pocketbox

- Status: Accepted. Steps 1 to 5 are built; the rest is planned
- Extends [0006](0006-embedded-pocketbox.md) and replaces its "Creating macros from chat"

## Context

A player wants to say "make a macro for this" in AI Chat and get one that reads the screen and decides, such as the
carving game of Fate/Samurai Remnant: read a row of buttons, press them, check the result, repeat.

Macros exist: a folder with a `macro.json`, started from the bar as a child process, which reads the screen and presses
buttons over the [command port](../reference/command-port.md). The AI in the panel can neither write nor start one.
0006 planned only recordings for it and left scripts to a separate design, which this is.

The measure is three macros written by hand with an AI outside the app: one that plays mahjong by reading the tiles, one
that plays back recorded walks between checks of the screen, and one for the carving game. The AI in the panel has to be able to
write macros of these kinds.

Three things are missing:

- A place to run a script that an AI wrote. The command of a macro runs as the player, with all their files.
- Tools to keep, change, try, run and delete a macro, with the player's approval where it matters.
- Looking and pressing precise enough to write one. In the panel an AI gets the whole screen, once per question or up
  to 60 times with the controller, and no more than 20 seconds of steps in a call. A macro needs small parts of the
  picture in full size, several pictures a second, and the time between a press and what it changed.

### Measured

On the Mac used for development, in a guest with 2 processors and 1 GB, on the processor itself and translated:

| What | On the processor | Translated |
|---|---|---|
| Guest starts | 0.3 s | 0.4 s |
| One byte there and back | 0.1 ms | 0.1 ms |
| A part of 600 × 100 as RGB | 0.5 ms | 0.4 ms |
| 1280 × 720 | 13 ms | 12 ms |
| 1920 × 1080 | 30 ms | 29 ms |
| Finding a 40 × 40 picture in 600 × 100, numpy | 10 to 13 ms | 10 to 13 ms |
| The same in 1280 × 720, numpy | 160 to 230 ms | 160 to 230 ms |
| The same in 1280 × 720, OpenCV | 42 ms | 65 ms |

The pictures were sent from memory. Reading them from the decoder is not in these numbers, nor is the delay of Remote
Play. numpy found the picture at the same place as OpenCV, with scores within 0.0002.

Text was read from 24 pieces of real pictures of three games, in Korean and digits, enlarged twice:

| | macOS Vision | Tesseract in the guest |
|---|---|---|
| Exactly right, spaces aside | 20 | 17 |
| Right but for a stray mark at the edge | 3 | 3 |
| Wrong | 1 | 4 |
| One piece | 35 ms | 360 ms started anew each time, 75 ms in a process that stays |

The helper as built keeps Tesseract's library loaded in the script itself: 30 ms for a piece not enlarged, 44 ms enlarged three
times, with 15 or 16 exactly right and the text there in 18 to 20. Enlarging made no clear difference.

On disk, each with what it needs: Python 61 MB, numpy 48, Pillow 12, Tesseract with English and Korean 71, OpenCV about 430.
Each took 1 to 5 seconds to install.

## Decision

### What is there and stays

| Part | Used for |
|---|---|
| Command port and `python/psconnector.py` | all a script does: buttons, sticks, the picture, text, messages, playing a recording, the time limit |
| The runner (`macros/mod.rs`) | start, stop, schedule, time limit, rest mode, output |
| Record in the bar (`macros/record.rs`) | the player showing how something is done; `macro_watch` is a recording with more pictures |
| `difference` and checkpoints | whether a screen is the one expected |
| `macro_list`, `macro_run`, `macro_status`, `macro_stop` of the MCP server | the same names and replies for the AI in the panel |
| [macros/README.md](../../macros/README.md), the helper's own text and [menu-walk](../../macros/menu-walk) | what the AI is given to read before it writes |

A script written for the guest also runs as a `cmd` macro outside it, and the other way round if it needs no more than
what it can install. New are only the guest to run it in, the tools to keep and try it, the cards, and the few helper
functions below.

### Where a macro runs

- A macro by an AI is a folder in the macros folder like any other. Its `macro.json` has `"script": "main.py"` in the
  place of `cmd`, and `"by": "ai"`. Scripts and pictures stay in that folder: the bar lists them without a
  guest, and builds without `ai-chat` still show them, with the reason they cannot run.
- The bar starts it as it starts a recording: this same program as a child process, `--script FOLDER`. Stop, time limit,
  schedule, rest mode, log and letting go of the buttons at the end are those of every macro. A guest that fails
  takes the child with it, not the window.
- **The guest is the whole environment.** What a script computes, compares or reads, it does in there, so that a macro does
  the same on every computer. Only what belongs to the console is outside: its picture, its controller, the message in
  the window and the time limit.
- The child starts a guest from `~/.psconnector/agents/python.qcow2` with `Start::temporary`. That disk has Python and what was
  installed for macros (below). It is only read, so a test can run beside a macro. It holds nothing of the player's: a broken
  one is made anew.
- The guest has no network, no folder of this computer and nothing of the AIs' disks. The script and its pictures are
  copied in at the start.
- Macros with a `cmd`, which are the player's own, run as before.

### What a script can do

The child dials a port of the guest, as AI Chat's tools do, and passes on only these commands of the command port:
buttons, sticks, touch, `release_all`, `frame`, `osd`, `should_stop`, and reading the quality. PS and Share are
refused, as for the AI's own presses. Everything else is refused by name: settings, notes, macros, rest mode, and
commands that take a path on this computer.

`python/psconnector.py` is the same file in the guest and outside. In the guest `ps.ocr` reads with Tesseract there, whose
library stays loaded, and not with the computer's text recognition. Outside it stays as it is, for the player's own macros.
It gets:

| New | Does |
|---|---|
| `ps.frame_array(region=...)` | a part of the picture, in 1280 × 720 coordinates whatever the stream is |
| `ps.find(picture, region=..., at_least=0.9)` | where a saved picture is, and how alike it is |
| `ps.wait_for(picture, ...)` | the same until it is there, two looks in a row |
| `ps.cut(path, region)` | saves a part of the screen to find later, with the stream's size |
| `ps.keep(name)` | saves the screen for the AI or the player to look at, 20 per run |
| `ps.store(name, data)`, `ps.stored(name)` | a file that is there in the next run: counts, a log, a picture learned |

`ps.play` works too, for a recording in the macro's own folder or a part of one the script cut out: the helper sends its
steps from the guest, and a script can walk a recorded way and check the screen before and after. Stored files go to `data/` in the
macro's folder at once, 50 MB at most. They are not part of what the player approves, and the script is told so.
`ps.standby` is refused: rest mode afterwards is an option of the run.

`frame` takes a region in the command port too, which saves the player's own macros time as well.

### Writing one

Writing starts with `macro_draft`, which names the macro. For the rest of that question the limits are wider: 200
pictures, and 30 minutes instead of two. Ordinary questions keep theirs. The eye and controller buttons decide as before
whether the AI may look and press at all.

Today the time for an answer is read once, as the question starts (`run` in `agent/cli.rs`), and again by the relay for
its socket (`agent/cli/bridge.rs`). Both have to follow the tools while they work. Codex also limits each tool call
(`tool_timeout_sec`, which the app does not set): it has to be longer than a recording and than the wait for a card.
A request to the relay holds at most 128 KB, so a script may have 64 KB.

| Tool | Does | Asks |
|---|---|---|
| `macro_list`, `macro_status`, `macro_stop` | as in the MCP server today | no |
| `macro_draft` | says whose the name is and how a macro is written, and widens the limits | no |
| `macro_read` | a macro's files and the screens it kept, also of the player's own | no |
| `macro_look` | a part of the screen in full size; several over up to 10 s with their times | no, needs the eye |
| `macro_watch` | records screen and presses together, up to 60 s: those of the AI's steps, or those of the player showing how it is done | no, needs the eye |
| `macro_picture` | cuts a picture to compare with out of a screen seen, and keeps it with the macro | no |
| `macro_install` | adds something from the list below to the disk | no, the chat shows it |
| `macro_save` | writes the script and its description | no, can be undone |
| `macro_test` | runs the script against a recording of `macro_watch`, without a press reaching the PS5 | no |
| `macro_run` | runs it on the PS5 | each time |
| `macro_delete` | moves it to the trash | each time |

`macro_look` gives each picture a number, and `macro_picture` names it, so a picture to compare with is cut from the
decoder's pixels and never from what the model thinks it saw.

A recording of `macro_watch` is in `~/.psconnector/watched`: ten pictures a second of 1280 × 720 at most, as PNGs without
their two lowest bits, and the presses in the format of a macro's recording. A picture takes up to 1.5 MB, so a minute
fits in the 1 GB one may have, and only the last two are kept. Each belongs to one game and is not shown for another.
It records beside Record in the bar, which keeps its own take. `macro_save` can put the presses into the macro, for `ps.play`.

`macro_test` shows the recording as the screen. At a press it waits up to ten seconds for the script to press too, and reports the first
press that differs, with the screen of that moment. Presses within 20 ms of each other may come in any order, sticks and touches
are not compared, and what the script stores is not kept. A script that makes all its presses without a look at the
screen in between does not pass: tried with a real AI, the first macro it made only played the recording again, which always
fits itself. Presses of the player are in a recording only when their pad is
connected to this computer. The recorder takes only those today, so it has to be told of the AI's as well.

A test that passes proves that the script reads these screens. It does not prove that the game does the same next time.

### Approval

`macro_run` and `macro_delete` show a card in the chat and wait for the player:

- The card is over the chat's input, where it is in view wherever the chat is scrolled to, and a line over the game says that the AI asks.
- It names the macro, says for how long it will run at most, and has Run, View script and Cancel. Deleting has
  Delete and Cancel. Rest mode afterwards is named whenever it comes, whether the AI or the macro asks for it.
- It lists every option of the macro with the value the run will have. Their labels are the macro's.
- For one of the player's own it says so, and that it runs as a program on this computer; View script shows its command.
- A yes is for the script as it was shown, by the digest of its folder without `data/`, and for one run. A changed script asks again.
  The child gets that digest (`--script FOLDER --approved DIGEST`) and compares it with the files it copies into the
  guest, so nothing changes in between. One with a command or a recording has no digest, as it is the player's and no AI can
  change it: its `macro.json` has to be what it was.
- No answer in two minutes, Stop, another game or a closed window is a no, and for a run also the controller button turned off. The
  waiting does not count as the AI's time.
- After a no there is no other card for that question.
- There is no card while a macro runs or is scheduled: the AI is told so.
- The card is drawn by the panel from the macro itself. The AI writes none of its words but the macro's name and, in its own macro, the labels of its options.
- Run needs the controller button to be on as well. A macro started from the bar does not: that is the player.
- `macro_run` returns once the macro was started. The macro goes on when the answer is there, and when the player stops the answer or turns
  the button off: it ends by itself, at its limit, or with Stop in the bar. `macro_status` can wait up to a minute for its end.

An AI changes and deletes only macros with `"by": "ai"` that are real folders directly in the macros folder, never a
link. Of the player's own it can read `macro.json` without the values under `env`, `README.md` and Python files, and ask to
run them. What it reads goes to its maker, as notes do.

A change keeps the version before it with the chat, for the last ten questions, and the chat offers Undo below the answer, as
for notes. A macro that changed since stays as it is. A new macro has nothing to go back to: the player deletes it from the
bar's options, where it goes to the trash.

Whether a macro is an AI's is read from the disk each time, never from a list or from what the AI says: a real folder directly
in the macros folder, whose `macro.json` is a real file with `"by": "ai"` (`made_by_ai` in `macros/mod.rs`). Files are replaced
whole, so a link in the place of one is replaced too and what it leads to stays.

`macro_draft` gives the AI
what to read before it writes: `macros/README.md` and the helper's text.

### For other MCP clients

`psconnector-mcp` gets `macro_read`, `macro_save`, `macro_delete` and `macro_test` over the command port, from the same code. It has no card, so saving, deleting and running need `--allow-input`. Clients bring their own
approval.

`macro_read` without a name gives what `macro_draft` gives in the chat. A change has no Undo here, because there is no chat to
keep the version before it. Recordings are still made only by AI Chat; `macro_test` takes the newest of the game unless a
number is given. It has a connection of its own, so that `macro_stop` does not wait for a trial.

### What is installed

Nothing is there until a macro needs it. The app has a list, and the AI is told of it with the sizes:

| Name | Gives |
|---|---|
| `python` | Python, numpy and Pillow; every macro needs it |
| `text` | Tesseract with English |
| `text-kor`, `text-jpn` and nine more | that language for Tesseract |
| `opencv` | OpenCV, for what numpy is too slow for or lacks |

- Languages have names of their own and do not follow the player's system: a macro names what it reads, and so reads the same
  on every computer.
- The AI calls `macro_install` with names from the list, never with a package or an address of its own. Another entry is a
  change of the app.
- `macro.json` says what its script needs: `"needs": ["python", "text"]`. On another computer, or after the disk was made anew,
  a run installs what is missing first. That way a macro does not depend on what was installed for another one.
- The guest reaches Alpine's package servers only while installing. Packages are signed by Alpine and checked by `apk`. It is
  installed on a copy beside the disk, which takes its place once each new part has been tried, so a macro that runs is not
  disturbed and a broken download changes nothing.
- The Alpine release is the one of the guest, and moves with the app. Within a release Alpine only publishes fixes, and does not
  keep older ones. The versions installed are written down beside the disk, to compare two computers by.

## Alternatives

- **Run the script on this computer.** It would need no guest, and the player's Python. A script by a model that reads
  pictures from a game and pages from the web could then read and send the player's files. Windows has no Python.
- **Run it in the AI's own guest.** That disk has the sign-in, and only one program opens it at a time.
- **A script language inside the app.** One more language and library to keep, and the macros there are, their helper and
  their examples are Python.
- **Everything on the disk from the start.** 600 MB before the first macro, of which most need a fifth.
- **Let the AI install what it likes.** Then the disk differs from player to player, and a page or a picture can talk a model
  into a package.
- **The computer's text recognition.** It reads better on a Mac, and in half the time. Windows would need another one, with
  other mistakes, and a macro tried on one computer would not be tried for the other.
- **Let the AI play by itself each time.** A look takes it seconds, and every round costs allowance.

## Consequences

- A release without `ai-chat` cannot run these macros.
- Text is read a little worse than by macOS. A script reads a small region, looks for the words it expects in what comes back,
  and compares pictures where there is a choice.
- A script can still do harm inside the game: sell, discard, save over. The card, the time limit and Stop are what there
  is against it.
- A macro that runs takes a guest of 512 MB beside the AI's.
- On Windows Stop ends the child at once, as it does any macro there. On a Mac, a child killed outright left no file and
  no lock behind, and the next run started as usual. On Windows this is not tried yet.

## Steps

Each is of use without the next, and is checked before it starts.

1. `frame` with a region; `--script` with its guest, disk, `needs` and passed commands; `find`, `wait_for` and reading text in
   the helper. Done when a script written by hand runs from the bar and every command not listed is refused.
2. Keeping macros: save, read, delete to the trash, undo, and the limits on whose macros. Done when a link and a
   player's own macro survive every attempt.
3. Looking, watching, testing, recordings and stored files. Done when the carving game's recorded rows are read right and a wrong script is
   reported at its first wrong press.
4. Cards in the chat, in the design system and the gallery.
5. `psconnector-mcp` and the reference documents.
6. An AI makes the carving macro on a real PS5, with the player there.
