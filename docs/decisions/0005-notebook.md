# 0005. Notes are a searchable notebook with drafts and a Markdown editor

- Status: Accepted
- Date: 2026-12-24
- Supersedes: the Notes tab in [0004](0004-guide-panel.md)

## Context

[0004](0004-guide-panel.md) showed one document at a time, picked by name, with checklists edited item by item
where they are shown and the whole document edited as Markdown from a menu. The app drew a small Markdown
subset with its own code. Finding a note among several, starting one, and changing anything other than a
checklist item each took several steps. An edit was lost when the player left it, and could overwrite what an
AI or another editor had written meanwhile.

## Decision

- **A list, a reader and an editor.** The list shows pinned notes first, then the rest by modification time,
  and searches names and contents. The reader ticks tasks. All other changes to the text are made in the
  editor, which has Write and Preview.
- **A note starts with its text.** New note focuses the body. The title is optional: without one, the first
  line names the file when it is saved.
- **One draft per game, kept until saved or discarded.** The draft and the pinned names are in
  `games/<id>/notes/.notebook.json`, beside the Markdown files. Discarding asks first.
- **An edit never overwrites a change made elsewhere.** Save compares the file with the text the edit started
  from; if they differ, the player can save a copy. A note an AI writes during an edit does not replace the
  editor or the note shown after it.
- **One parser for the screen and for MCP.** `egui_commonmark` draws the notes and `pulldown-cmark` finds the
  tasks, with the same options, so a task has the same number in both. Ticks are written into the original
  source. Image loaders are off.
- **Bare web addresses are links**, as in 0004. The reader draws a copy of the text with them marked; the file
  keeps what was written. Only http and https open, in the Guide tab.

## Alternatives

- **Keep the app's own Markdown subset.** No new dependency, but tables, quotes, code and nested lists would
  each need code here.
- **Save while typing, without drafts.** Fewer steps, but every pause would create or change a file that an AI
  or another editor may be using.
- **Keep editing checklist items where they are shown.** Adding or rewording an item takes one step less, but
  the reader then has two ways to change text, and only one of them covers the rest of the note.

## Consequences

- Adding or rewording a checklist item goes through Edit.
- `egui_commonmark` follows egui's versions, so updating egui waits for a matching release.
