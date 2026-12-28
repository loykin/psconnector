# PsConnector documentation

Each kind of document has one home. Put new text in the file whose question it answers.

| Where | Kind | Answers | Changes when |
|---|---|---|---|
| [`architecture/`](architecture/README.md) | Explanation | How is the program shaped? Which part owns what, behind which interface, and what passes between parts? | A part, an interface, a contract or a stage changes |
| [`playbooks/`](playbooks/) | Rules | When I change X, which rules must the code follow? | A rule is added, changed or removed |
| [`decisions/`](decisions/) | ADR | What did we decide, when, and what did we give up? | Never edited once accepted; a new ADR supersedes it |
| [`reference/`](reference/) | Reference | What commands, tools, options and switches are there, and what do they do? What does each system have? | A command, tool, option or switch is added or changed |

## Where to start

- **Any task**: [architecture/README.md](architecture/README.md), the root of the tree, then the
  [workflow](playbooks/workflow.md) (what done means, what never to try on real hardware).
- **Changing the window** (a screen, a control, a setting, wording): [UI playbook](playbooks/ui.md).
- **Changing how video goes through the stages** (a codec, a decoder output, an upscaler):
  [video playbook](playbooks/video.md).
- **Controllers, the console protocol, another operating system**: [input](playbooks/input.md),
  [protocol](playbooks/protocol.md), [platform](playbooks/platform.md).
- **Writing a reply, a document, a commit message or UI text**: [writing playbook](playbooks/writing.md).
- **Why the window is laid out as it is**: [decisions](decisions/README.md).

## Rules for this directory

1. **One home per fact.** `architecture/README.md` is the root (L0, with `overview.md`), `components.md` holds
   the nodes (L1), and each playbook (L2) names its parent with a `> Parent:` line, refines it and never
   contradicts it (when they disagree, the parent wins). Accepted ADRs
   sit above both. If two documents would state the same rule, keep it in one and link to it.
2. **Playbooks are rules.** Each one starts with `> Read this when:` and `> Parent:`, and states rules as
   "do / don't, because", with the code that carries them. A rule a test or script checks names that check.
3. **Decisions are ADRs.** A choice between real alternatives that constrains later work gets a numbered ADR
   (context, decision, alternatives, consequences). Don't rewrite an accepted one; supersede it.
4. **Same change.** A change that breaks a documented rule updates the document in the same commit.
5. **English, no working notes.** Measurements, plans and reviews stay out of the repository (they go in
   `.working/`, which git ignores); a finding that
   must outlive them becomes a test, a rule or an ADR.
