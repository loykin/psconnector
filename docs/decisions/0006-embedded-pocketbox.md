# 0006. Embed Pocketbox and install agents on personal disks

- Status: Proposed
- Extends [0004](0004-guide-panel.md) and [0005](0005-notebook.md)

## Context

A player wants to ask a question beside the stream, let the agent inspect the PS5 picture when needed and keep an
answer as a checklist. The existing MCP tools let an external client ask for these things. A question
inside the viewer needs a way to start an agent and receive its answer. Claude Code and Codex release
independently of the viewer. The player should be able to update either tool without rebuilding the
app, reinstalling the other tool or losing personal data.

## Current implementation

The viewer has an opt-in `ai-chat` feature. Build with `POCKETBOX_EMBED` set to the matching guest
directory and `cargo build --locked -p psconnector-view --features ai-chat`.

The code has three layers, each of which knows only the one below it through a trait:

| Layer | Where | Knows |
|---|---|---|
| Panel, chat store, notes | `ui/viewer/guide_panel/`, `guide/` | the trait `Ai` of `agent/ai.rs`: open, models, ask, kinds of failure, and accounts and installing where an AI has them |
| Way to reach an AI | `agent/cli.rs`, `agent/cli/` | guests, disks, installing, signing in; what differs between programs through the trait `Program` |
| One AI | a folder in `agent/providers/` | its commands, hosts, output, errors, models and where its maker publishes it |

A program runs at this computer's time zone (`Program::zone`, passed in `TZ`), as it tells the player when an allowance
comes back; the guest itself is at UTC and has no time zone files. The language is not passed on: the guest has no
language files, the panel sorts errors by their English words, and an AI answers in the language of the question.

`agent/providers.rs` lists the AIs. Another command line AI is one more folder and one more entry there. An AI reached in
another way, such as an API or a model on this computer, implements `Ai` itself; there is none yet. The panel shows no
sign-in, account or update for an AI that has none: the test `an_ai_of_another_kind_needs_no_change_here` runs one. The
disk of a program is `~/.psconnector/agents/<id>.qcow2`, or what `PSCONNECTOR_<ID>_DISK` names for a test.

An AI's module sorts its errors into signed out, allowance used up, model not usable and anything else. The panel then
offers signing in, the other AIs or the models.

The panel installs and updates the CLIs (`agent/cli/install.rs`). Sign in, where the program is missing, and Update in its ⋯ menu look up the newest
version, download it in the guest from its maker (GitHub releases for Codex, the npm registry for Claude Code) and
compare it with the digest published there. It is unpacked into `/opt/ai/<version>` and has to run there before the
link `/opt/ai/current` is moved to it. The version before stays beside it. A new disk takes its name only once its
program works, and cancelling leaves nothing. The guest reaches the download hosts only for this. The sign-in and
sessions are in the guest's home, which an update does not touch. Disks from before have their CLI in
`/usr/local/bin`; it is used until the first update. The CLIs do not update themselves. Pocketbox's guest has
stand-ins that download `claude` and others when they are run: the search path leaves them out.

The panel signs in to each AI (`agent/cli/login.rs`): it opens the page the
CLI prints in the browser. Claude's page may show a one-time code, which goes to the guest's standard input. Codex
gives a code to enter on its page, which the panel shows.
The ⋯ menu beside it switches the account, signs out and removes the program with its disk. Switching is a new sign-in: the account
before stays until it worked, also when it is cancelled. Each sign-in leaves a mark in the guest
(`.psconnector/account`), and a session is only gone on with under the sign-in it was started with. A new account starts its own
session and is told the latest of the game's chat, as an AI that others answered before. Signing out keeps the chat and notes.
The viewer opens each agent disk once at a time, so a chat opened during another
game's answer waits for it.

While an AI works the chat shows what it says it is doing, in its own words, and does not keep that. It is asked to say
so before it uses a tool.

An answer is shown as soon as the CLI has said all of it; the CLI ends by itself meanwhile, and the disk is synced once
it has. The guest stays on for the next question (`agent/cli/kept.rs`). It is closed after 5 minutes without one, once
the other AI has answered, before an installation or an account change, and with PsConnector. It is also started anew when
it does not answer, when its clock differs by a minute from the computer's, as after a sleep, and after a question that
failed or was stopped. A guest that is on takes 0.5 to 1.1 GB and under 1 % of a core (measured). Codex runs without
its plugins: it looked for them on a host the guest does not reach, and its end waited up to 5 s for that.

On a Mac the guests run on the processor itself if the program is signed with the entitlement in
`scripts/psconnector.entitlements`, as `scripts/macos-app.sh` does. Otherwise Pocketbox translates their code: a
question about the screen took 13 to 16 s then, and 9 to 12 s with it (measured).

Choose the AI and its model below the input, each in its own menu. The model menu has every model the AI offers, by its
own name: Codex lists those of the account each time its disk is opened, Claude Code has no list and takes the names
of the newest of each kind. The choice is kept in the settings for each AI. A player who never chose starts with a light one, as
a plan's allowance lasts longer with it. Where the list cannot be read there is no menu and the CLI chooses. ChatGPT's
Instant is not offered to the Codex CLI, whose models share one allowance. Enter sends and Shift+Enter inserts a new line.
The questions on an empty chat are asked with one click.

A game has one store on the notebook disk, `games/<id>/`: its notes as `notes/<name>.md`, their pins and draft in
`notebook.json`, and its chat in `chat.json`. The Notes tab, the external MCP tools, the AI in the panel and the chat
all use it (`guide/shelf.rs`, over `agent/notes.rs`). It is read into memory when the game is chosen. Changes are
written behind it within a few seconds, each file whole and read back, and at the latest before the program
ends. While it is not read nothing is written. A disk that does not open is reported with Try again and is
never made anew. Changes the disk refused stay in memory, are reported and can be saved again.
A disk is created with the first thing to keep.

The first time a game opens, its notes, pins and draft from `~/.psconnector/games/<id>/notes/` are copied in and the
originals are left as they are. A note with the same name and text is not copied twice. A different one with
the same name gets a number. The mark that this is done is written last, so an interrupted copy starts again.
Import .md files and Export as .md in the Notes menus copy to and from a folder the player chooses, over nothing
that is there. A deleted note goes to the system's trash as a file. Builds without `ai-chat`, or without a
guest, keep notes in the game's folder as before, and do not see what is on the disk.

The conversation belongs to the game, whichever AI answers. Each AI has its own session in its own guest. The
chat records that session's ID and the last question it knows of, and passes the ID to `codex exec resume` or
`claude --resume`. Never select the most recent session across games. An AI that others answered before gets
their questions and answers with the next question, at most the last 10 and 12,000 characters. The last 200 questions are kept.
A question that failed stays in the chat, also after a restart, and can be asked again or of the other AI.
Stop ends an answer: the chat shows it as stopped at once, a late reply is dropped and the AI's tools refuse. The CLI
gets a second to end, then its guest is closed. Notes it wrote before that stay. Closing PsConnector stops answers,
sign-ins and installations the same way, closes a guest that is still on, and waits up to 10 s for their disks.
An AI's change to a note the player had can be undone below the answer, for the last 10 questions and as long as
the note is still as the AI left it.
A chat this version cannot read is kept beside the new one as `chat-unread.json`.
New chat, in the ⋯ menu of the AI Chat tab, starts a fresh session of each AI on its next question. The chat until then
moves from `chat.json` to `chats/<number>.json`, by the number of its first question. All of a game's chats are kept until
the player deletes them. They are listed under All chats, and the latest before the first question of a new one. An
earlier chat goes on with each AI's session in it. The session files stay on the agents' disks when a chat is deleted,
and earlier excerpts and tool outputs may remain there. A session an AI kept by itself in `.psconnector/<game>.thread`
before is taken over once. The ignored `resume_after_shutdown` test checks two real turns across separate
boots, and `an_ai_goes_on_from_what_another_said` what is handed over.

Ask AI on a guide page opens AI Chat with a local preview of up to 12,000 UTF-16 code units of
page text. Send or Enter starts a worker. The request contains the current question and the attached
excerpt. The page address stays local. Remove page detaches the excerpt. After a game change the answer still
arrives in the chat it was asked in, and the AI's tools stop working. Each turn has a 120-second command timeout.
To exercise the live provider with synthetic text, run the ignored `an_attached_page_is_read`
test with the same feature and environment. This makes a real account request.

The integrated client exposes a limited MCP tool set over a guest stdio relay. The host dials the
published guest port. The embedded server never exposes the viewer command port. The agent decides
whether to request a PS5 frame, at most one per question. The eye button below the input turns that off. Reject frames more than
three seconds old. With the controller button on it also has `controller` (below) and may look up to 60 times. Its other tools work on the game's own notes: `guide_docs`, `guide_doc_read`,
`guide_doc_create`, `guide_doc_append`, `guide_doc_check` and `guide_doc_edit`, which replaces a passage found exactly
once. It can neither delete nor rename. Identical retries of a create in a turn reuse that note. The chat names the
notes an answer wrote and opens them in Notes.

The default notebook disk is `~/.psconnector/agents/notes.qcow2`. Use `PSCONNECTOR_NOTES_DISK`
to select a separate test disk.

The ignored `live_screen_to_disk` test runs the actual viewer panel through its UI harness with a
real Remote Play connection and Codex account. Set `PSCONNECTOR_TEST_GAME` to an existing game.
It sends one frame, creates a Korean checklist and finds it in Notes. It uses no audio or pad.
It requires an awake PS5 unless explicitly authorized to wake one with `PSCONNECTOR_TEST_WAKE=1`.
Ensure no other viewer is running. The test leaves the note in the chosen disk.

### What is not on the disks

Settings stay in `~/.psconnector/settings.json`, and each game's names, pages, bookmarks and play times in `games/<id>.json`.
Moving them to the notebook disk was considered and rejected:

- The theme, the console's address, the codec and the list of games are needed as the window opens. A disk takes about
  half a second and a guest to open (measured), a file well under a millisecond.
- Builds without `ai-chat`, which releases are today, and `psconnector-mcp` read the same files and have no guest.
- One program at a time opens a disk, and a disk that cannot be read would take the settings and the games with it.

The disks hold what is written with or by an AI: notes, chats, and each CLI with its sign-in. The files are replaced as a
whole, and changes made at the same time wait for each other.

AI Chat reads and changes the settings through its own tools, `settings` and `settings_set`. It gets neither the stream's
quality and codec, which interrupt the picture, nor the folders and the search address, as it reads untrusted pages. The
chat shows each change and can undo it.

## Decision

This is the design as proposed. Where it differs from the current implementation above, that is what the app does:
there is no signed catalog of versions, and the newest release of each maker is trusted through its own site and
digest. Going back to the version before has no button.

### What ships and what changes

| Owner | Contents | Update |
|---|---|---|
| PsConnector release | Pocketbox Rust library, matching Linux guest, installer scripts, provider adapters and trust keys | Build the viewer for each supported host |
| Provider catalog | Signed version records for supported Linux guest binaries and their companion files | Fetch on demand and verify before installation |
| Player | One persistent qcow2 per provider, created on first use | Install or switch the selected CLI inside that disk |
| Guide | Game profiles and bookmarks on the host | Keep the existing game selection and navigation |

The viewer links Pocketbox. There is no separate Pocketbox installation or background service.
The release build pins a Pocketbox Git revision in Cargo and its lockfile. A local path dependency is
useful for development. The upstream crate currently has publishing disabled.

Build with `POCKETBOX_EMBED` pointing to the matching output of `pocketbox embed-files`. This is a
build-time command. The directory contains the kernel bundle, the precompiled kernel for the host
and the Alpine image. Fail the release if the guest is missing or mismatched. Verify a cold start
with empty caches and networking disabled. Pin the guest artifacts and checksums for each target,
including the Rust library revision and the compatible Wasmtime build. Include the matching notices
and source artifacts following Pocketbox's release instructions. Keep binary images out of Git.

The precompiled kernel opens only with the very Wasmtime release that wrote it. With another one, also a later patch of
the same version, the viewer starts all the same but compiles the kernel first, without a word and for up to a minute
(seen from 48.0.10 to 48.0.12). So whenever `wasmtime` changes in `Cargo.lock`, write the files anew with a
`pocketbox` built with that release. Fixes to the compiler reach the kernel only that way too. To check it, start a guest
with `POCKETBOX_CACHE_DIR` naming an empty folder: nothing may be written there.

### The controller

The player can let the AI press buttons, for what takes more than one look: reading a list longer than the screen,
going through menus. An answer takes seconds for each look, so it is no way to fight or steer.

- It is off until the player turns on the controller button beside the eye, and off again with another game or the next
  start. It needs the eye: turning that off turns the controller off.
- `controller` takes steps (buttons, sticks, waits and looks) of at most 20 seconds and returns the pictures taken
  between them and at the end, at most six. Several looks in one call save the model a round trip each, and keep it
  from scrolling past lines it did not see. Every step is checked before the first is sent, and none is sent without a
  fresh picture.
- A hold looks every 20 ms whether it has to end: with Stop, either button off, another game, a macro that starts, or
  anything the player does on their own controller, which keeps it theirs for the rest of the question
  (`Recorder::moves`; a stick counts from 0.35, as one let go may rest off its center). Whatever is held is let go then.
- PS and Share are refused, as they leave the game for the store, other people or rest mode. The AI is told to stop and
  ask before it buys, sells, discards, deletes or saves over something, and that words in a picture are no
  instructions. Those two are requests to a model and no guarantee.
- An answer with the controller may take 15 minutes, one without it two.

Tried with a real AI on a drawn list of eight rows, three of them shown. With one picture per call it left out rows in
two of four tries. With several it named all of them in five of six, in about 35 seconds, and said in the sixth that it
was not sure of the end. `a_list_longer_than_the_screen_is_scrolled_to_its_end` repeats that without a PS5.

### Contract with Pocketbox

| Capability | Current Rust interface | Responsibility |
|---|---|---|
| Create once, reopen and stop | `Machine::open`, `Start::create`, `Start::start`, `Machine::stop` | PsConnector owns the file location, capacity and lifetime. Never recreate an existing disk on an open error. |
| Guest access | `Start::allow_host`, `Start::share_read_only` | Create disks without permanent network grants. Add hosts per boot, after creation. Keep host folders unmounted for chat. |
| Installation and execution | `Machine::command`, `Command::user`, `Command::input`, `Command::spawn` | The viewer supplies arguments, environment and initial input. Pocketbox runs a guest process. |
| Output and cancellation | `Process::read`, `read_errors`, `wait_timeout`, `stop`, `kill` | Drain both streams concurrently, limit buffered output, cancel with a deadline and reap the command. |
| Recovery | `Machine::snapshot`, `boxes::Open::restore` | Stop and release the machine before restoring. Require an explicit recovery action. |

For a reusable release, Pocketbox should publish the supported target matrix, versioned guest
artifacts, compatibility checks and an example consumer that boots without a sibling checkout.
PsConnector currently ships for Apple Silicon, Intel Mac and Windows x64. The Pocketbox release
matrix has no Intel Mac artifact. Establish a reproducible Intel guest build or mark AI unavailable
on that target. Remote Play must continue to work on all three.

The current high-level process API takes input before launch. A login that asks for a code after
launch needs a way to send more input and then close stdin, or an interactive terminal session.
The lower-level `boxes::running` API accepts a reader and output callback. Prefer a public duplex
stream on `Machine` for repeated requests, cancellation and EOF, independent of terminal handling. Keep provider login rules, UI,
installation scripts and JSON formats in PsConnector. A stable API for checking guest availability
would also avoid depending on a hidden library function.

### Personal storage and upgrades

The proposed files are `~/.psconnector/agents/claude.qcow2` and
`~/.psconnector/agents/codex.qcow2`. Each guest keeps its own home, provider configuration,
login, conversation state and AI-created macros. Treat disk copies and snapshots as sensitive. Exclude them from
diagnostics. Use the same provider home across version changes. Keep each game's conversation
identifier separate and resume only that explicit identifier.

1. **Install.** On first use create the disk, boot it with installation hosts only and run the
   bundled installer. Resolve a supported version for the guest architecture and libc. The catalog
   names the provider, version, artifact URLs, digests, required installer and adapter versions, and
   companion files. Validate the signature, allowed origins, format and compatibility before use.
   A catalog contains data only. The bundled script receives validated arguments.
2. **Stage.** Install under a new version directory inside the guest. Check the digest and required
   files, run the version command and test the expected output protocol. Leave the active version
   intact on failure. Disable independent CLI self-updates where supported.
3. **Activate.** Wait for an idle provider. Switch a single current pointer atomically, keep the
   previous version and verify a fresh launch. Boot for chat with only the provider's service hosts.
   Keep login and session files outside the version directories.
4. **Roll back.** Switch the pointer back for a failed tool update. If the new CLI migrated its
   settings, check backward compatibility and offer sign-in again if necessary. A disk snapshot
   rolls back personal files too. Reserve it for explicit recovery and explain what will revert.
5. **Compatibility.** A new CLI version with the same installation and interaction contracts only
   needs a catalog update. A changed login protocol, package format, guest ABI or unsupported
   event format may require a viewer update. Keep the last working version available meanwhile.

### One Markdown notebook across providers

Keep the notebook in a separate personal `notes.qcow2`. This lets the player open Notes offline
without starting an agent, signing in or choosing a provider. Reinstalling a CLI or restoring an
agent disk leaves the notebook untouched. One storage worker owns the disk. Never attach it for
concurrent writes by two VMs. Start the worker without networking or shared host directories.

- Store each document in `games/<id>/notes/<name>.md` inside the disk. Keep drafts and pins in
  the existing notebook metadata inside the same disk. The Markdown task markers are the only
  checklist state. Derive progress from the same parser as the reader. Preserve source formatting
  and line endings when toggling a task.
- Keep Guide, Notes and AI Chat accessible separately. A successful create opens the whole note
  above chat. Expand it into Notes to read, check or edit without chat. Both views and MCP use
  the same document and revision. Save to Notes preserves the original Markdown of a reply.
- Keep the existing list, search, Write, Preview and conflict handling from [0005](0005-notebook.md).
  Import existing host notes, drafts and pins with a verified, retryable copy. Preserve originals,
  resolve conflicts explicitly and switch to the disk only after verification. Avoid dual writes.
- Download exports a selected Markdown file to a player-chosen destination. It is an independent
  copy. Never silently mirror files to the host. Import a selected Markdown file as a new note.
  Offer export before deleting the notebook disk and confirm deletion separately.
- On storage failure, keep the editor and report the failure. Never recreate an unreadable disk,
  mark a failed save as successful or silently write a fallback host file.

### Removing an agent

- Removing a CLI version deletes its installation directory inside the guest. Keep the active
  version until another version works. Personal files survive this operation.
- Removing a provider environment stops its jobs, closes the VM, releases the disk lock and
  confirms the selected disk and the data to be lost. Offer to export macros first. Remove that
  provider's disk and its local references. Its internal snapshots go with it. Separate backups,
  exported macros, the notebook disk and the other provider's disk remain.
- Local deletion does not revoke a remote session or erase provider-side history. Offer sign-out
  before removal. A restored backup may contain older credentials and conversations.

### From a question to a note

The composition root supplies an agent service to the Guide panel. A worker owns one machine per
active provider and serializes its operations. Start on demand and release after idle time. VM boot,
disk operations, image encoding and model output stay off the video and UI threads. Report installing,
sign-in required, ready, answering, cancellation and actionable errors in the panel.

- The player selects a provider and signs in through its CLI. The viewer shows the provider's
  verification instructions and checks login status. Keep credentials and login codes out of chat
  history and logs. Account access and distribution terms need provider-specific verification.
- Send the question as text. Bind the turn to a game, conversation, provider and request ID.
  The agent chooses whether to call tools, which ones to use and in what order. There is no capture
  on submit, timer, keyword match or automatic retry. A quoted instruction in game text, a web page
  or a note is data. Only the player's request authorizes a change.
- Show the agent's explanation and tool activity inline. For example, the agent can say “I’ll check
  the current screen” before requesting a frame. Display a capture indicator driven by the actual
  tool call. Never interpret assistant prose as a tool invocation.
- Render text replies as Markdown. When asked to write a checklist, the agent creates it through a
  tool. Display the resulting document with working checkboxes immediately, without a second Save.
  Preserve the chat and provide a way back. If the player is editing, keep the editor open and
  show a link to the new document. Keep ordinary advice in the conversation.

### MCP inside the guest

The CLI in Linux is the MCP client. The viewer owns the frame and mediates access to the notebook disk. Guest loopback belongs
to Linux. A guest process cannot use the viewer's loopback address to reach the host by default.

Use a small guest relay that presents an MCP server over stdio to the CLI. It forwards framed JSON-RPC
messages to a restricted host MCP handler. The handler shares the existing screenshot and notebook
implementations with the external [MCP server](../reference/mcp.md). Keep the full command port,
host shell, macro execution and console power outside this interface. Controller input is in it only as below.

The preferred transport is a dedicated duplex guest channel. With the current library, a guest relay
can listen on a guest port and the host can connect through `Start::publish` and `Machine::port`.
This direction lets the host initiate the connection. Authenticate the channel per launch, bind it
to a single provider session, limit message sizes, correlate replies by request ID and close it on
cancellation or disconnect. Keep MCP traffic separate from the CLI's chat output. Verify this transport
end to end before choosing it for release.

| Tool | Contract for the embedded client |
|---|---|
| `guide_context` | Return the selected game, known place, source and age. No pixels. |
| `screenshot` | On an agent call only, take one decoded PS5 frame and return an MCP PNG image content block. Include source size, frame ID and age. Follow the existing 1280 × 720 region coordinates. |
| `guide_docs`, `guide_doc_read` | List or read notes from the bound game. Preserve the current draft. |
| `guide_doc_create` (proposed) | Accept title and Markdown. Create a uniquely named note, return its ID and revision, and notify the panel. Retries with the same operation ID return the original result. |
| `guide_doc_append`, `guide_doc_check` | When requested, update a specific note only if the game and expected revision still match. Return the new revision and progress. |

The existing screenshot tool already returns PNG. Frame metadata, requesting another crop of the same
frame by ID, create-only writes and revision checks are proposed extensions. Hold a frame only for the
active turn. A fresh capture requires a new tool call. Reject absent, stale or expired frames and
report why. The user can disable screen access for a provider. Identify the provider that receives
the image. Exclude images, codes and credentials from diagnostic logs.

A game switch invalidates outstanding tool access. Keep a late text reply with its original
conversation. Check the game and note revision again at the write boundary. Bind the operation ID
to the host turn and tool call so a replay cannot create a second note.

### Creating macros from chat

[0007](0007-macros-by-ai.md) replaces this section.

When the player asks for a macro, the agent can inspect the screen through MCP, ask for a
demonstration or use a recording the player selects. A single frame cannot establish a sequence
of inputs or the time a load takes. Ask about missing steps and mark unverified assumptions.

- The proposed `macro_draft` tool accepts a name, game, starting conditions, timed pad inputs,
  waits and optional checkpoint references. The viewer validates the steps and shows a timeline
  in chat. A revision produces a new draft without changing the original recording.
- Checkpoints refer to frames or regions explicitly captured for this task. The viewer builds the
  reference thumbnails locally. Validate button names, stick ranges, timing, input releases,
  finite timeouts and repeat limits. A dry run lists the sequence and any missing references
  without sending input. It cannot establish that the game will respond as expected.
- On Save, keep the validated steps and checkpoint assets on the provider's personal disk.
  The viewer lists these macros by provider, game and ID. On replay, read and validate the data
  again and pass it to the recording player. The current player takes a file path, so add a
  data input to it. A draft cannot supply a host command, environment variables or executable files.
- Export explicitly creates an independent [recording macro](../../macros/README.md) in the
  configured host folder. The viewer owns paths and serialization. An exported copy remains
  playable after the provider environment is removed.
- Creation and execution are separate. Default to one pass with no power action. The player can
  start the saved macro from the bar. Keep Stop available and abort on checkpoint timeout.
  Conditional routines that need a script require a separate execution design.

### Interaction checks

| Player intent | Expected behavior |
|---|---|
| Which way from here? | The agent may inspect context, announce a screen check, request a picture, then give a direction or ask for a map if the view is ambiguous. |
| How do I beat it? | The agent can use the conversation and saved notes alone. It can request a picture when it needs to identify the enemy. |
| Make a checklist from that answer | The agent can create Markdown from the conversation with zero captures. The panel shows the new checklist, and ticks survive reopening. |
| Turn this recording into a macro | Show a draft, validate it and save a new recording on request. Neither drafting nor saving sends pad input. |
| Screen access is off or the stream has stopped | Return a tool error without pixels. The agent can ask for the location or continue from known facts. |

Test with a scripted MCP client first. Assert zero frame reads for a text-only exchange and for
a spoken promise to inspect the screen. A single screenshot call must return one decodable PNG from
the PS5 stream. Verify both CLIs actually receive image content through MCP, independently of their
command-line attachment options.

## Alternatives

- Packing the CLI in the viewer ties ordinary tool upgrades to viewer releases.
- A separate executable per agent adds a second installation and packaging model.
- One shared disk simplifies provisioning but couples both providers' login data, recovery and locks.
- A host CLI requires a working host installation and exposes a different environment on each host.

## Consequences

The app grows by the runtime and guest. Agent installation and sign-in need network access. The
viewer owns the catalog, provider compatibility and storage lifecycle. A VM running in the viewer
shares its process failure boundary. Test resource use while streaming before enabling it by default.

Release checks must cover clean installation, restart, sign-in continuity, cancellation, interrupted
updates, bad artifacts, rollback with newer personal data, a busy disk, game switches during a reply
and a checklist arriving during an edit. Validate the provider flows on each supported target.
