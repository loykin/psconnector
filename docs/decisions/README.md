# Decisions

One file per decision, numbered in order (context, decision, alternatives, consequences). An accepted ADR is
not rewritten; a new one supersedes it and the old one's status says so. Rules that follow from a decision go
in a [playbook](../playbooks/), which links back here.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-settings-split-by-role.md) | Picture, Settings and ⋯ are three homes, by how a control is used | Accepted; Picture became a section of the settings panel in 0004, and is kept between sessions |
| [0002](0002-stage-contracts-in-types.md) | Stage interfaces are traits, and what passes between stages is a type | Accepted; how implementations are picked superseded by 0003 |
| [0003](0003-registered-stages-and-one-decode-runtime.md) | Stage implementations are registered entries, and one runtime runs the decoding stages | Accepted |
| [0004](0004-guide-panel.md) | A guide panel that knows the game and the place, open to AI through the command port | Accepted; step 1 done; the Notes tab superseded by 0005 |
| [0005](0005-notebook.md) | Notes are a searchable notebook with drafts and a Markdown editor | Accepted |
| [0006](0006-embedded-pocketbox.md) | Embed Pocketbox and install agents on personal disks | Proposed |
| [0007](0007-macros-by-ai.md) | Macros an AI writes run as scripts in Pocketbox, and the player approves each run | Accepted; steps 1 to 5 of 6 built |
